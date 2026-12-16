pub mod ambient;
pub mod analyzer;
pub mod dsp;
pub mod eq;
pub mod focus;
pub mod icy;
mod media;
pub mod player;
pub mod radio;
mod store;
mod tray;
mod window;

use ambient::{ChimeKind, Sound};
use analyzer::{Analyzer, N_BANDS};
use eq::{EqSettings, Preset};
use focus::{FocusState, Phase, Pomodoro, PomodoroConfig, SleepTimer};
use media::Media;
use player::{PlayerHandle, PlayerState};
use radio::{Mood, Station};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{Settings, Store};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use window::WindowGeometry;

const FOCUS_TICK: Duration = Duration::from_millis(250);
/// About 30 frames per second for the spectrum while the window is open.
const SPECTRUM_FRAME: Duration = Duration::from_millis(33);

struct Timers {
    pomodoro: Pomodoro,
    sleep: SleepTimer,
}

struct AppState {
    player: PlayerHandle,
    settings: Arc<Mutex<Settings>>,
    store: Store,
    cache: Mutex<HashMap<String, Vec<Station>>>,
    timers: Mutex<Timers>,
}

impl AppState {
    fn change_settings(&self, f: impl FnOnce(&mut Settings)) -> Settings {
        let mut s = self.settings.lock().unwrap();
        f(&mut s);
        if let Err(e) = self.store.save(&s) {
            log::error!("save settings: {e}");
        }
        s.clone()
    }

    /// Keeps the window's place in memory; `persist` also writes it to disk.
    /// Moves and resizes only update memory, closing and quitting save.
    fn remember_window(&self, geometry: Option<WindowGeometry>, persist: bool) {
        let mut s = self.settings.lock().unwrap();
        if geometry.is_some() {
            s.window = geometry;
        }
        if persist && let Err(e) = self.store.save(&s) {
            log::error!("save settings: {e}");
        }
    }

    fn focus_state(&self) -> FocusState {
        let t = self.timers.lock().unwrap();
        focus::snapshot(&t.pomodoro, &t.sleep, Instant::now())
    }

    /// Radio ducks on breaks; the sleep fade lowers radio and ambient together.
    fn apply_gains(&self) {
        let now = Instant::now();
        let (on_break, sleep_gain) = {
            let t = self.timers.lock().unwrap();
            (t.pomodoro.phase().is_break(), t.sleep.gain(now))
        };
        let ambient_on = self.settings.lock().unwrap().ambient_on;
        let duck = if on_break {
            focus::BREAK_RADIO_GAIN
        } else {
            1.0
        };
        self.player.set_radio_gain(duck * sleep_gain);
        let master = if ambient_on { sleep_gain } else { 0.0 };
        self.player.ambient().master.set(master);
    }

    fn chime_for(&self, phase: Phase) {
        match phase {
            Phase::Focus => self.player.chime(ChimeKind::FocusStarts),
            Phase::ShortBreak | Phase::LongBreak => self.player.chime(ChimeKind::BreakStarts),
            Phase::Idle => {}
        }
    }

    /// One timer step: phase changes, sleep timer end, gains. Returns the new state
    /// and whether the sleep timer just switched everything off.
    fn tick(&self) -> (FocusState, bool) {
        let now = Instant::now();
        let (entered, sleep_over) = {
            let mut t = self.timers.lock().unwrap();
            (t.pomodoro.tick(now), t.sleep.tick(now))
        };
        if let Some(phase) = entered {
            self.chime_for(phase);
        }
        if sleep_over {
            self.player.stop();
            self.change_settings(|s| s.ambient_on = false);
        }
        self.apply_gains();
        (self.focus_state(), sleep_over)
    }
}

#[tauri::command]
fn moods() -> &'static [Mood] {
    radio::MOODS
}

#[tauri::command]
async fn stations(mood: String, state: tauri::State<'_, AppState>) -> Result<Vec<Station>, String> {
    if let Some(list) = state.cache.lock().unwrap().get(&mood) {
        return Ok(list.clone());
    }
    let tag = radio::MOODS
        .iter()
        .find(|m| m.id == mood)
        .map(|m| m.tag)
        .ok_or_else(|| format!("Нет настроения {mood}"))?;
    let list = tauri::async_runtime::spawn_blocking(move || radio::by_tag(tag))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    state.cache.lock().unwrap().insert(mood, list.clone());
    Ok(list)
}

#[tauri::command]
async fn search(query: String) -> Result<Vec<Station>, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    tauri::async_runtime::spawn_blocking(move || radio::by_name(&query))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn play(station: Station, state: tauri::State<'_, AppState>) {
    state.change_settings(|s| s.last_station = Some(station.clone()));
    state.player.play(station);
}

#[tauri::command]
fn stop(state: tauri::State<'_, AppState>) {
    state.player.stop();
}

#[tauri::command]
fn toggle(state: tauri::State<'_, AppState>) {
    let last = state.settings.lock().unwrap().last_station.clone();
    state.player.toggle(last);
}

// Slider commands are async so the settings write on every drag step
// stays off the main thread, where sync commands run.
#[tauri::command]
async fn set_volume(volume: f32, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let volume = volume.clamp(0.0, 1.0);
    state.player.set_volume(volume);
    state.change_settings(|s| s.volume = volume);
    Ok(())
}

#[tauri::command]
fn player_state(state: tauri::State<'_, AppState>) -> PlayerState {
    state.player.state()
}

#[tauri::command]
fn settings(state: tauri::State<'_, AppState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn toggle_favorite(station: Station, state: tauri::State<'_, AppState>) -> Vec<Station> {
    state
        .change_settings(|s| s.toggle_favorite(station))
        .favorites
}

#[tauri::command]
fn focus_state(state: tauri::State<'_, AppState>) -> FocusState {
    state.focus_state()
}

/// Sends the new timer state right away instead of waiting for the next tick.
fn focus_changed(app: &AppHandle, state: &AppState) -> FocusState {
    state.apply_gains();
    let snap = state.focus_state();
    let _ = app.emit("focus-state", &snap);
    set_dock_badge(app, badge_text(&snap));
    update_tray(app);
    snap
}

#[tauri::command]
fn focus_toggle(app: AppHandle, state: tauri::State<'_, AppState>) -> FocusState {
    let started = {
        let mut t = state.timers.lock().unwrap();
        let was_idle = t.pomodoro.phase() == Phase::Idle;
        t.pomodoro.toggle(Instant::now());
        was_idle
    };
    if started {
        state.chime_for(Phase::Focus);
    }
    focus_changed(&app, &state)
}

#[tauri::command]
fn focus_skip(app: AppHandle, state: tauri::State<'_, AppState>) -> FocusState {
    let phase = state.timers.lock().unwrap().pomodoro.skip(Instant::now());
    state.chime_for(phase);
    focus_changed(&app, &state)
}

#[tauri::command]
fn focus_reset(app: AppHandle, state: tauri::State<'_, AppState>) -> FocusState {
    state.timers.lock().unwrap().pomodoro.reset();
    focus_changed(&app, &state)
}

#[tauri::command]
fn set_pomodoro(
    config: PomodoroConfig,
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> FocusState {
    let config = config.sanitized();
    state.timers.lock().unwrap().pomodoro.set_config(config);
    state.change_settings(|s| s.pomodoro = config);
    focus_changed(&app, &state)
}

#[tauri::command]
fn set_sleep(minutes: u32, app: AppHandle, state: tauri::State<'_, AppState>) -> FocusState {
    state
        .timers
        .lock()
        .unwrap()
        .sleep
        .set(minutes.min(24 * 60), Instant::now());
    focus_changed(&app, &state)
}

#[tauri::command]
fn ambient_sounds() -> &'static [Sound] {
    ambient::SOUNDS
}

#[tauri::command]
async fn set_ambient_level(
    id: String,
    level: f32,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    if !ambient::SOUNDS.iter().any(|s| s.id == id) {
        return Err(format!("Нет звука {id}"));
    }
    let level = level.clamp(0.0, 1.0);
    state.player.ambient().set_level(&id, level);
    state.change_settings(|s| {
        s.ambient_levels.insert(id, level);
    });
    Ok(())
}

#[tauri::command]
fn set_ambient_on(on: bool, state: tauri::State<'_, AppState>) {
    state.change_settings(|s| s.ambient_on = on);
    state.apply_gains();
}

#[derive(Serialize)]
struct EqInfo {
    bands_hz: [f32; 10],
    max_db: f32,
    presets: &'static [Preset],
    settings: EqSettings,
}

#[tauri::command]
fn eq_info(state: tauri::State<'_, AppState>) -> EqInfo {
    EqInfo {
        bands_hz: eq::BANDS_HZ,
        max_db: eq::MAX_DB,
        presets: eq::PRESETS,
        settings: state.player.eq().get(),
    }
}

#[tauri::command]
async fn set_eq(
    settings: EqSettings,
    state: tauri::State<'_, AppState>,
) -> Result<EqSettings, String> {
    let settings = settings.sanitized();
    state.player.eq().set(settings.clone());
    state.change_settings(|s| s.eq = settings.clone());
    Ok(settings)
}

#[tauri::command]
fn set_language(
    lang: String,
    state: tauri::State<'_, AppState>,
    menu: tauri::State<'_, tray::TrayMenu>,
) {
    menu.set_language(&lang);
    state.change_settings(|s| s.lang = Some(lang));
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

/// Dock badge: the pomodoro clock while a session is set, nothing when idle.
fn badge_text(focus: &FocusState) -> Option<String> {
    if focus.phase == Phase::Idle {
        return None;
    }
    let clock = focus::clock(focus.remaining_secs);
    Some(if focus.running {
        clock
    } else {
        format!("‖ {clock}")
    })
}

#[cfg(target_os = "macos")]
fn set_dock_badge(app: &AppHandle, text: Option<String>) {
    let _ = app.run_on_main_thread(move || {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::NSString;
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let label = text.as_deref().map(NSString::from_str);
        NSApplication::sharedApplication(mtm)
            .dockTile()
            .setBadgeLabel(label.as_deref());
    });
}

#[cfg(not(target_os = "macos"))]
fn set_dock_badge(_app: &AppHandle, _text: Option<String>) {}

fn open_window(app: &AppHandle) {
    let saved = app
        .try_state::<AppState>()
        .and_then(|state| state.settings.lock().unwrap().window);
    if let Err(e) = window::open(app, saved) {
        log::error!("open window: {e}");
    }
}

fn toggle_playback(app: &AppHandle) {
    let state = app.state::<AppState>();
    let last = state.settings.lock().unwrap().last_station.clone();
    state.player.toggle(last);
}

fn update_tray(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        tray::update(app, &state.player.state(), &state.focus_state());
    }
}

/// Spectrum bars as bytes (0..=255) for a cheap event payload.
fn quantize(levels: &[f32; N_BANDS]) -> Vec<u8> {
    levels
        .iter()
        .map(|l| (l.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect()
}

fn spawn_spectrum(app: AppHandle, analyzer: Analyzer) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("spectrum".into())
        .spawn(move || {
            let mut analyzer = analyzer;
            let mut was_silent = true;
            loop {
                if app.get_webview_window(window::LABEL).is_none() {
                    // Nobody is looking: no FFTs, and the bars restart from zero.
                    was_silent = true;
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                let bars = quantize(&analyzer.frame());
                let silent = bars.iter().all(|&b| b == 0);
                if !(silent && was_silent) {
                    let _ = app.emit("spectrum", &bars);
                }
                was_silent = silent;
                std::thread::sleep(SPECTRUM_FRAME);
            }
        })
        .map(|_| ())
}

fn spawn_focus(app: AppHandle) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("focus".into())
        .spawn(move || {
            let mut last: Option<FocusState> = None;
            let mut last_badge: Option<String> = None;
            loop {
                std::thread::sleep(FOCUS_TICK);
                let (snap, sleep_over) = app.state::<AppState>().tick();
                if sleep_over {
                    let _ = app.emit("ambient-on", false);
                }
                if last.as_ref() != Some(&snap) {
                    let _ = app.emit("focus-state", &snap);
                    update_tray(&app);
                    let badge = badge_text(&snap);
                    if badge != last_badge {
                        set_dock_badge(&app, badge.clone());
                        last_badge = badge;
                    }
                    last = Some(snap);
                }
            }
        })
        .map(|_| ())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let store = Store::new(&app.path().app_data_dir()?);
            let loaded = store.load();
            let volume = loaded.volume;
            let pomodoro = loaded.pomodoro;
            let ambient_levels = loaded.ambient_levels.clone();
            let eq_settings = loaded.eq.clone();
            let lang = loaded.lang.clone().unwrap_or_else(|| "en".into());
            let settings = Arc::new(Mutex::new(loaded));

            let handle = app.handle().clone();
            let player = PlayerHandle::spawn(
                volume,
                Arc::new(move |state: PlayerState| {
                    let _ = handle.emit("player-state", &state);
                    let h = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
                        update_tray(&h);
                        if let Some(media) = h.try_state::<Media>() {
                            media.update(&state);
                        }
                    });
                }),
            );

            let settings_for_media = settings.clone();
            app.manage(Media::new(player.clone(), move || {
                settings_for_media.lock().unwrap().last_station.clone()
            }));
            for (id, level) in &ambient_levels {
                player.ambient().set_level(id, *level);
            }
            player.eq().set(eq_settings);
            let analyzer = Analyzer::new(player.taps());
            app.manage(AppState {
                player,
                settings,
                store,
                cache: Mutex::new(HashMap::new()),
                timers: Mutex::new(Timers {
                    pomodoro: Pomodoro::new(pomodoro),
                    sleep: SleepTimer::default(),
                }),
            });
            app.state::<AppState>().apply_gains();

            let menu = tray::setup(
                app.handle(),
                &lang,
                tray::Handlers {
                    open: open_window,
                    toggle: toggle_playback,
                },
            )?;
            app.manage(menu);
            update_tray(app.handle());

            spawn_focus(app.handle().clone())?;
            spawn_spectrum(app.handle().clone(), analyzer)?;
            open_window(app.handle());
            Ok(())
        })
        .on_window_event(|win, event| {
            if win.label() != window::LABEL {
                return;
            }
            let app = win.app_handle();
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let geometry = || {
                app.get_webview_window(window::LABEL)
                    .and_then(|w| window::geometry(&w))
            };
            match event {
                WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                    state.remember_window(geometry(), false)
                }
                WindowEvent::CloseRequested { .. } => state.remember_window(geometry(), true),
                WindowEvent::Destroyed => window::closed(app),
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            moods,
            stations,
            search,
            play,
            stop,
            toggle,
            set_volume,
            player_state,
            settings,
            toggle_favorite,
            focus_state,
            focus_toggle,
            focus_skip,
            focus_reset,
            set_pomodoro,
            set_sleep,
            ambient_sounds,
            set_ambient_level,
            set_ambient_on,
            eq_info,
            set_eq,
            set_language,
            quit
        ])
        .build(tauri::generate_context!())
        .expect("error while building tapedeck")
        .run(|app, event| match event {
            // Closing the window keeps the music playing from the menu bar;
            // Cmd+Q and "quit" still exit (they don't come with `code: None`).
            RunEvent::ExitRequested {
                code: None, api, ..
            } => api.prevent_exit(),
            // Quitting with the window open: keep where it was.
            RunEvent::Exit => {
                if let Some(state) = app.try_state::<AppState>() {
                    let geometry = app
                        .get_webview_window(window::LABEL)
                        .and_then(|w| window::geometry(&w));
                    state.remember_window(geometry, true);
                }
            }
            #[cfg(target_os = "macos")]
            RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => open_window(app),
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus_at(phase: Phase, running: bool, secs: u64) -> FocusState {
        FocusState {
            phase,
            running,
            remaining_secs: secs,
            done: 0,
            config: PomodoroConfig::default(),
            sleep_remaining_secs: None,
        }
    }

    #[test]
    fn badge_shows_timer_only_while_a_session_is_set() {
        assert_eq!(badge_text(&focus_at(Phase::Idle, false, 1500)), None);
        assert_eq!(
            badge_text(&focus_at(Phase::Focus, true, 1453)).as_deref(),
            Some("24:13")
        );
        assert_eq!(
            badge_text(&focus_at(Phase::ShortBreak, false, 299)).as_deref(),
            Some("‖ 04:59")
        );
    }

    #[test]
    fn quantize_maps_and_clamps() {
        let mut levels = [0.0; N_BANDS];
        levels[0] = 1.0;
        levels[1] = 0.5;
        levels[2] = 2.0;
        levels[3] = -1.0;
        let q = quantize(&levels);
        assert_eq!(&q[..4], &[255, 128, 255, 0]);
        assert_eq!(q.len(), N_BANDS);
    }
}

pub mod ambient;
pub mod dsp;
pub mod focus;
pub mod icy;
mod media;
pub mod player;
pub mod radio;
mod store;

use ambient::{ChimeKind, Sound};
use focus::{FocusState, Phase, Pomodoro, PomodoroConfig, SleepTimer};
use media::Media;
use player::{PlayerHandle, PlayerState, Status};
use radio::{Mood, Station};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{Settings, Store};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_positioner::{Position, WindowExt};

const TRAY_ID: &str = "main";
const TITLE_MAX_CHARS: usize = 32;
const FOCUS_TICK: Duration = Duration::from_millis(250);
const POPOVER: &str = "main";
/// A tray click this soon after the popover closed is the click that closed it.
const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// When the popover was last closed. The popover is created on open and destroyed
/// on close, so WebKit's processes don't hold memory while it is hidden.
#[derive(Default)]
struct Popover {
    closed_at: Mutex<Option<Instant>>,
}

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
fn set_show_title(show: bool, app: AppHandle, state: tauri::State<'_, AppState>) {
    state.change_settings(|s| s.show_title = show);
    update_tray(&app);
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

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max - 1).collect();
        format!("{}…", cut.trim_end())
    }
}

fn now_playing_text(state: &PlayerState) -> Option<String> {
    let station = state.station.as_ref()?;
    match state.status {
        Status::Playing => Some(state.title.clone().unwrap_or_else(|| station.name.clone())),
        Status::Connecting => Some(format!("{} · подключение", station.name)),
        Status::Error => Some(format!("{} · ошибка", station.name)),
        Status::Stopped => None,
    }
}

/// Menu bar text: the pomodoro timer when one is set, then the track if enabled.
fn tray_title(player: &PlayerState, show_title: bool, focus: &FocusState) -> Option<String> {
    let timer = (focus.phase != Phase::Idle).then(|| {
        let mark = if !focus.running {
            "‖"
        } else if focus.phase.is_break() {
            "○"
        } else {
            "●"
        };
        format!("{mark} {}", focus::clock(focus.remaining_secs))
    });
    let track = now_playing_text(player)
        .filter(|_| show_title)
        .map(|t| shorten(&t, TITLE_MAX_CHARS));
    match (timer, track) {
        (Some(a), Some(b)) => Some(format!("{a} · {b}")),
        (a, b) => a.or(b),
    }
}

fn update_tray(app: &AppHandle) {
    let (Some(tray), Some(state)) = (app.tray_by_id(TRAY_ID), app.try_state::<AppState>()) else {
        return;
    };
    let player = state.player.state();
    let show_title = state.settings.lock().unwrap().show_title;
    let focus = state.focus_state();
    let text = now_playing_text(&player);
    let _ = tray.set_tooltip(Some(text.as_deref().unwrap_or("Tapedeck")));
    let _ = tray.set_title(tray_title(&player, show_title, &focus));
}

fn close_popover(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(POPOVER) {
        *app.state::<Popover>().closed_at.lock().unwrap() = Some(Instant::now());
        let _ = win.destroy();
    }
}

fn open_popover(app: &AppHandle, position: Position) -> tauri::Result<()> {
    let win = WebviewWindowBuilder::new(app, POPOVER, WebviewUrl::App("index.html".into()))
        .title("Tapedeck")
        .inner_size(340.0, 520.0)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        // Same as the page background, so there is no white flash while it loads.
        .background_color(Color(0x1d, 0x1a, 0x22, 0xff))
        .build()?;
    let _ = win.move_window(position);
    win.show()?;
    win.set_focus()?;
    Ok(())
}

fn toggle_window(app: &AppHandle) {
    if app.get_webview_window(POPOVER).is_some() {
        close_popover(app);
        return;
    }
    let just_closed = app
        .state::<Popover>()
        .closed_at
        .lock()
        .unwrap()
        .is_some_and(|t| t.elapsed() < REOPEN_GUARD);
    if !just_closed && let Err(e) = open_popover(app, Position::TrayCenter) {
        log::error!("open popover: {e}");
    }
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let toggle_item = MenuItem::with_id(app, "toggle", "Играть / Стоп", true, None::<&str>)?;
    let focus_item =
        MenuItem::with_id(app, "focus", "Помодоро: старт / пауза", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Выйти из Tapedeck", true, Some("CmdOrCtrl+Q"))?;
    let menu = Menu::with_items(app, &[&toggle_item, &focus_item, &quit_item])?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(icon)
        .tooltip("Tapedeck")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "toggle" => {
                let state = app.state::<AppState>();
                let last = state.settings.lock().unwrap().last_station.clone();
                state.player.toggle(last);
            }
            "focus" => {
                focus_toggle(app.clone(), app.state::<AppState>());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_positioner::init())
        .manage(Popover::default())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let store = Store::new(&app.path().app_data_dir()?);
            let loaded = store.load();
            let volume = loaded.volume;
            let pomodoro = loaded.pomodoro;
            let ambient_levels = loaded.ambient_levels.clone();
            let settings = Arc::new(Mutex::new(loaded));

            let handle = app.handle().clone();
            let player = PlayerHandle::spawn(
                volume,
                Arc::new(move |state: PlayerState| {
                    let _ = handle.emit("player-state", &state);
                    update_tray(&handle);
                    let h = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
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

            let handle = app.handle().clone();
            std::thread::Builder::new()
                .name("focus".into())
                .spawn(move || {
                    let mut last: Option<FocusState> = None;
                    loop {
                        std::thread::sleep(FOCUS_TICK);
                        let (snap, sleep_over) = handle.state::<AppState>().tick();
                        if sleep_over {
                            let _ = handle.emit("ambient-on", false);
                        }
                        if last.as_ref() != Some(&snap) {
                            let _ = handle.emit("focus-state", &snap);
                            update_tray(&handle);
                            last = Some(snap);
                        }
                    }
                })?;

            setup_tray(app.handle())?;

            // Dev aid: open the popover at launch (there is no tray click to position it by).
            #[cfg(debug_assertions)]
            if std::env::var_os("TAPEDECK_SHOW").is_some() {
                open_popover(app.handle(), Position::TopRight)?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Behave like a menu bar popover: clicking elsewhere closes it.
            if let WindowEvent::Focused(false) = event {
                close_popover(window.app_handle());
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
            set_show_title,
            focus_state,
            focus_toggle,
            focus_skip,
            focus_reset,
            set_pomodoro,
            set_sleep,
            ambient_sounds,
            set_ambient_level,
            set_ambient_on,
            quit
        ])
        .build(tauri::generate_context!())
        .expect("error while building tapedeck")
        .run(|_app, event| {
            // Closing the popover closes the last window; only "Выйти" (code Some) quits.
            if let RunEvent::ExitRequested {
                code: None, api, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorten_keeps_short_and_cuts_long() {
        assert_eq!(shorten("abc", 5), "abc");
        assert_eq!(shorten("abcdefgh", 5), "abcd…");
        assert_eq!(shorten("Джаз радио", 6), "Джаз…");
    }

    fn player(status: Status, title: Option<&str>) -> PlayerState {
        PlayerState {
            status,
            station: Some(Station {
                id: "1".into(),
                name: "Lofi 24/7".into(),
                url: String::new(),
                codec: "MP3".into(),
                bitrate: 128,
                favicon: String::new(),
                country: String::new(),
                tags: String::new(),
            }),
            title: title.map(Into::into),
            error: None,
            volume: 1.0,
        }
    }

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
    fn tray_title_combines_timer_and_track() {
        let idle = focus_at(Phase::Idle, false, 1500);
        let playing = player(Status::Playing, Some("Artist - Song"));
        assert_eq!(tray_title(&playing, false, &idle), None);
        assert_eq!(
            tray_title(&playing, true, &idle).as_deref(),
            Some("Artist - Song")
        );

        let focus = focus_at(Phase::Focus, true, 1453);
        assert_eq!(
            tray_title(&playing, false, &focus).as_deref(),
            Some("● 24:13")
        );
        assert_eq!(
            tray_title(&playing, true, &focus).as_deref(),
            Some("● 24:13 · Artist - Song")
        );

        let brk = focus_at(Phase::ShortBreak, true, 299);
        assert_eq!(
            tray_title(&playing, false, &brk).as_deref(),
            Some("○ 04:59")
        );
        let paused = focus_at(Phase::Focus, false, 600);
        let stopped = player(Status::Stopped, None);
        assert_eq!(
            tray_title(&stopped, true, &paused).as_deref(),
            Some("‖ 10:00")
        );
    }
}

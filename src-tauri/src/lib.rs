pub mod icy;
mod media;
pub mod player;
pub mod radio;
mod store;

use media::Media;
use player::{PlayerHandle, PlayerState, Status};
use radio::{Mood, Station};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use store::{Settings, Store};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_positioner::{Position, WindowExt};

const TRAY_ID: &str = "main";
const TITLE_MAX_CHARS: usize = 32;

struct AppState {
    player: PlayerHandle,
    settings: Arc<Mutex<Settings>>,
    store: Store,
    cache: Mutex<HashMap<String, Vec<Station>>>,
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

#[tauri::command]
fn set_volume(volume: f32, state: tauri::State<'_, AppState>) {
    let volume = volume.clamp(0.0, 1.0);
    state.player.set_volume(volume);
    state.change_settings(|s| s.volume = volume);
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
    update_tray(&app, &state.player.state(), show);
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

fn update_tray(app: &AppHandle, state: &PlayerState, show_title: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let text = now_playing_text(state);
    let _ = tray.set_tooltip(Some(text.as_deref().unwrap_or("Tapedeck")));
    let title = text
        .filter(|_| show_title)
        .map(|t| shorten(&t, TITLE_MAX_CHARS));
    let _ = tray.set_title(title);
}

fn toggle_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if win.is_visible().unwrap_or(false) {
        let _ = win.hide();
    } else {
        let _ = win.move_window(Position::TrayCenter);
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let toggle_item = MenuItem::with_id(app, "toggle", "Играть / Стоп", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Выйти из Tapedeck", true, Some("CmdOrCtrl+Q"))?;
    let menu = Menu::with_items(app, &[&toggle_item, &quit_item])?;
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
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let store = Store::new(&app.path().app_data_dir()?);
            let settings = Arc::new(Mutex::new(store.load()));
            let volume = settings.lock().unwrap().volume;

            let handle = app.handle().clone();
            let settings_for_events = settings.clone();
            let player = PlayerHandle::spawn(
                volume,
                Arc::new(move |state: PlayerState| {
                    let _ = handle.emit("player-state", &state);
                    let show_title = settings_for_events.lock().unwrap().show_title;
                    update_tray(&handle, &state, show_title);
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
            app.manage(AppState {
                player,
                settings,
                store,
                cache: Mutex::new(HashMap::new()),
            });

            setup_tray(app.handle())?;

            // Dev aid: open the popover at launch (there is no tray click to position it by).
            #[cfg(debug_assertions)]
            if std::env::var_os("TAPEDECK_SHOW").is_some()
                && let Some(win) = app.get_webview_window("main")
            {
                let _ = win.move_window(Position::TopRight);
                let _ = win.show();
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Behave like a menu bar popover: clicking elsewhere hides it.
            if let WindowEvent::Focused(false) = event {
                let _ = window.hide();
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
            quit
        ])
        .run(tauri::generate_context!())
        .expect("error while running tapedeck");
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
}

//! Menu bar icon: always there while the app runs, also when the window is closed.
//! Left click opens the window; the menu has show, play/stop and quit.

use crate::focus::{self, FocusState, Phase};
use crate::player::{PlayerState, Status};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Wry};

const TRAY_ID: &str = "main";
const TOOLTIP_MAX_CHARS: usize = 60;

/// Menu labels: show, play/stop, quit. Same language ids as `ui/i18n.js`.
fn labels(lang: &str) -> [&'static str; 3] {
    match lang {
        "ru" => ["Открыть Tapedeck", "Играть / Стоп", "Выйти из Tapedeck"],
        "zh" => ["显示 Tapedeck", "播放 / 停止", "退出 Tapedeck"],
        "hi" => ["Tapedeck खोलें", "चलाएँ / रोकें", "Tapedeck बंद करें"],
        "es" => [
            "Mostrar Tapedeck",
            "Reproducir / parar",
            "Salir de Tapedeck",
        ],
        "ar" => ["إظهار Tapedeck", "تشغيل / إيقاف", "إنهاء Tapedeck"],
        "fr" => ["Afficher Tapedeck", "Lecture / arrêt", "Quitter Tapedeck"],
        "bn" => ["Tapedeck দেখান", "চালান / থামান", "Tapedeck বন্ধ করুন"],
        "pt" => ["Mostrar Tapedeck", "Tocar / parar", "Sair do Tapedeck"],
        "id" => [
            "Tampilkan Tapedeck",
            "Putar / henti",
            "Keluar dari Tapedeck",
        ],
        _ => ["Show Tapedeck", "Play / Stop", "Quit Tapedeck"],
    }
}

/// The menu items, kept to relabel them when the language changes.
pub struct TrayMenu {
    show: MenuItem<Wry>,
    toggle: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

impl TrayMenu {
    pub fn set_language(&self, lang: &str) {
        let [show, toggle, quit] = labels(lang);
        for (item, text) in [
            (&self.show, show),
            (&self.toggle, toggle),
            (&self.quit, quit),
        ] {
            if let Err(e) = item.set_text(text) {
                log::error!("tray menu text: {e}");
            }
        }
    }
}

pub struct Handlers {
    pub open: fn(&AppHandle),
    pub toggle: fn(&AppHandle),
}

pub fn setup(app: &AppHandle, lang: &str, handlers: Handlers) -> tauri::Result<TrayMenu> {
    let [show, toggle, quit] = labels(lang);
    let menu_items = TrayMenu {
        show: MenuItem::with_id(app, "show", show, true, None::<&str>)?,
        toggle: MenuItem::with_id(app, "toggle", toggle, true, None::<&str>)?,
        quit: MenuItem::with_id(app, "quit", quit, true, None::<&str>)?,
    };
    let menu = Menu::with_items(
        app,
        &[&menu_items.show, &menu_items.toggle, &menu_items.quit],
    )?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
    let Handlers { open, toggle } = handlers;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(icon)
        .tooltip("Tapedeck")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => open(app),
            "toggle" => toggle(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(menu_items)
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max - 1).collect();
        format!("{}…", cut.trim_end())
    }
}

/// Tooltip: what is playing, or just the app name.
pub fn tooltip(player: &PlayerState) -> String {
    let Some(station) = player.station.as_ref() else {
        return "Tapedeck".into();
    };
    let text = match player.status {
        Status::Playing => match &player.title {
            Some(title) => format!("{title} · {}", station.name),
            None => station.name.clone(),
        },
        Status::Connecting | Status::Error => station.name.clone(),
        Status::Stopped => return "Tapedeck".into(),
    };
    shorten(&text, TOOLTIP_MAX_CHARS)
}

/// Text next to the icon: the pomodoro clock while a session is set.
pub fn title(focus: &FocusState) -> Option<String> {
    if focus.phase == Phase::Idle {
        return None;
    }
    let mark = if !focus.running {
        "‖"
    } else if focus.phase.is_break() {
        "○"
    } else {
        "●"
    };
    Some(format!("{mark} {}", focus::clock(focus.remaining_secs)))
}

pub fn update(app: &AppHandle, player: &PlayerState, focus: &FocusState) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tooltip(player)));
        let _ = tray.set_title(title(focus));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::focus::PomodoroConfig;
    use crate::radio::Station;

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
            volume: 0.5,
        }
    }

    fn focus_at(phase: Phase, running: bool) -> FocusState {
        FocusState {
            phase,
            running,
            remaining_secs: 1453,
            done: 0,
            config: PomodoroConfig::default(),
            sleep_remaining_secs: None,
        }
    }

    #[test]
    fn tooltip_shows_track_and_station_while_playing() {
        assert_eq!(
            tooltip(&player(Status::Playing, Some("Song"))),
            "Song · Lofi 24/7"
        );
        assert_eq!(tooltip(&player(Status::Connecting, None)), "Lofi 24/7");
        assert_eq!(tooltip(&player(Status::Stopped, Some("Song"))), "Tapedeck");
        let long = "x".repeat(100);
        assert_eq!(
            tooltip(&player(Status::Playing, Some(&long)))
                .chars()
                .count(),
            TOOLTIP_MAX_CHARS
        );
    }

    #[test]
    fn title_marks_focus_break_and_pause() {
        assert_eq!(title(&focus_at(Phase::Idle, false)), None);
        assert_eq!(
            title(&focus_at(Phase::Focus, true)).as_deref(),
            Some("● 24:13")
        );
        assert_eq!(
            title(&focus_at(Phase::ShortBreak, true)).as_deref(),
            Some("○ 24:13")
        );
        assert_eq!(
            title(&focus_at(Phase::Focus, false)).as_deref(),
            Some("‖ 24:13")
        );
    }

    #[test]
    fn every_ui_language_has_menu_labels() {
        for lang in ["zh", "hi", "es", "ar", "fr", "bn", "pt", "ru", "id"] {
            assert_ne!(labels(lang), labels("en"), "{lang}");
        }
        assert_eq!(labels("xx"), labels("en"));
    }
}

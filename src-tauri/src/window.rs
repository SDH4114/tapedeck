//! The main window: created on demand, destroyed on close, remembered between runs.
//!
//! While the window exists the app shows in the Dock; once it is closed (Cmd+W)
//! the app keeps playing from the menu bar only. Cmd+Q quits for real.

use serde::{Deserialize, Serialize};
use tauri::window::Color;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "main";
/// One fixed size (Haos: a cassette that changed with the window looked bad;
/// at this size it is shown whole and every tab fits). Saved sizes from older
/// versions are clamped to it.
pub const DEFAULT_SIZE: (f64, f64) = (440.0, 820.0);
pub const MIN_SIZE: (f64, f64) = DEFAULT_SIZE;
pub const MAX_SIZE: (f64, f64) = DEFAULT_SIZE;
/// How much of the title bar must stay on a screen for a saved spot to be reused.
const VISIBLE_MARGIN: f64 = 80.0;
/// The page background, shown while the web view loads.
const BACKGROUND: Color = Color(0xe8, 0x6a, 0x1f, 0xff);

/// Outer position and inner size of the window, in logical pixels.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A screen rectangle in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl WindowGeometry {
    /// Size clamped to the allowed range; NaN or garbage falls back to the default.
    pub fn sanitized_size(&self) -> (f64, f64) {
        let fix =
            |v: f64, d: f64, lo: f64, hi: f64| if v.is_finite() { v.clamp(lo, hi) } else { d };
        (
            fix(self.width, DEFAULT_SIZE.0, MIN_SIZE.0, MAX_SIZE.0),
            fix(self.height, DEFAULT_SIZE.1, MIN_SIZE.1, MAX_SIZE.1),
        )
    }

    /// The saved spot is reused only if the top of the window, where it can be
    /// dragged, is still on some screen (a monitor may have been unplugged).
    pub fn is_reachable(&self, screens: &[Screen]) -> bool {
        if !(self.x.is_finite() && self.y.is_finite()) {
            return false;
        }
        let (width, _) = self.sanitized_size();
        screens.iter().any(|s| {
            let overlap_x = (self.x + width).min(s.x + s.width) - self.x.max(s.x);
            let top_inside = self.y >= s.y && self.y < s.y + s.height - VISIBLE_MARGIN;
            overlap_x >= VISIBLE_MARGIN && top_inside
        })
    }
}

fn screens(app: &AppHandle) -> Vec<Screen> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let scale = m.scale_factor();
            let pos = m.position().to_logical::<f64>(scale);
            let size = m.size().to_logical::<f64>(scale);
            Screen {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
            }
        })
        .collect()
}

/// Current geometry of a live window, if it can be read.
pub fn geometry(win: &WebviewWindow) -> Option<WindowGeometry> {
    let scale = win.scale_factor().ok()?;
    let pos = win.outer_position().ok()?.to_logical::<f64>(scale);
    let size = win.inner_size().ok()?.to_logical::<f64>(scale);
    Some(WindowGeometry {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    })
}

/// Dock icon only while the window exists.
#[cfg(target_os = "macos")]
fn show_in_dock(app: &AppHandle, visible: bool) {
    use tauri::ActivationPolicy;
    let policy = if visible {
        ActivationPolicy::Regular
    } else {
        ActivationPolicy::Accessory
    };
    if let Err(e) = app.set_activation_policy(policy) {
        log::error!("activation policy: {e}");
    }
}

#[cfg(not(target_os = "macos"))]
fn show_in_dock(_app: &AppHandle, _visible: bool) {}

/// Shows the window, creating it at its saved place if it was closed.
pub fn open(app: &AppHandle, saved: Option<WindowGeometry>) -> tauri::Result<()> {
    if let Some(win) = app.get_webview_window(LABEL) {
        win.unminimize()?;
        win.show()?;
        return win.set_focus();
    }
    show_in_dock(app, true);
    let (width, height) = saved.map_or(DEFAULT_SIZE, |g| g.sanitized_size());
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("Tapedeck")
        .inner_size(width, height)
        .min_inner_size(MIN_SIZE.0, MIN_SIZE.1)
        .max_inner_size(MAX_SIZE.0, MAX_SIZE.1)
        .resizable(false)
        .maximizable(false)
        .background_color(BACKGROUND);
    builder = match saved.filter(|g| g.is_reachable(&screens(app))) {
        Some(g) => builder.position(g.x, g.y),
        None => builder.center(),
    };
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
    }
    let win = builder.build()?;
    // After an Accessory -> Regular switch the app is not active by itself.
    #[cfg(target_os = "macos")]
    app.show()?;
    win.set_focus()
}

/// Called once the window is gone: the app leaves the Dock, the tray stays.
pub fn closed(app: &AppHandle) {
    show_in_dock(app, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Screen = Screen {
        x: 0.0,
        y: 0.0,
        width: 1512.0,
        height: 982.0,
    };
    const LEFT: Screen = Screen {
        x: -1920.0,
        y: -200.0,
        width: 1920.0,
        height: 1080.0,
    };

    fn at(x: f64, y: f64) -> WindowGeometry {
        WindowGeometry {
            x,
            y,
            width: 440.0,
            height: 780.0,
        }
    }

    #[test]
    fn spot_on_a_screen_is_reused() {
        assert!(at(600.0, 100.0).is_reachable(&[MAIN]));
        // Partly off the right edge is fine while enough of the top shows.
        assert!(at(1300.0, 100.0).is_reachable(&[MAIN]));
        assert!(at(-1500.0, -100.0).is_reachable(&[MAIN, LEFT]));
    }

    #[test]
    fn spot_on_a_missing_or_far_screen_is_dropped() {
        assert!(
            !at(-1500.0, -100.0).is_reachable(&[MAIN]),
            "monitor unplugged"
        );
        assert!(
            !at(1490.0, 100.0).is_reachable(&[MAIN]),
            "only a sliver visible"
        );
        assert!(
            !at(600.0, 960.0).is_reachable(&[MAIN]),
            "title bar below the screen"
        );
        assert!(
            !at(600.0, -50.0).is_reachable(&[MAIN]),
            "title bar above the screen"
        );
        assert!(!at(f64::NAN, 0.0).is_reachable(&[MAIN]));
        assert!(!at(600.0, 100.0).is_reachable(&[]));
    }

    #[test]
    fn size_is_clamped_and_garbage_falls_back() {
        let g = WindowGeometry {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 5000.0,
        };
        assert_eq!(g.sanitized_size(), (MIN_SIZE.0, MAX_SIZE.1));
        let g = WindowGeometry {
            width: f64::NAN,
            height: f64::INFINITY,
            ..g
        };
        assert_eq!(g.sanitized_size(), DEFAULT_SIZE);
    }
}

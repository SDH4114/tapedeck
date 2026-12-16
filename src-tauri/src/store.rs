//! Settings and favorites, stored as JSON in the app data folder.

use crate::eq::EqSettings;
use crate::focus::PomodoroConfig;
use crate::radio::Station;
use crate::window::WindowGeometry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub volume: f32,
    pub favorites: Vec<Station>,
    pub last_station: Option<Station>,
    /// Slider position per ambient sound id, 0..1.
    pub ambient_levels: BTreeMap<String, f32>,
    /// Master switch for the ambient mix; levels are kept while it is off.
    pub ambient_on: bool,
    pub pomodoro: PomodoroConfig,
    pub eq: EqSettings,
    /// Interface language id from the UI (`ui/i18n.js`), used for the tray menu.
    pub lang: Option<String>,
    /// Where the window was when it was last closed, in logical pixels.
    pub window: Option<WindowGeometry>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 0.7,
            favorites: Vec::new(),
            last_station: None,
            ambient_levels: BTreeMap::new(),
            ambient_on: false,
            pomodoro: PomodoroConfig::default(),
            eq: EqSettings::default(),
            lang: None,
            window: None,
        }
    }
}

impl Settings {
    /// Adds the station, or removes it if it is already a favorite.
    pub fn toggle_favorite(&mut self, station: Station) {
        if let Some(i) = self.favorites.iter().position(|s| s.id == station.id) {
            self.favorites.remove(i);
        } else {
            self.favorites.push(station);
        }
    }
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("settings.json"),
        }
    }

    /// Missing or broken file gives defaults: settings must never block startup.
    pub fn load(&self) -> Settings {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, settings: &Settings) -> anyhow::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(settings)?)?;
        std::fs::rename(tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station(id: &str) -> Station {
        Station {
            id: id.into(),
            name: id.into(),
            url: format!("http://{id}"),
            codec: "MP3".into(),
            bitrate: 128,
            favicon: String::new(),
            country: String::new(),
            tags: String::new(),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tapedeck-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn roundtrip() {
        let dir = temp_dir("roundtrip");
        let store = Store::new(&dir);
        assert_eq!(store.load(), Settings::default());

        let mut s = Settings {
            volume: 0.3,
            ..Default::default()
        };
        s.toggle_favorite(station("a"));
        s.last_station = Some(station("a"));
        store.save(&s).unwrap();
        assert_eq!(store.load(), s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_file_gives_defaults_and_partial_file_fills_defaults() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(&dir);
        std::fs::write(dir.join("settings.json"), "{not json").unwrap();
        assert_eq!(store.load(), Settings::default());
        std::fs::write(dir.join("settings.json"), r#"{"volume":0.5}"#).unwrap();
        assert_eq!(store.load().volume, 0.5);
        assert!(store.load().favorites.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn phase_one_file_loads_with_new_defaults() {
        let dir = temp_dir("phase1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"volume":0.4,"favorites":[],"last_station":null,"show_title":true}"#,
        )
        .unwrap();
        let s = Store::new(&dir).load();
        assert_eq!(s.volume, 0.4);
        assert!(!s.ambient_on);
        assert!(s.ambient_levels.is_empty());
        assert_eq!(s.pomodoro, PomodoroConfig::default());
        assert_eq!(s.eq, EqSettings::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn toggle_favorite_adds_and_removes() {
        let mut s = Settings::default();
        s.toggle_favorite(station("a"));
        s.toggle_favorite(station("b"));
        s.toggle_favorite(station("a"));
        assert_eq!(s.favorites, vec![station("b")]);
    }
}

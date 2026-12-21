//! Settings and favorites, stored as JSON in the app data folder. The library
//! (subscriptions, episode positions, downloads) has its own file next to it.

use crate::eq::EqSettings;
use crate::focus::PomodoroConfig;
use crate::local::MusicIndex;
use crate::radio::Station;
use crate::shelf::Library;
use crate::window::WindowGeometry;
use serde::de::DeserializeOwned;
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
    pub prefs: Prefs,
    /// Folders scanned for music, absolute paths.
    pub music_folders: Vec<String>,
    /// Stations the user added by address (ids start with `custom:`).
    pub custom_stations: Vec<Station>,
    /// The Tapedeck folder was laid out as Music / Podcasts / Books.
    pub folders_v2: bool,
}

/// Choices from the settings screen.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// Clicks and clunks when pressing buttons (played by the UI).
    pub ui_sounds: bool,
    pub ui_sounds_volume: f32,
    pub skip_back_secs: u32,
    pub skip_forward_secs: u32,
    /// Audiobooks go on to the next chapter by themselves.
    pub autoplay_chapters: bool,
    /// Re-encode YouTube audio to mono Ogg Vorbis inside the app.
    pub compact_downloads: bool,
    /// None means `~/Music/Tapedeck/YouTube`.
    pub download_dir: Option<String>,
    /// Every file (podcasts, books, downloads, music) plays at this speed; radio at 1.
    pub speed: f32,
    /// Leaves out long pauses in podcasts and books.
    pub trim_silence: bool,
    pub shuffle: bool,
    /// The music queue starts over after the last track.
    pub repeat: bool,
    /// The Tapedeck folder, scanned as the "Tapedeck" music shelf.
    /// None means `~/Music/Tapedeck`. (The name is kept for old settings files.)
    pub my_lofi_dir: Option<String>,
    /// The playing song next to the menu bar icon, as on the LCD.
    pub tray_track: bool,
    /// Whose YouTube cookies yt-dlp reads: "auto" (Zen, else Firefox), "none",
    /// or a `--cookies-from-browser` value from `browsers::available`.
    pub yt_browser: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            ui_sounds: true,
            ui_sounds_volume: 0.5,
            skip_back_secs: 15,
            skip_forward_secs: 30,
            autoplay_chapters: true,
            compact_downloads: true,
            download_dir: None,
            speed: 1.0,
            trim_silence: false,
            shuffle: false,
            repeat: true,
            my_lofi_dir: None,
            tray_track: false,
            yt_browser: "auto".into(),
        }
    }
}

pub const SKIP_CHOICES: [u32; 5] = [5, 10, 15, 30, 60];
pub const SPEED_CHOICES: [f32; 8] = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

impl Prefs {
    pub fn sanitized(mut self) -> Self {
        self.ui_sounds_volume = self.ui_sounds_volume.clamp(0.0, 1.0);
        let nearest = |v: u32| {
            *SKIP_CHOICES
                .iter()
                .min_by_key(|c| c.abs_diff(v))
                .expect("choices")
        };
        self.skip_back_secs = nearest(self.skip_back_secs);
        self.skip_forward_secs = nearest(self.skip_forward_secs);
        let absolute = |d: Option<String>| {
            d.map(|d| d.trim().to_string())
                .filter(|d| d.starts_with('/'))
        };
        self.download_dir = absolute(self.download_dir);
        self.my_lofi_dir = absolute(self.my_lofi_dir);
        self.speed = *SPEED_CHOICES
            .iter()
            .min_by(|a, b| (*a - self.speed).abs().total_cmp(&(*b - self.speed).abs()))
            .expect("choices");
        self
    }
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
            prefs: Prefs::default(),
            music_folders: Vec::new(),
            custom_stations: Vec::new(),
            folders_v2: false,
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

    /// Settings back to their defaults. What the user collected stays:
    /// favorites, own stations, music folders, the last station and the window spot.
    pub fn reset(&self) -> Settings {
        Settings {
            favorites: self.favorites.clone(),
            custom_stations: self.custom_stations.clone(),
            music_folders: self.music_folders.clone(),
            last_station: self.last_station.clone(),
            window: self.window,
            folders_v2: self.folders_v2,
            ..Settings::default()
        }
    }
}

pub struct Store {
    path: PathBuf,
    library: PathBuf,
    music: PathBuf,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("settings.json"),
            library: dir.join("library.json"),
            music: dir.join("music.json"),
        }
    }

    /// Missing or broken file gives defaults: settings must never block startup.
    pub fn load(&self) -> Settings {
        load_json(&self.path)
    }

    pub fn save(&self, settings: &Settings) -> anyhow::Result<()> {
        save_json(&self.path, settings, true)
    }

    pub fn load_music(&self) -> MusicIndex {
        load_json(&self.music)
    }

    /// A cache of tags: losing it only means reading them again.
    pub fn save_music(&self, index: &MusicIndex) -> anyhow::Result<()> {
        save_json(&self.music, index, false)
    }

    pub fn load_library(&self) -> Library {
        load_json(&self.library)
    }

    /// Compact JSON: positions are saved every few seconds while listening.
    pub fn save_library(&self, library: &Library) -> anyhow::Result<()> {
        save_json(&self.library, library, false)
    }
}

fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_json<T: Serialize>(path: &Path, value: &T, pretty: bool) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = if pretty {
        serde_json::to_string_pretty(value)?
    } else {
        serde_json::to_string(value)?
    };
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_keeps_collections_only() {
        let st = Station {
            id: "custom:1".into(),
            name: "Mine".into(),
            url: "http://x".into(),
            codec: String::new(),
            bitrate: 0,
            favicon: String::new(),
            country: String::new(),
            tags: String::new(),
        };
        let mut s = Settings {
            volume: 0.2,
            favorites: vec![st.clone()],
            custom_stations: vec![st.clone()],
            music_folders: vec!["/m".into()],
            lang: Some("ru".into()),
            ambient_on: true,
            ..Settings::default()
        };
        s.prefs.speed = 2.0;
        s.eq.enabled = !s.eq.enabled;
        let r = s.reset();
        assert_eq!(r.favorites, vec![st.clone()]);
        assert_eq!(r.custom_stations, vec![st]);
        assert_eq!(r.music_folders, vec!["/m".to_string()]);
        assert_eq!(r.volume, Settings::default().volume);
        assert_eq!(r.lang, None);
        assert!(!r.ambient_on || Settings::default().ambient_on);
        assert_eq!(r.prefs, Prefs::default());
        assert_eq!(r.eq, Settings::default().eq);
    }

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

    #[test]
    fn prefs_without_yt_browser_load() {
        let old: Prefs = serde_json::from_str(r#"{"speed": 1.5, "shuffle": true}"#).unwrap();
        assert_eq!(old.yt_browser, "auto");
        assert!(old.shuffle);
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
    fn prefs_are_sanitized() {
        let p = Prefs {
            ui_sounds_volume: 3.0,
            skip_back_secs: 12,
            skip_forward_secs: 1000,
            download_dir: Some("relative/dir".into()),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(p.ui_sounds_volume, 1.0);
        assert_eq!(p.skip_back_secs, 10);
        assert_eq!(p.skip_forward_secs, 60);
        assert_eq!(p.download_dir, None);
        let p = Prefs {
            download_dir: Some(" /Users/me/Pods ".into()),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(p.download_dir.as_deref(), Some("/Users/me/Pods"));
        let p = Prefs {
            speed: 1.6,
            my_lofi_dir: Some("beats".into()),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(p.speed, 1.5);
        assert_eq!(p.my_lofi_dir, None);
        assert_eq!(
            Prefs {
                speed: 9.0,
                ..Default::default()
            }
            .sanitized()
            .speed,
            3.0
        );
    }

    #[test]
    fn library_roundtrip_in_its_own_file() {
        let dir = temp_dir("library");
        let store = Store::new(&dir);
        assert_eq!(store.load_library(), Library::default());
        let mut lib = Library::default();
        lib.shows.push(crate::shelf::Show {
            id: "pod:1".into(),
            kind: crate::shelf::ShowKind::Podcast,
            title: "T".into(),
            author: String::new(),
            feed: "https://f".into(),
            artwork: String::new(),
        });
        store.save_library(&lib).unwrap();
        assert_eq!(store.load_library(), lib);
        assert!(dir.join("library.json").exists());
        assert!(!dir.join("settings.json").exists());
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

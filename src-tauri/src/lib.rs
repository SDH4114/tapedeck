pub mod ambient;
pub mod analyzer;
pub mod browsers;
pub mod chapters;
pub mod dsp;
pub mod eq;
pub mod focus;
pub mod fragments;
pub mod icy;
pub mod local;
mod media;
pub mod player;
pub mod radio;
pub mod remote;
pub mod shelf;
mod store;
pub mod stretch;
mod tray;
pub mod update;
mod window;
pub mod youtube;
pub mod ytcache;
pub mod ytlist;

use ambient::{ChimeKind, Sound};
use analyzer::{Analyzer, N_BANDS};
use eq::{EqSettings, Preset};
use focus::{FocusState, Phase, Pomodoro, PomodoroConfig, SleepTimer};
use local::MusicIndex;
use media::Media;
use player::{PlayerHandle, PlayerState, Status};
use radio::{Mood, Station};
use serde::{Deserialize, Serialize};
use shelf::{Bookmark, Episode, Library, Show, ShowKind};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{Prefs, Settings, Store};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use window::WindowGeometry;

const FOCUS_TICK: Duration = Duration::from_millis(250);
/// About 30 frames per second for the spectrum while the window is open.
const SPECTRUM_FRAME: Duration = Duration::from_millis(33);
/// The spot in an episode is written to disk at least this often while it plays.
const PROGRESS_SAVE_SECS: f64 = 5.0;
/// Music folders are walked again this often to pick up new files.
const MUSIC_RESCAN: Duration = Duration::from_secs(15);
/// "Previous" within this many seconds of a track's start goes to the track before.
const RESTART_TRACK_SECS: f64 = 3.0;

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
    library: Mutex<Library>,
    /// Episode lists fetched this session, by show id.
    episodes: Mutex<HashMap<String, Vec<Episode>>>,
    /// The list the current episode was started from: the next chapter comes from it.
    queue: Mutex<Vec<Episode>>,
    /// Stations on screen, so media keys can step through them with the window closed.
    station_list: Mutex<Vec<Station>>,
    saved: Mutex<SavedSpot>,
    downloading: AtomicBool,
    updating: AtomicBool,
    /// Latest GitHub releases by repo, with when they were fetched.
    releases: Mutex<HashMap<&'static str, (Instant, update::Release)>>,
    /// The app's own tools (yt-dlp), in the app data folder.
    bin_dir: PathBuf,
    music: Mutex<MusicIndex>,
    /// Set to rescan the music folders at the next watcher step.
    music_dirty: AtomicBool,
    /// Pause at the end of the current chapter or file.
    sleep_chapter: AtomicBool,
    yt_lists: Arc<ytcache::ListCache>,
}

/// What `track_progress` last wrote, to save only on real change.
#[derive(Default)]
struct SavedSpot {
    episode: Option<String>,
    position: f64,
    active: bool,
    ended_handled: Option<String>,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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

    /// A release fetched less than `RELEASE_CACHE` ago.
    fn release_cache(&self, repo: &'static str) -> Option<update::Release> {
        let cache = self.releases.lock().unwrap();
        let (at, r) = cache.get(repo)?;
        (at.elapsed() < RELEASE_CACHE).then(|| r.clone())
    }

    fn remember_release(&self, repo: &'static str, release: update::Release) {
        self.releases
            .lock()
            .unwrap()
            .insert(repo, (Instant::now(), release));
    }

    /// The `--cookies-from-browser` value for the chosen browser, if any.
    fn yt_cookies(&self) -> Option<String> {
        browsers::resolve(&self.prefs().yt_browser, &home_dir())
    }

    fn prefs(&self) -> Prefs {
        self.settings.lock().unwrap().prefs.clone()
    }

    fn change_library<T>(&self, f: impl FnOnce(&mut Library) -> T) -> T {
        let mut lib = self.library.lock().unwrap();
        let out = f(&mut lib);
        if let Err(e) = self.store.save_library(&lib) {
            log::error!("save library: {e}");
        }
        out
    }

    /// Saves the spot in the current episode every few seconds and on pause;
    /// when an episode ends, marks it done and goes on to the next chapter.
    fn track_progress(&self) {
        let s = self.player.state();
        let Some(ep) = s.episode.clone() else { return };
        let active = s.is_active();
        let mut saved = self.saved.lock().unwrap();
        if s.ended {
            if saved.ended_handled.as_deref() == Some(ep.id.as_str()) {
                return;
            }
            saved.ended_handled = Some(ep.id.clone());
            saved.episode = None;
            drop(saved);
            if ep.keeps_spot() {
                self.change_library(|lib| lib.mark_done(&ep, unix_now()));
            }
            // "Sleep at the end of the chapter": the file's end is that end.
            if self.sleep_chapter.swap(false, Ordering::SeqCst) {
                return;
            }
            self.advance_queue(&ep);
            return;
        }
        saved.ended_handled = None;
        if !ep.keeps_spot() {
            return;
        }
        let changed = saved.episode.as_deref() != Some(ep.id.as_str())
            || saved.active != active
            || (s.position_secs - saved.position).abs() >= PROGRESS_SAVE_SECS;
        // Still connecting at the old spot: nothing new to keep.
        if !changed || s.status == Status::Connecting {
            return;
        }
        saved.episode = Some(ep.id.clone());
        saved.position = s.position_secs;
        saved.active = active;
        drop(saved);
        self.change_library(|lib| lib.record(&ep, s.position_secs, s.duration_secs, unix_now()));
    }

    /// On quit: keep the exact spot, not the last 5-second mark.
    fn save_spot_now(&self) {
        let s = self.player.state();
        if let Some(ep) = s
            .episode
            .filter(Episode::keeps_spot)
            .filter(|_| !s.ended && s.status != Status::Connecting)
        {
            self.change_library(|lib| {
                lib.record(&ep, s.position_secs, s.duration_secs, unix_now())
            });
        }
    }

    /// After an item ends: the next track of the music or YouTube queue (from
    /// the top again with repeat on), or the next chapter of a book or long video.
    fn advance_queue(&self, ended: &Episode) {
        let prefs = self.prefs();
        if ended.plays_as_track() {
            if let Some(next) = self.queue_neighbour(ended, 1, prefs.repeat) {
                self.play_from_queue(next, 0.0);
            }
            return;
        }
        if matches!(ended.kind, ShowKind::Book | ShowKind::Youtube)
            && prefs.autoplay_chapters
            && let Some(next) = self.queue_neighbour(ended, 1, false)
        {
            let at = self.library.lock().unwrap().resume_at(&next);
            self.play_from_queue(next, at);
        }
    }

    /// Plays an item of the queue; for YouTube the two after it are resolved
    /// meanwhile, so going on takes about a second.
    fn play_from_queue(&self, episode: Episode, at: f64) {
        let repeat = self.prefs().repeat;
        let after: Vec<String> = [1, 2]
            .into_iter()
            .filter_map(|n| self.queue_neighbour(&episode, n, repeat))
            .filter_map(|e| e.url.strip_prefix("yt:").map(str::to_string))
            .collect();
        self.player.play_episode(episode, at);
        youtube::Resolver::global().prefetch(&after);
    }

    fn queue_neighbour(&self, current: &Episode, delta: i64, wrap: bool) -> Option<Episode> {
        let queue = self.queue.lock().unwrap();
        neighbour(&queue, &current.id, delta, wrap).map(|i| queue[i].clone())
    }

    /// Pauses at the next chapter mark when "sleep at chapter end" is on.
    fn check_chapter_sleep(&self) -> bool {
        if !self.sleep_chapter.load(Ordering::SeqCst) {
            return false;
        }
        let s = self.player.state();
        if s.status != Status::Playing {
            return false;
        }
        let Some((_, Some(next))) = chapters::around(&s.chapters, s.position_secs) else {
            return false;
        };
        if s.position_secs < next - 0.3 {
            return false;
        }
        self.sleep_chapter.store(false, Ordering::SeqCst);
        self.player.pause();
        // Resume right at the start of the next chapter.
        self.player.seek(next);
        true
    }

    /// Previous/next: another station for radio, a skip back or forward in an episode.
    fn step(&self, delta: i32) {
        let s = self.player.state();
        if let Some(ep) = s.episode.as_ref().filter(|e| e.plays_as_track()) {
            if delta < 0 && s.position_secs > RESTART_TRACK_SECS {
                self.player.play_episode(ep.clone(), 0.0);
            } else if let Some(next) = self.queue_neighbour(ep, i64::from(delta.signum()), true) {
                self.play_from_queue(next, 0.0);
            }
            return;
        }
        if s.episode.is_some() {
            let p = self.prefs();
            let secs = if delta < 0 {
                -f64::from(p.skip_back_secs)
            } else {
                f64::from(p.skip_forward_secs)
            };
            self.player.skip(secs);
            return;
        }
        let list = {
            let shown = self.station_list.lock().unwrap();
            if shown.is_empty() {
                self.settings.lock().unwrap().favorites.clone()
            } else {
                shown.clone()
            }
        };
        if list.is_empty() {
            return;
        }
        let current = s
            .station
            .or_else(|| self.settings.lock().unwrap().last_station.clone());
        let n = list.len() as i64;
        let i = current
            .and_then(|c| list.iter().position(|x| x.id == c.id))
            .map(|i| i as i64);
        let next = match i {
            Some(i) => (i + i64::from(delta)).rem_euclid(n),
            None if delta > 0 => 0,
            None => n - 1,
        };
        let station = list[next as usize].clone();
        self.change_settings(|s| s.last_station = Some(station.clone()));
        self.player.play(station);
    }

    /// Podcast-like downloads (the downloads list): `Podcasts` in the Tapedeck folder.
    fn download_dir(&self) -> PathBuf {
        match self.prefs().download_dir {
            Some(d) => PathBuf::from(d),
            None => self.my_lofi_dir().join(PODCASTS_FOLDER),
        }
    }

    /// Where downloads filed as music go; scanned with the rest of the Tapedeck folder.
    fn music_home(&self) -> PathBuf {
        self.my_lofi_dir().join(MUSIC_FOLDER)
    }

    /// Every file or folder in here is a book on the shelf.
    fn books_dir(&self) -> PathBuf {
        self.my_lofi_dir().join(BOOKS_FOLDER)
    }

    fn focus_state(&self) -> FocusState {
        let mut snap = {
            let t = self.timers.lock().unwrap();
            focus::snapshot(&t.pomodoro, &t.sleep, Instant::now())
        };
        snap.sleep_chapter = self.sleep_chapter.load(Ordering::SeqCst);
        snap
    }

    /// The Tapedeck folder: `Music`, `Podcasts`, `Books` inside. Everything in
    /// it but podcasts and books is the "Tapedeck" music shelf.
    fn my_lofi_dir(&self) -> PathBuf {
        match self.prefs().my_lofi_dir {
            Some(d) => PathBuf::from(d),
            None => default_tapedeck_dir(),
        }
    }

    fn music_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self
            .settings
            .lock()
            .unwrap()
            .music_folders
            .iter()
            .map(PathBuf::from)
            .collect();
        dirs.push(self.my_lofi_dir());
        dirs
    }

    /// Lays out the Tapedeck folder as Music / Podcasts / Books. Once: moves
    /// what the 1.1 betas left in `YouTube` into `Podcasts` (keeping their place
    /// in the library) and loose tracks in the folder itself into `Music`.
    fn migrate_folders(&self) {
        let root = self.my_lofi_dir();
        for dir in [self.music_home(), self.download_dir(), self.books_dir()] {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log::warn!("create {}: {e}", dir.display());
            }
        }
        if self.settings.lock().unwrap().folders_v2 {
            return;
        }
        let files = |dir: &std::path::Path| -> Vec<PathBuf> {
            std::fs::read_dir(dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_file())
                        .filter(|p| {
                            !p.file_name()
                                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let old = root.join(OLD_DOWNLOADS_FOLDER);
        if self.prefs().download_dir.is_none() && old.is_dir() {
            let podcasts = self.download_dir();
            for from in files(&old) {
                let Some(name) = from.file_name() else {
                    continue;
                };
                let to = podcasts.join(name);
                if to.exists() || std::fs::rename(&from, &to).is_err() {
                    log::warn!("could not move {}", from.display());
                    continue;
                }
                let (from_s, to_s) = (
                    from.to_string_lossy().into_owned(),
                    to.to_string_lossy().into_owned(),
                );
                self.change_library(|lib| {
                    for d in lib.downloads.iter_mut().filter(|d| d.url == from_s) {
                        d.url = to_s.clone();
                    }
                    // A book keeps its id (and so its progress); only the path changes.
                    for show in lib.shows.iter_mut().filter(|s| s.feed == from_s) {
                        show.feed = to_s.clone();
                    }
                });
            }
            // Finder leaves .DS_Store behind; the folder goes only if nothing else is left.
            let _ = std::fs::remove_file(old.join(".DS_Store"));
            let _ = std::fs::remove_dir(&old);
        }
        for from in files(&root).into_iter().filter(|p| local::is_music(p)) {
            if let Err(e) = move_clean(&from, &self.music_home()) {
                log::warn!("{}: {e}", from.display());
            }
        }
        self.change_settings(|s| s.folders_v2 = true);
        self.music_dirty.store(true, Ordering::SeqCst);
    }

    /// Books in the `Books` folder: each file or folder there is a book on the
    /// shelf, and a book whose file is gone leaves it. True when the shelf changed.
    fn sync_books(&self) -> bool {
        let dir = self.books_dir();
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return false;
        };
        let found: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                !p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .filter(|p| p.is_dir() || local::is_book_file(p))
            .collect();
        let (known, gone): (Vec<String>, Vec<String>) = {
            let lib = self.library.lock().unwrap();
            let mine = lib.shows.iter().filter(|s| {
                s.id.starts_with("local:") && std::path::Path::new(&s.feed).starts_with(&dir)
            });
            (
                lib.shows.iter().map(|s| s.feed.clone()).collect(),
                mine.filter(|s| !std::path::Path::new(&s.feed).exists())
                    .map(|s| s.id.clone())
                    .collect(),
            )
        };
        let new: Vec<_> = found
            .iter()
            .filter(|p| !known.contains(&p.to_string_lossy().into_owned()))
            .filter_map(|p| local::book_show(p).ok())
            .collect();
        if new.is_empty() && gone.is_empty() {
            return false;
        }
        self.change_library(|lib| {
            lib.shows.retain(|s| !gone.contains(&s.id));
            for show in &new {
                if !lib.shows.iter().any(|s| s.id == show.id) {
                    lib.shows.push(show.clone());
                }
            }
        });
        true
    }

    /// Walks the music folders; saves and returns true when something changed.
    fn rescan_music(&self) -> bool {
        let dirs = self.music_dirs();
        let old = self.music.lock().unwrap().clone();
        // Podcasts and books are speech; they have their own lists.
        let skip = [self.download_dir(), self.books_dir()];
        let (index, changed) = local::rescan_skipping(&dirs, &skip, &old);
        if changed {
            if let Err(e) = self.store.save_music(&index) {
                log::error!("save music: {e}");
            }
            *self.music.lock().unwrap() = index;
        }
        changed
    }

    fn music_view(&self) -> MusicView {
        let lofi_dir = self.my_lofi_dir();
        let index = self.music.lock().unwrap();
        let (mut my_lofi, mut tracks) = (Vec::new(), Vec::new());
        for t in &index.tracks {
            if std::path::Path::new(&t.path).starts_with(&lofi_dir) {
                my_lofi.push(local::track_episode(t, local::LOFI_SHOW));
            } else {
                tracks.push(local::track_episode(t, local::MUSIC_SHOW));
            }
        }
        MusicView {
            folders: self.settings.lock().unwrap().music_folders.clone(),
            my_lofi_dir: lofi_dir,
            my_lofi,
            tracks,
        }
    }

    fn apply_playback_prefs(&self, prefs: &Prefs) {
        self.player.set_speed(prefs.speed);
        self.player.set_trim_silence(prefs.trim_silence);
        let cookies = browsers::resolve(&prefs.yt_browser, &home_dir());
        // Another account: lists read with the old cookies go.
        self.yt_lists.set_browser(cookies.clone());
        youtube::Resolver::configure(self.bin_dir.clone(), cookies);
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
        self.check_chapter_sleep();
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
    state.sleep_chapter.store(false, Ordering::SeqCst);
    state
        .timers
        .lock()
        .unwrap()
        .sleep
        .set(minutes.min(24 * 60), Instant::now());
    focus_changed(&app, &state)
}

/// Pause at the end of the chapter (or of the file) instead of after N minutes.
#[tauri::command]
fn set_sleep_chapter(
    on: bool,
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<FocusState, String> {
    if on && state.player.state().episode.is_none() {
        return Err("Сначала включи выпуск или книгу".into());
    }
    if on {
        state.timers.lock().unwrap().sleep.set(0, Instant::now());
    }
    state.sleep_chapter.store(on, Ordering::SeqCst);
    Ok(focus_changed(&app, &state))
}

#[tauri::command]
fn set_speed(speed: f32, state: tauri::State<'_, AppState>) -> Prefs {
    let prefs = state
        .change_settings(|s| {
            s.prefs.speed = speed;
            s.prefs = s.prefs.clone().sanitized();
        })
        .prefs;
    state.apply_playback_prefs(&prefs);
    prefs
}

#[derive(Serialize)]
struct MusicView {
    folders: Vec<String>,
    my_lofi_dir: PathBuf,
    my_lofi: Vec<Episode>,
    tracks: Vec<Episode>,
}

#[tauri::command]
fn music_library(state: tauri::State<'_, AppState>) -> MusicView {
    state.music_view()
}

// Async commands run on worker threads, so tag reading of a big new folder
// does not stall the window (sync commands run on the main thread).
#[tauri::command]
async fn rescan_music(state: tauri::State<'_, AppState>) -> Result<MusicView, String> {
    state.rescan_music();
    Ok(state.music_view())
}

/// Asks for a folder and adds it to the music folders.
#[tauri::command]
async fn add_music_folder(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<MusicView, String> {
    let picked = app.dialog().file().blocking_pick_folder();
    let Some(path) = picked.and_then(|p| p.as_path().map(|p| p.to_path_buf())) else {
        return Ok(state.music_view());
    };
    let path = path.to_string_lossy().into_owned();
    state.change_settings(|s| {
        if !s.music_folders.contains(&path) {
            s.music_folders.push(path);
        }
    });
    state.rescan_music();
    Ok(state.music_view())
}

#[tauri::command]
async fn remove_music_folder(
    path: String,
    state: tauri::State<'_, AppState>,
) -> Result<MusicView, String> {
    state.change_settings(|s| s.music_folders.retain(|f| *f != path));
    state.rescan_music();
    Ok(state.music_view())
}

/// Creates the "My lo-fi" folder if needed and shows it in Finder.
#[tauri::command]
fn open_my_lofi(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let dir = state.my_lofi_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    state.music_dirty.store(true, Ordering::SeqCst);
    std::process::Command::new("/usr/bin/open")
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Shows a local file selected in Finder (to drag it into Telegram and so on).
#[tauri::command]
fn reveal_file(path: String) -> Result<(), String> {
    let p = std::path::Path::new(&path);
    if !p.is_absolute() || !p.is_file() {
        return Err("Файл не найден".into());
    }
    std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(p)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The queue shuffled (Fisher–Yates) with the chosen item first.
fn shuffled(mut queue: Vec<Episode>, first: &str) -> Vec<Episode> {
    let mut rng = dsp::Rng::new(unix_now() as u32 | 1);
    for i in (1..queue.len()).rev() {
        let j = (rng.next_u32() as usize) % (i + 1);
        queue.swap(i, j);
    }
    if let Some(i) = queue.iter().position(|e| e.id == first) {
        let chosen = queue.remove(i);
        queue.insert(0, chosen);
    }
    queue
}

/// Plays a track; the queue is the list on screen, shuffled when shuffle is on.
#[tauri::command]
fn play_music(episode: Episode, queue: Vec<Episode>, state: tauri::State<'_, AppState>) {
    let queue = if state.prefs().shuffle {
        shuffled(queue, &episode.id)
    } else {
        queue
    };
    *state.queue.lock().unwrap() = queue;
    state.player.play_episode(episode, 0.0);
}

/// Plays a YouTube video; `queue` is the playable list on screen. Short videos
/// play on like music (shuffled when shuffle is on), long ones resume where they stopped.
#[tauri::command]
fn play_youtube(episode: Episode, queue: Vec<Episode>, state: tauri::State<'_, AppState>) {
    let queue = if episode.plays_as_track() && state.prefs().shuffle {
        shuffled(queue, &episode.id)
    } else {
        queue
    };
    let at = state.library.lock().unwrap().resume_at(&episode);
    *state.queue.lock().unwrap() = queue;
    state.play_from_queue(episode, at);
}

/// Asks for an audiobook file (M4B, MP3…) or folder and adds it to the books.
#[tauri::command]
async fn add_local_book(
    folder: bool,
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<Show>, String> {
    let dialog = app.dialog().file();
    let picked = if folder {
        dialog.blocking_pick_folder()
    } else {
        dialog
            .add_filter("Audio", &["m4b", "m4a", "mp3", "aac", "flac", "ogg", "wav"])
            .blocking_pick_file()
    };
    let Some(path) = picked.and_then(|p| p.as_path().map(|p| p.to_path_buf())) else {
        return Ok(None);
    };
    let show = blocking(move || local::book_show(&path)).await?;
    state.change_library(|lib| {
        if !lib.shows.iter().any(|s| s.id == show.id) {
            lib.shows.push(show.clone());
        }
    });
    state.episodes.lock().unwrap().remove(&show.id);
    Ok(Some(show))
}

#[derive(Serialize)]
struct OpmlImport {
    found: usize,
    added: usize,
}

/// Asks for an OPML file and subscribes to its podcasts.
#[tauri::command]
async fn import_opml(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<OpmlImport>, String> {
    let picked = app
        .dialog()
        .file()
        .add_filter("OPML", &["opml", "xml"])
        .blocking_pick_file();
    let Some(path) = picked.and_then(|p| p.as_path().map(|p| p.to_path_buf())) else {
        return Ok(None);
    };
    let shows = blocking(move || {
        let xml = std::fs::read_to_string(&path)?;
        let feeds = shelf::parse_opml(&xml);
        anyhow::ensure!(!feeds.is_empty(), "В файле нет подкастов");
        // A few feeds at a time: each one is a request to a different host.
        let mut shows = Vec::new();
        for chunk in feeds.chunks(8) {
            let handles: Vec<_> = chunk
                .iter()
                .map(|f| {
                    let f = shelf::OpmlFeed {
                        title: f.title.clone(),
                        feed: f.feed.clone(),
                    };
                    std::thread::spawn(move || shelf::feed_show(&f))
                })
                .collect();
            shows.extend(handles.into_iter().filter_map(|h| h.join().ok()));
        }
        Ok(shows)
    })
    .await?;
    let found = shows.len();
    let added = state.change_library(|lib| lib.add_feeds(shows));
    Ok(Some(OpmlImport { found, added }))
}

/// Asks where to save and writes the podcast subscriptions as OPML.
#[tauri::command]
async fn export_opml(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<String>, String> {
    let xml = shelf::to_opml(&state.library.lock().unwrap().shows);
    let picked = app
        .dialog()
        .file()
        .add_filter("OPML", &["opml"])
        .set_file_name("Tapedeck podcasts.opml")
        .blocking_save_file();
    let Some(path) = picked.and_then(|p| p.as_path().map(|p| p.to_path_buf())) else {
        return Ok(None);
    };
    std::fs::write(&path, xml).map_err(|e| e.to_string())?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

/// Bookmarks the current spot of the playing episode.
#[tauri::command]
fn add_bookmark(state: tauri::State<'_, AppState>) -> Result<Vec<Bookmark>, String> {
    let s = state.player.state();
    let ep = s
        .episode
        .filter(|e| e.kind != ShowKind::Music)
        .ok_or("Сейчас не играет выпуск или книга")?;
    Ok(state.change_library(|lib| lib.add_bookmark(&ep.id, s.position_secs, unix_now())))
}

#[tauri::command]
fn remove_bookmark(
    episode_id: String,
    position: f64,
    state: tauri::State<'_, AppState>,
) -> Vec<Bookmark> {
    state.change_library(|lib| lib.remove_bookmark(&episode_id, position))
}

#[tauri::command]
fn bookmarks(episode_id: String, state: tauri::State<'_, AppState>) -> Vec<Bookmark> {
    state.library.lock().unwrap().bookmarks_of(&episode_id)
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
fn step(delta: i32, state: tauri::State<'_, AppState>) {
    state.step(delta);
}

#[tauri::command]
fn set_station_list(stations: Vec<Station>, state: tauri::State<'_, AppState>) {
    *state.station_list.lock().unwrap() = stations;
}

#[tauri::command]
fn seek(position: f64, state: tauri::State<'_, AppState>) {
    if position.is_finite() {
        state.player.seek(position);
    }
}

/// Jumps to a spot in the loaded episode and plays from there (chapters, bookmarks).
#[tauri::command]
fn play_at(position: f64, state: tauri::State<'_, AppState>) {
    if let Some(ep) = state.player.state().episode
        && position.is_finite()
    {
        state.player.play_episode(ep, position.max(0.0));
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn podcast_search(query: String) -> Result<Vec<Show>, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    blocking(move || shelf::search_podcasts(&query)).await
}

#[tauri::command]
async fn book_search(query: String) -> Result<Vec<Show>, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    blocking(move || shelf::search_books(&query)).await
}

/// Episodes of a show with saved positions; `refresh` fetches the feed again.
#[tauri::command]
async fn show_episodes(
    show: Show,
    refresh: bool,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<Episode>, String> {
    let cached = if refresh {
        None
    } else {
        state.episodes.lock().unwrap().get(&show.id).cloned()
    };
    let mut list = match cached {
        Some(list) => list,
        None => {
            let s = show.clone();
            let list = blocking(move || shelf::episodes(&s)).await?;
            state
                .episodes
                .lock()
                .unwrap()
                .insert(show.id.clone(), list.clone());
            list
        }
    };
    state.library.lock().unwrap().annotate(&mut list);
    Ok(list)
}

#[derive(Serialize)]
struct LibraryView {
    shows: Vec<Show>,
    #[serde(rename = "continue")]
    continue_listening: Vec<Episode>,
    downloads: Vec<Episode>,
}

#[tauri::command]
fn library(state: tauri::State<'_, AppState>) -> LibraryView {
    let lib = state.library.lock().unwrap();
    LibraryView {
        shows: lib.shows.clone(),
        continue_listening: lib.continue_listening(),
        downloads: lib.downloads(),
    }
}

#[tauri::command]
fn toggle_subscribe(show: Show, state: tauri::State<'_, AppState>) -> Vec<Show> {
    state.change_library(|lib| {
        lib.toggle_show(show);
        lib.shows.clone()
    })
}

/// Plays an episode from where it was left; `queue` is the list it came from.
#[tauri::command]
fn play_episode(episode: Episode, queue: Vec<Episode>, state: tauri::State<'_, AppState>) {
    let at = state.library.lock().unwrap().resume_at(&episode);
    *state.queue.lock().unwrap() = queue;
    state.player.play_episode(episode, at);
}

#[tauri::command]
fn mark_played(episode: Episode, state: tauri::State<'_, AppState>) {
    state.change_library(|lib| lib.mark_done(&episode, unix_now()));
}

#[derive(Serialize)]
struct DownloadStatus {
    tools: youtube::Tools,
    dir: PathBuf,
    busy: bool,
}

#[tauri::command]
fn download_status(state: tauri::State<'_, AppState>) -> DownloadStatus {
    DownloadStatus {
        tools: youtube::Tools::find(&state.bin_dir),
        dir: state.download_dir(),
        busy: state.downloading.load(Ordering::SeqCst),
    }
}

#[derive(Serialize, Clone)]
struct DownloadProgress {
    stage: youtube::Stage,
    progress: f32,
}

/// One download at a time; progress goes out as `download-progress` events.
#[tauri::command]
async fn yt_download(
    url: String,
    target: Option<DownloadTarget>,
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Episode, String> {
    let target = target.unwrap_or(DownloadTarget::Podcast);
    if state.downloading.swap(true, Ordering::SeqCst) {
        return Err("Уже идёт загрузка".into());
    }
    let dir = state.download_dir();
    // Music keeps YouTube's stereo AAC: the compact mono file is for speech.
    let compact = state.prefs().compact_downloads && target != DownloadTarget::Music;
    let bin_dir = state.bin_dir.clone();
    let emitter = app.clone();
    let result = blocking(move || {
        let tools = youtube::Tools::find(&bin_dir);
        let mut last = (youtube::Stage::Download, -1.0f32);
        youtube::download(&url, &dir, compact, &tools, |stage, progress| {
            // A few events per percent are enough for a progress bar.
            if stage != last.0 || progress - last.1 >= 0.01 || progress >= 1.0 {
                last = (stage, progress);
                let _ = emitter.emit("download-progress", DownloadProgress { stage, progress });
            }
        })
    })
    .await;
    state.downloading.store(false, Ordering::SeqCst);
    let d = result?;
    let episode = Episode {
        id: format!("dl|yt:{}", d.id),
        show_id: "downloads".into(),
        show_title: d.uploader.unwrap_or_else(|| "YouTube".into()),
        kind: ShowKind::Download,
        title: d.title,
        url: d.filepath.to_string_lossy().into_owned(),
        artwork: d.thumbnail.unwrap_or_default(),
        duration_secs: d.duration,
        published: None,
        position_secs: 0.0,
        done: false,
    };
    state.change_library(|lib| lib.add_download(episode.clone()));
    if target == DownloadTarget::Podcast {
        return Ok(episode);
    }
    file_download(&state, &episode.id, target)?;
    Ok(episode)
}

/// Where a YouTube download goes: the downloads list (speech, with resume),
/// the music shelf, or the books.
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum DownloadTarget {
    Podcast,
    Music,
    Book,
}

/// "Song [dQw4w9WgXcQ]" → "Song": yt-dlp puts the video id in the file name.
fn without_video_id(stem: &str) -> &str {
    match stem.rsplit_once(" [") {
        Some((name, rest))
            if rest.len() == 12
                && rest.ends_with(']')
                && rest[..11]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && !name.trim().is_empty() =>
        {
            name
        }
        _ => stem,
    }
}

/// `dir/name.ext`, or `dir/name 2.ext` and so on when it is taken.
fn free_path(dir: &std::path::Path, name: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{name}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{name} {n}.{ext}"));
        n += 1;
    }
    path
}

/// Takes a download off the downloads list and files it as music (the file
/// moves to the Tapedeck folder) or as a book (a local book of that file).
fn file_download(state: &AppState, id: &str, target: DownloadTarget) -> Result<(), String> {
    let Some(ep) = state
        .library
        .lock()
        .unwrap()
        .downloads()
        .into_iter()
        .find(|d| d.id == id)
    else {
        return Err("Нет такой загрузки".into());
    };
    let path = PathBuf::from(&ep.url);
    match target {
        DownloadTarget::Podcast => return Ok(()),
        DownloadTarget::Music => {
            move_clean(&path, &state.music_home()).map_err(|e| e.to_string())?;
            state.music_dirty.store(true, Ordering::SeqCst);
        }
        DownloadTarget::Book => {
            let path = move_clean(&path, &state.books_dir()).map_err(|e| e.to_string())?;
            let mut show = local::book_show(&path).map_err(|e| e.to_string())?;
            show.title = ep.title.clone();
            show.author = ep.show_title.clone();
            show.artwork = ep.artwork.clone();
            state.change_library(|lib| {
                if !lib.shows.iter().any(|s| s.id == show.id) {
                    lib.shows.push(show.clone());
                }
            });
            state.episodes.lock().unwrap().remove(&show.id);
        }
    }
    let playing = state.player.state().episode.is_some_and(|e| e.id == ep.id);
    if playing {
        state.player.stop();
    }
    state.change_library(|lib| lib.remove_download(&ep.id));
    Ok(())
}

/// Moves a file into `dir` under its name without the video id; returns the new path.
fn move_clean(path: &std::path::Path, dir: &std::path::Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "track".into());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "m4a".into());
    let to = free_path(dir, without_video_id(&stem), &ext);
    std::fs::rename(path, &to).map_err(|e| anyhow::anyhow!("Не удалось перенести файл: {e}"))?;
    Ok(to)
}

/// Files an earlier download as music or as a book.
#[tauri::command]
fn move_download(
    id: String,
    target: DownloadTarget,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<Episode>, String> {
    file_download(&state, &id, target)?;
    Ok(state.library.lock().unwrap().downloads())
}

/// Forgets a download and deletes its file.
#[tauri::command]
fn delete_download(id: String, state: tauri::State<'_, AppState>) -> Vec<Episode> {
    let removed = state.change_library(|lib| lib.remove_download(&id));
    if let Some(ep) = removed {
        let playing = state.player.state().episode.is_some_and(|e| e.id == ep.id);
        if playing {
            state.player.stop();
        }
        if let Err(e) = std::fs::remove_file(&ep.url) {
            log::warn!("delete {}: {e}", ep.url);
        }
    }
    state.library.lock().unwrap().downloads()
}

#[tauri::command]
fn reveal_downloads(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let dir = state.download_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::process::Command::new("/usr/bin/open")
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Downloads the official yt-dlp build into the app's folder; progress goes
/// out as `download-progress` with the `install` stage.
#[tauri::command]
async fn ytdlp_install(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    if state.downloading.swap(true, Ordering::SeqCst) {
        return Err("Уже идёт загрузка".into());
    }
    let bin_dir = state.bin_dir.clone();
    let emitter = app.clone();
    let result = blocking(move || {
        let mut last = -1.0f32;
        youtube::install(&bin_dir, |progress| {
            if progress - last >= 0.01 || progress >= 1.0 {
                last = progress;
                let _ = emitter.emit(
                    "download-progress",
                    DownloadProgress {
                        stage: youtube::Stage::Install,
                        progress,
                    },
                );
            }
        })?;
        youtube::Tools::find(&bin_dir)
            .version()
            .ok_or_else(|| anyhow::anyhow!("yt-dlp скачан, но не запускается"))
    })
    .await;
    state.downloading.store(false, Ordering::SeqCst);
    result
}

/// Updates the app's own yt-dlp; returns the version after it.
#[tauri::command]
async fn ytdlp_update(app: AppHandle, state: tauri::State<'_, AppState>) -> Result<String, String> {
    if state.downloading.swap(true, Ordering::SeqCst) {
        return Err("Уже идёт загрузка".into());
    }
    let bin_dir = state.bin_dir.clone();
    let result = blocking(move || {
        let mut last = -1.0f32;
        youtube::update(&bin_dir, &youtube::Tools::find(&bin_dir), |progress| {
            if progress - last >= 0.01 || progress >= 1.0 {
                last = progress;
                let _ = app.emit(
                    "download-progress",
                    DownloadProgress {
                        stage: youtube::Stage::Install,
                        progress,
                    },
                );
            }
        })
    })
    .await;
    state.downloading.store(false, Ordering::SeqCst);
    result
}

/// The version of the yt-dlp in use (starts the program, so it is async).
#[tauri::command]
async fn ytdlp_version(state: tauri::State<'_, AppState>) -> Result<YtdlpVersion, String> {
    let bin_dir = state.bin_dir.clone();
    let cached = state.release_cache(update::YTDLP_REPO);
    let (version, latest) = blocking(move || {
        let version = youtube::Tools::find(&bin_dir).version();
        // No network or GitHub's limit: just no update button.
        let latest = cached.or_else(|| update::latest(update::YTDLP_REPO).ok());
        Ok((version, latest))
    })
    .await?;
    if let Some(r) = &latest {
        state.remember_release(update::YTDLP_REPO, r.clone());
    }
    let latest = latest.map(|r| r.version);
    let newer = matches!((&version, &latest), (Some(v), Some(l)) if update::is_newer(l, v));
    Ok(YtdlpVersion {
        version,
        latest,
        newer,
    })
}

#[derive(Serialize)]
struct YtdlpVersion {
    version: Option<String>,
    latest: Option<String>,
    /// A newer release exists: only then the settings show "Update".
    newer: bool,
}

#[derive(Serialize)]
struct UpdateInfo {
    current: &'static str,
    latest: Option<update::Release>,
    newer: bool,
    /// The release has a checked archive and the app runs from a bundle.
    can_install: bool,
}

/// Asks GitHub for the newest Tapedeck release (cached for a few hours).
#[tauri::command]
async fn check_update(
    force: bool,
    state: tauri::State<'_, AppState>,
) -> Result<UpdateInfo, String> {
    let cached = (!force)
        .then(|| state.release_cache(update::APP_REPO))
        .flatten();
    let latest = match cached {
        Some(r) => r,
        None => {
            let r = blocking(|| update::latest(update::APP_REPO)).await?;
            state.remember_release(update::APP_REPO, r.clone());
            r
        }
    };
    let current = env!("CARGO_PKG_VERSION");
    let newer = update::is_newer(&latest.version, current);
    let can_install = newer
        && latest.zip_url.is_some()
        && latest.zip_sha256.is_some()
        && update::current_bundle().is_some();
    Ok(UpdateInfo {
        current,
        latest: Some(latest),
        newer,
        can_install,
    })
}

/// Notes of one version, for "what's new" after an update.
#[tauri::command]
async fn release_notes(version: String) -> Result<update::Release, String> {
    blocking(move || update::by_tag(update::APP_REPO, &format!("v{version}"))).await
}

/// Downloads and installs the newest release, then restarts into it.
/// Progress goes out as `update-progress` (0..1).
#[tauri::command]
async fn install_update(app: AppHandle, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let release = match state.release_cache(update::APP_REPO) {
        Some(r) => r,
        None => blocking(|| update::latest(update::APP_REPO)).await?,
    };
    if !update::is_newer(&release.version, env!("CARGO_PKG_VERSION")) {
        return Err("Уже последняя версия".into());
    }
    let target = update::current_bundle()
        .ok_or("Обновление работает только в собранном приложении (Tapedeck.app)")?;
    if state.updating.swap(true, Ordering::SeqCst) {
        return Err("Обновление уже идёт".into());
    }
    let work = std::env::temp_dir().join("tapedeck-update");
    let emitter = app.clone();
    let result = blocking({
        let target = target.clone();
        move || {
            let mut last = -1.0f32;
            update::install(&release, &target, &work, |p| {
                if p - last >= 0.01 || p >= 1.0 {
                    last = p;
                    let _ = emitter.emit("update-progress", p);
                }
            })
        }
    })
    .await;
    state.updating.store(false, Ordering::SeqCst);
    result?;
    // `app.exit` runs RunEvent::Exit, which saves the episode spot and the window.
    update::relaunch(&target).map_err(|e| e.to_string())?;
    app.exit(0);
    Ok(())
}

/// Adds a station by its stream address (a playlist is followed once).
#[tauri::command]
async fn add_custom_station(
    name: String,
    url: String,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<Station>, String> {
    let probe = blocking(move || radio::probe_stream(&url)).await?;
    let name = name.trim();
    let name = if name.is_empty() {
        probe.url.clone()
    } else {
        name.chars().take(120).collect()
    };
    let station = Station {
        id: format!("{}{}", radio::CUSTOM_PREFIX, local::short_hash(&probe.url)),
        name,
        url: probe.url,
        codec: probe.codec,
        bitrate: probe.bitrate,
        favicon: String::new(),
        country: String::new(),
        tags: String::new(),
    };
    Ok(state
        .change_settings(
            |s| match s.custom_stations.iter_mut().find(|c| c.id == station.id) {
                Some(old) => old.name = station.name.clone(),
                None => s.custom_stations.push(station.clone()),
            },
        )
        .custom_stations)
}

#[tauri::command]
fn remove_custom_station(id: String, state: tauri::State<'_, AppState>) -> Vec<Station> {
    state
        .change_settings(|s| {
            s.custom_stations.retain(|c| c.id != id);
            s.favorites.retain(|c| c.id != id);
        })
        .custom_stations
}

/// Puts the settings back to defaults (favorites, own stations and music
/// folders stay) and applies them at once. The UI reloads afterwards.
#[tauri::command]
fn reset_settings(app: AppHandle, state: tauri::State<'_, AppState>) -> Settings {
    let fresh = state.change_settings(|s| *s = s.reset());
    state.player.set_volume(fresh.volume);
    state.player.eq().set(fresh.eq.clone());
    for sound in ambient::SOUNDS {
        let level = fresh.ambient_levels.get(sound.id).copied().unwrap_or(0.0);
        state.player.ambient().set_level(sound.id, level);
    }
    state
        .timers
        .lock()
        .unwrap()
        .pomodoro
        .set_config(fresh.pomodoro);
    state.apply_playback_prefs(&fresh.prefs);
    state.music_dirty.store(true, Ordering::SeqCst);
    focus_changed(&app, &state);
    fresh
}

/// Opens a web page in the default browser (the About links).
#[tauri::command]
fn open_link(url: String) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Только https-ссылки".into());
    }
    std::process::Command::new("/usr/bin/open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    skip_choices: [u32; 5],
    speed_choices: [f32; 8],
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        skip_choices: store::SKIP_CHOICES,
        speed_choices: store::SPEED_CHOICES,
    }
}

#[tauri::command]
fn set_prefs(prefs: Prefs, app: AppHandle, state: tauri::State<'_, AppState>) -> Prefs {
    let prefs = prefs.sanitized();
    let old_lofi = state.prefs().my_lofi_dir;
    state.change_settings(|s| s.prefs = prefs.clone());
    state.apply_playback_prefs(&prefs);
    if prefs.my_lofi_dir != old_lofi {
        state.music_dirty.store(true, Ordering::SeqCst);
    }
    // The song in the menu bar may have been switched on or off.
    update_tray(&app);
    prefs
}

// ---- YouTube account ----

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

#[tauri::command]
fn yt_browsers() -> Vec<browsers::BrowserChoice> {
    browsers::available(&home_dir(), std::path::Path::new("/Applications"))
}

/// One page of a YouTube list: the cached one at once (`fresh` says whether to
/// ask again), or with `refresh` a new one.
#[tauri::command]
async fn yt_collection(
    source: ytlist::Source,
    page: u32,
    refresh: bool,
    state: tauri::State<'_, AppState>,
) -> Result<ytcache::Listed, String> {
    let mut listed = read_yt_list(&state, source, page, refresh).await?;
    listed.items = annotate_items(&state, listed.items);
    Ok(listed)
}

async fn read_yt_list(
    state: &AppState,
    source: ytlist::Source,
    page: u32,
    refresh: bool,
) -> Result<ytcache::Listed, String> {
    let lists = state.yt_lists.clone();
    let bin_dir = state.bin_dir.clone();
    let cookies = state.yt_cookies();
    blocking(move || {
        lists.read(&source, page, refresh, unix_now(), || {
            ytlist::list(
                &youtube::Tools::find(&bin_dir),
                cookies.as_deref(),
                &source,
                page,
            )
        })
    })
    .await
}

/// Resolves videos the user is likely to play next (the top of a list, the row
/// under the pointer), so a click starts at once.
#[tauri::command]
fn yt_prefetch(ids: Vec<String>) {
    let ids: Vec<String> = ids
        .into_iter()
        .filter(|id| youtube::is_video_id(id))
        .take(6)
        .collect();
    youtube::Resolver::global().prefetch(&ids);
}

/// Saved spots and "played" marks on the videos of a list.
fn annotate_items(state: &AppState, mut items: Vec<ytlist::Item>) -> Vec<ytlist::Item> {
    let lib = state.library.lock().unwrap();
    for item in &mut items {
        if let ytlist::Item::Video { episode, .. } = item {
            lib.annotate(std::slice::from_mut(episode));
        }
    }
    items
}

#[derive(Serialize)]
struct YtAccount {
    /// The browser's name, or None when no cookies are used.
    browser: Option<String>,
    signed_in: bool,
    message: Option<String>,
    /// False: known from an earlier run, worth checking with `refresh`.
    fresh: bool,
}

/// Whether the chosen browser's cookies open the Liked list. That list is kept,
/// so the check also loads it, and a known account is answered at once.
#[tauri::command]
async fn yt_account(refresh: bool, state: tauri::State<'_, AppState>) -> Result<YtAccount, String> {
    let Some(cookies) = state.yt_cookies() else {
        return Ok(YtAccount {
            browser: None,
            signed_in: false,
            message: None,
            fresh: true,
        });
    };
    let result = read_yt_list(&state, ytlist::Source::Liked, 0, refresh).await;
    // Signing out empties the cache; without a network the account is still there.
    let signed_in = result.is_ok() || state.yt_lists.has(&ytlist::Source::Liked);
    Ok(YtAccount {
        browser: Some(browsers::label_of(
            &cookies,
            &home_dir(),
            std::path::Path::new("/Applications"),
        )),
        signed_in,
        fresh: result.as_ref().map_or(true, |l| l.fresh),
        // "Not signed in" is what the UI says anyway; only other errors are shown.
        message: result
            .err()
            .filter(|m| !signed_in && m != ytlist::NOT_SIGNED_IN),
    })
}

/// Older versions installed the single-file yt-dlp, which unpacks itself for
/// about 7.5 s on every call: the fast build replaces it in the background.
fn spawn_ytdlp_upgrade(app: AppHandle) -> std::io::Result<()> {
    if !youtube::Tools::find(&app.state::<AppState>().bin_dir).slow {
        return Ok(());
    }
    std::thread::Builder::new()
        .name("ytdlp-upgrade".into())
        .spawn(move || {
            let state = app.state::<AppState>();
            if state.downloading.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Err(e) = youtube::install(&state.bin_dir, |_| {}) {
                // The old copy still works; the next start tries again.
                log::warn!("yt-dlp upgrade: {e}");
            }
            state.downloading.store(false, Ordering::SeqCst);
        })
        .map(|_| ())
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

/// Index of the item `delta` steps from `id` in the queue; past either end it
/// wraps around with `wrap`, otherwise there is none.
fn neighbour(queue: &[Episode], id: &str, delta: i64, wrap: bool) -> Option<usize> {
    let n = queue.len() as i64;
    let i = queue.iter().position(|e| e.id == id)? as i64 + delta;
    if wrap {
        Some(i.rem_euclid(n) as usize)
    } else {
        (0..n).contains(&i).then_some(i as usize)
    }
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

fn on_media_event(app: &AppHandle, event: media::Event) {
    use media::Event;
    use souvlaki::SeekDirection;
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let active = state.player.state().is_active();
    let skip = |dir: SeekDirection, secs: Option<f64>| {
        let p = state.prefs();
        let secs = match dir {
            SeekDirection::Forward => secs.unwrap_or(f64::from(p.skip_forward_secs)),
            SeekDirection::Backward => -secs.unwrap_or(f64::from(p.skip_back_secs)),
        };
        state.player.skip(secs);
    };
    match event {
        Event::Toggle => toggle_playback(app),
        Event::Play if !active => toggle_playback(app),
        Event::Pause | Event::Stop if active => state.player.stop(),
        Event::Next => state.step(1),
        Event::Previous => state.step(-1),
        Event::Seek(dir) => skip(dir, None),
        Event::SeekBy(dir, by) => skip(dir, Some(by.as_secs_f64())),
        Event::SetPosition(p) => state.player.seek(p.0.as_secs_f64()),
        _ => {}
    }
}

fn update_tray(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        let show_track = state.prefs().tray_track;
        tray::update(app, &state.player.state(), &state.focus_state(), show_track);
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

/// Rescans the music folders now and then (and at once when asked), and tells
/// the UI when tracks came or went.
fn spawn_music_watcher(app: AppHandle) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("music".into())
        .spawn(move || {
            let mut last = Instant::now() - MUSIC_RESCAN;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let state = app.state::<AppState>();
                let asked = state.music_dirty.swap(false, Ordering::SeqCst);
                if !asked && last.elapsed() < MUSIC_RESCAN {
                    continue;
                }
                last = Instant::now();
                // Not `||`: both must run every time.
                let books = state.sync_books();
                let music = state.rescan_music();
                if books || music {
                    let _ = app.emit("music-changed", ());
                }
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
                let state = app.state::<AppState>();
                state.track_progress();
                let (snap, sleep_over) = state.tick();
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

/// GitHub allows 60 unauthenticated requests an hour; a few hours is plenty fresh.
const RELEASE_CACHE: Duration = Duration::from_secs(6 * 3600);

/// The folders inside the Tapedeck folder.
const MUSIC_FOLDER: &str = "Music";
const PODCASTS_FOLDER: &str = "Podcasts";
const BOOKS_FOLDER: &str = "Books";
/// Where 1.1 betas put downloads; moved into `Podcasts` once.
const OLD_DOWNLOADS_FOLDER: &str = "YouTube";

/// `~/Music/Tapedeck`: own music, and the downloads in a folder inside.
fn default_tapedeck_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Music/Tapedeck")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let store = Store::new(&data_dir);
            // The app's own yt-dlp lives here.
            let bin_dir = data_dir.join("bin");
            let loaded = store.load();
            let library = store.load_library();
            let music = store.load_music();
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

            let media_app = app.handle().clone();
            app.manage(Media::new(move |event| on_media_event(&media_app, event)));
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
                library: Mutex::new(library),
                episodes: Mutex::new(HashMap::new()),
                queue: Mutex::new(Vec::new()),
                station_list: Mutex::new(Vec::new()),
                saved: Mutex::new(SavedSpot::default()),
                downloading: AtomicBool::new(false),
                updating: AtomicBool::new(false),
                releases: Mutex::new(HashMap::new()),
                bin_dir,
                music: Mutex::new(music),
                music_dirty: AtomicBool::new(false),
                sleep_chapter: AtomicBool::new(false),
                yt_lists: Arc::new(ytcache::ListCache::load(&data_dir)),
            });
            youtube::Resolver::global().remember_in(data_dir.join("yt-links.json"), unix_now());
            let state = app.state::<AppState>();
            state.apply_gains();
            state.apply_playback_prefs(&state.prefs());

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
            state.migrate_folders();
            spawn_music_watcher(app.handle().clone())?;
            spawn_spectrum(app.handle().clone(), analyzer)?;
            spawn_ytdlp_upgrade(app.handle().clone())?;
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
            yt_browsers,
            yt_collection,
            yt_prefetch,
            play_youtube,
            yt_account,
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
            step,
            set_station_list,
            seek,
            podcast_search,
            book_search,
            show_episodes,
            library,
            toggle_subscribe,
            play_episode,
            mark_played,
            download_status,
            yt_download,
            delete_download,
            reveal_downloads,
            open_link,
            app_info,
            set_prefs,
            set_sleep_chapter,
            set_speed,
            play_at,
            music_library,
            rescan_music,
            add_music_folder,
            remove_music_folder,
            open_my_lofi,
            ytdlp_install,
            ytdlp_update,
            ytdlp_version,
            check_update,
            move_download,
            release_notes,
            install_update,
            add_custom_station,
            remove_custom_station,
            reset_settings,
            reveal_file,
            play_music,
            add_local_book,
            import_opml,
            export_opml,
            add_bookmark,
            remove_bookmark,
            bookmarks,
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
                    state.save_spot_now();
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
            sleep_chapter: false,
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
    fn video_id_is_taken_off_file_names() {
        assert_eq!(without_video_id("Song [dQw4w9WgXcQ]"), "Song");
        assert_eq!(without_video_id("A - B [x_y-z123456]"), "A - B");
        assert_eq!(without_video_id("Live [2024]"), "Live [2024]");
        assert_eq!(without_video_id(" [dQw4w9WgXcQ]"), " [dQw4w9WgXcQ]");
        assert_eq!(without_video_id("plain"), "plain");
        let dir = std::env::temp_dir().join(format!("tapedeck-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir, "Song", "m4a"), dir.join("Song.m4a"));
        std::fs::write(dir.join("Song.m4a"), b"x").unwrap();
        assert_eq!(free_path(&dir, "Song", "m4a"), dir.join("Song 2.m4a"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_steps_wrap_only_when_asked() {
        let ep = |id: &str| Episode {
            id: id.into(),
            show_id: "music".into(),
            show_title: String::new(),
            kind: ShowKind::Music,
            title: id.into(),
            url: String::new(),
            artwork: String::new(),
            duration_secs: None,
            published: None,
            position_secs: 0.0,
            done: false,
        };
        let q = vec![ep("a"), ep("b"), ep("c")];
        assert_eq!(neighbour(&q, "a", 1, false), Some(1));
        assert_eq!(neighbour(&q, "c", 1, false), None);
        assert_eq!(neighbour(&q, "c", 1, true), Some(0));
        assert_eq!(neighbour(&q, "a", -1, true), Some(2));
        assert_eq!(neighbour(&q, "a", -1, false), None);
        assert_eq!(neighbour(&q, "zzz", 1, true), None);
        assert_eq!(neighbour(&[], "a", 1, true), None);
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

//! Audio from YouTube for listening later.
//!
//! yt-dlp fetches the AAC audio track YouTube already has (format 140, about
//! 128 kbps): no video and no re-encoding, so it is quick. The app keeps its
//! own copy of yt-dlp (the official standalone build, checked against the
//! release's SHA-256 list), so nothing has to be installed;
//! a yt-dlp already on the Mac is used when there is no own copy.
//!
//! "Compact" re-encodes the track inside the app to mono Ogg Vorbis (pure-Rust
//! encoder, no ffmpeg), about a third of the size and plenty for speech.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// Homebrew and pip put tools here; apps started from Finder don't see the shell PATH.
/// yt-dlp also looks for a JavaScript runtime (deno) on the PATH it gets.
const EXTRA_DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];
const AUDIO_FORMAT: &str = "140/bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]";
const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// The unpackaged macOS build (a folder with Python inside), universal binary.
/// The single-file `yt-dlp_macos` unpacks itself on every start (about 7.5 s
/// per call); this one starts in about 0.2 s after its first run.
const ASSET: &str = "yt-dlp_macos.zip";
const OWN_DIR: &str = "yt-dlp_macos";
const OWN_BIN: &str = "yt-dlp_macos";
/// The single-file copy older versions installed; still used until replaced.
const OLD_NAME: &str = "yt-dlp";
/// Vorbis quality for compact files: about 45–55 kbps for mono speech.
const COMPACT_QUALITY: f32 = 0.0;

#[derive(Serialize, Clone, Debug)]
pub struct Tools {
    pub ytdlp: Option<PathBuf>,
    /// The app's own copy (it can update itself), not one installed by the user.
    pub own: bool,
    /// Only the old single-file own copy exists: slow to start, worth reinstalling.
    pub slow: bool,
}

impl Tools {
    /// The own fast copy in `bin_dir` first, then the old own one, else one on the Mac.
    pub fn find(bin_dir: &Path) -> Self {
        let fast = bin_dir.join(OWN_DIR).join(OWN_BIN);
        if fast.is_file() {
            return Self {
                ytdlp: Some(fast),
                own: true,
                slow: false,
            };
        }
        let old = bin_dir.join(OLD_NAME);
        if old.is_file() {
            return Self {
                ytdlp: Some(old),
                own: true,
                slow: true,
            };
        }
        Self {
            ytdlp: find_tool("yt-dlp"),
            own: false,
            slow: false,
        }
    }

    /// A yt-dlp command with the search PATH (for deno) and no stdin.
    pub fn command(&self) -> anyhow::Result<Command> {
        let path = self.ytdlp.as_ref().ok_or_else(|| {
            anyhow::anyhow!("yt-dlp не установлен: нажми «Установить» в настройках")
        })?;
        let mut cmd = Command::new(path);
        cmd.env("PATH", search_path()).stdin(Stdio::null());
        Ok(cmd)
    }

    /// `yt-dlp --version`, e.g. "2026.12.06".
    pub fn version(&self) -> Option<String> {
        let out = Command::new(self.ytdlp.as_ref()?)
            .arg("--version")
            .env("PATH", search_path())
            .stdin(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(EXTRA_DIRS.iter().map(PathBuf::from));
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(Path::new(&home).join(".local/bin"));
        dirs.push(Path::new(&home).join(".deno/bin"));
    }
    dirs
}

fn search_path() -> std::ffi::OsString {
    std::env::join_paths(search_dirs()).unwrap_or_default()
}

fn find_tool(name: &str) -> Option<PathBuf> {
    search_dirs()
        .into_iter()
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// The hash of `asset` in a release's SHA2-256SUMS file.
fn checksum_for(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn sha256_of(path: &Path) -> anyhow::Result<String> {
    // shasum ships with macOS; no hashing crate needed for one check.
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()?;
    anyhow::ensure!(out.status.success(), "shasum не сработал");
    Ok(String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase())
}

/// Downloads the official unpackaged yt-dlp build into `bin_dir/yt-dlp_macos/`,
/// checks the zip's SHA-256 against the release's list, unpacks it, starts it
/// once, and removes the old single-file copy. Reports progress 0..1.
pub fn install(bin_dir: &Path, mut on_progress: impl FnMut(f32)) -> anyhow::Result<PathBuf> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(crate::radio::USER_AGENT)
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        // The zip is about 55 MB: allow a slow line.
        .timeout_recv_body(Some(std::time::Duration::from_secs(900)))
        .build()
        .into();
    let sums = agent
        .get(format!("{RELEASE}/SHA2-256SUMS"))
        .call()?
        .into_body()
        .read_to_string()?;
    let expected = checksum_for(&sums, ASSET)
        .ok_or_else(|| anyhow::anyhow!("В выпуске yt-dlp нет {ASSET}"))?;

    std::fs::create_dir_all(bin_dir)?;
    let zip = bin_dir.join(format!("{ASSET}.part"));
    let resp = agent.get(format!("{RELEASE}/{ASSET}")).call()?;
    let total: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let mut body = resp.into_body().into_reader();
    let mut file = std::fs::File::create(&zip)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0u64;
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        got += n as u64;
        if let Some(t) = total.filter(|t| *t > 0) {
            // The last 5% is unpacking and the first start.
            on_progress((got as f32 / t as f32).min(1.0) * 0.95);
        }
    }
    file.flush()?;
    drop(file);

    let actual = sha256_of(&zip)?;
    if actual != expected {
        let _ = std::fs::remove_file(&zip);
        anyhow::bail!("Контрольная сумма yt-dlp не совпала, файл удалён");
    }
    let fresh = bin_dir.join(format!("{OWN_DIR}.new"));
    let _ = std::fs::remove_dir_all(&fresh);
    let unpacked = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&zip)
        .arg(&fresh)
        .status()?;
    let _ = std::fs::remove_file(&zip);
    if !unpacked.success() {
        let _ = std::fs::remove_dir_all(&fresh);
        anyhow::bail!("Не удалось распаковать yt-dlp");
    }
    // The zip holds `yt-dlp_macos` and `_internal/` at its top.
    let bin = fresh.join(OWN_BIN);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    }
    // The first start of a new build is slow (macOS checks every library once):
    // pay it now, not on the first click.
    let first = Command::new(&bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()?;
    if !first.status.success() {
        let _ = std::fs::remove_dir_all(&fresh);
        anyhow::bail!("Новый yt-dlp не запускается");
    }
    let target = bin_dir.join(OWN_DIR);
    // The old copy goes only when the new one is in place.
    let aside = bin_dir.join(format!("{OWN_DIR}.old"));
    let _ = std::fs::remove_dir_all(&aside);
    let had_old = std::fs::rename(&target, &aside).is_ok();
    if let Err(e) = std::fs::rename(&fresh, &target) {
        if had_old {
            let _ = std::fs::rename(&aside, &target);
        }
        return Err(e.into());
    }
    let _ = std::fs::remove_dir_all(&aside);
    let _ = std::fs::remove_file(bin_dir.join(OLD_NAME));
    on_progress(1.0);
    Ok(target.join(OWN_BIN))
}

/// Updates the app's own copy. The unpackaged build cannot update itself
/// ("Auto-update is not supported for unpackaged executables"), so the latest
/// release is installed again; this also replaces the old single-file copy.
/// Returns the version after the update.
pub fn update(
    bin_dir: &Path,
    tools: &Tools,
    on_progress: impl FnMut(f32),
) -> anyhow::Result<String> {
    anyhow::ensure!(
        tools.own,
        "Это yt-dlp, установленный не приложением: обнови его сам"
    );
    install(bin_dir, on_progress)?;
    Tools::find(bin_dir)
        .version()
        .ok_or_else(|| anyhow::anyhow!("yt-dlp не запускается после обновления"))
}

type Fetch = Box<dyn Fn(&str) -> anyhow::Result<Fetched> + Send + Sync>;

/// Addresses are fetched again this long before they expire.
const EXPIRY_MARGIN_SECS: u64 = 300;
/// For an address without `expire=` (YouTube always sends one so far).
const DEFAULT_LIFETIME_SECS: u64 = 3600;
/// Never wait longer than this for an address to become usable.
const MAX_READY_WAIT_SECS: f64 = 15.0;
/// Addresses were seen working 1.6–2.8 s before their `available_at`, so
/// asking starts this long before it.
const EARLY_SECS: f64 = 3.5;
const PROBE_EVERY: Duration = Duration::from_millis(400);
/// Videos resolved ahead at the same time, and waiting for that.
const PREFETCH_WORKERS: usize = 2;
const PREFETCH_WAITING: usize = 8;
/// Addresses kept on disk at most.
const KEEP_LINKS: usize = 300;

/// Where yt-dlp is and whose cookies it reads; set at start and on settings changes.
static CONFIG: Mutex<Option<(PathBuf, Option<String>)>> = Mutex::new(None);
static RESOLVER: std::sync::OnceLock<Resolver> = std::sync::OnceLock::new();

/// What yt-dlp said about a video's audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub url: String,
    /// YouTube answers 403 for a fresh address until about this unix time (a
    /// few seconds after it was issued).
    pub ready_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub url: String,
    /// Unix time from which the address surely works (0 when there is no wait).
    pub ready_at: u64,
}

#[derive(Serialize, Deserialize, Clone)]
struct Cached {
    url: String,
    ready_at: u64,
    expires: u64,
}

fn unix_now() -> u64 {
    unix_now_f64() as u64
}

fn unix_now_f64() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[derive(Default)]
struct Addresses {
    known: HashMap<String, Cached>,
    /// Being fetched right now: others wait instead of starting yt-dlp again.
    fetching: HashSet<String>,
    /// To resolve ahead, the most wanted first.
    waiting: VecDeque<String>,
    workers: usize,
    /// Videos somebody waits to hear: resolving ahead makes way for them.
    urgent: usize,
    /// Where the addresses survive a restart.
    file: Option<PathBuf>,
}

impl Addresses {
    fn save(&self, now: u64) {
        let Some(path) = &self.file else { return };
        let mut links: Vec<(&String, &Cached)> =
            self.known.iter().filter(|(_, c)| c.expires > now).collect();
        links.sort_by_key(|(_, c)| std::cmp::Reverse(c.expires));
        links.truncate(KEEP_LINKS);
        let links: HashMap<_, _> = links.into_iter().collect();
        if let Err(e) = crate::store::save_json(path, &links, false) {
            log::warn!("save YouTube addresses: {e}");
        }
    }
}

/// Audio addresses of videos, cached until shortly before they expire
/// (googlevideo links stop working after about 6 hours).
pub struct Resolver {
    fetch: Fetch,
    state: Mutex<Addresses>,
    fetched: Condvar,
}

impl Resolver {
    pub fn with_fetch(fetch: Fetch) -> Self {
        Self {
            fetch,
            state: Mutex::new(Addresses::default()),
            fetched: Condvar::new(),
        }
    }

    /// The app-wide resolver, running yt-dlp as `configure` said.
    pub fn global() -> &'static Resolver {
        RESOLVER.get_or_init(|| Resolver::with_fetch(Box::new(fetch_audio_url)))
    }

    pub fn configure(bin_dir: PathBuf, cookies: Option<String>) {
        let old = CONFIG.lock().unwrap().replace((bin_dir, cookies.clone()));
        if old.is_some_and(|(_, c)| c != cookies) {
            // Another account: what the old one could open is not its business.
            let mut state = Self::global().state.lock().unwrap();
            state.known.clear();
            state.save(unix_now());
        }
    }

    /// Takes the addresses of the last run from `path` and keeps them there: they
    /// work for about 6 hours, and a new one costs 6–8 s.
    pub fn remember_in(&self, path: PathBuf, now: u64) {
        let saved: HashMap<String, Cached> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut state = self.state.lock().unwrap();
        state
            .known
            .extend(saved.into_iter().filter(|(_, c)| c.expires > now));
        state.file = Some(path);
    }

    /// A usable address: resolves (or takes the cached one) and waits until
    /// YouTube accepts it. Blocks for seconds; call off the main thread.
    pub fn url(&self, video_id: &str) -> anyhow::Result<String> {
        self.state.lock().unwrap().urgent += 1;
        let r = self.url_at(video_id, unix_now());
        self.state.lock().unwrap().urgent -= 1;
        self.fetched.notify_all();
        let r = r?;
        if r.ready_at > 0 {
            wait_ready(r.ready_at, unix_now_f64, std::thread::sleep, || {
                probe(&r.url).is_ok()
            });
            if let Some(c) = self.state.lock().unwrap().known.get_mut(video_id)
                && c.url == r.url
            {
                c.ready_at = 0;
            }
        }
        Ok(r.url)
    }

    pub fn url_at(&self, video_id: &str, now: u64) -> anyhow::Result<Resolved> {
        {
            let mut state = self.state.lock().unwrap();
            loop {
                if let Some(c) = state.known.get(video_id)
                    && now + EXPIRY_MARGIN_SECS < c.expires
                {
                    return Ok(Resolved {
                        url: c.url.clone(),
                        ready_at: c.ready_at,
                    });
                }
                if !state.fetching.contains(video_id) {
                    break;
                }
                // If that one fails, this call tries itself.
                state = self.fetched.wait(state).unwrap();
            }
            state.fetching.insert(video_id.to_string());
        }
        // Not under the lock: yt-dlp takes seconds.
        let result = (self.fetch)(video_id);
        let mut state = self.state.lock().unwrap();
        state.fetching.remove(video_id);
        self.fetched.notify_all();
        let f = result?;
        let resolved = Resolved {
            url: f.url.clone(),
            ready_at: f.ready_at.unwrap_or(0),
        };
        state.known.insert(
            video_id.to_string(),
            Cached {
                expires: expires_at(&f.url).unwrap_or(now + DEFAULT_LIFETIME_SECS),
                ready_at: resolved.ready_at,
                url: f.url,
            },
        );
        state.save(now);
        Ok(resolved)
    }

    /// After a failed connection: the address may have been revoked early.
    pub fn forget(&self, video_id: &str) {
        let mut state = self.state.lock().unwrap();
        state.known.remove(video_id);
        state.save(unix_now());
    }

    /// After a break in playback: drops the address only if YouTube refuses it.
    /// A network hiccup keeps it, which saves the 6–8 s for a new one.
    pub fn forget_if_refused(&self, video_id: &str) {
        let known = self
            .state
            .lock()
            .unwrap()
            .known
            .get(video_id)
            .map(|c| c.url.clone());
        if let Some(url) = known
            && matches!(probe(&url), Err(ureq::Error::StatusCode(400..=499)))
        {
            self.forget(video_id);
        }
    }

    /// Puts videos in front of the waiting ones; true when a worker should start.
    fn enqueue(&self, video_ids: &[String], now: u64) -> bool {
        let mut state = self.state.lock().unwrap();
        for id in video_ids.iter().rev() {
            state.waiting.retain(|w| w != id);
            let known = state
                .known
                .get(id)
                .is_some_and(|c| now + EXPIRY_MARGIN_SECS < c.expires);
            if !known && !state.fetching.contains(id) {
                state.waiting.push_front(id.clone());
            }
        }
        // Rows passed over long ago are not worth it any more.
        state.waiting.truncate(PREFETCH_WAITING);
        let start = !state.waiting.is_empty() && state.workers < PREFETCH_WORKERS;
        if start {
            state.workers += 1;
        }
        start
    }

    fn next_waiting(&self) -> Option<String> {
        let mut state = self.state.lock().unwrap();
        while state.urgent > 0 {
            state = self.fetched.wait(state).unwrap();
        }
        let next = state.waiting.pop_front();
        if next.is_none() {
            state.workers -= 1;
        }
        next
    }

    /// Resolves videos in the background, the first one first, so that playing
    /// them starts at once (YouTube's wait passes meanwhile too).
    pub fn prefetch(&'static self, video_ids: &[String]) {
        for _ in 0..video_ids.len().min(PREFETCH_WORKERS) {
            if !self.enqueue(video_ids, unix_now()) {
                return;
            }
            let worker = std::thread::Builder::new()
                .name("yt-prefetch".into())
                .spawn(move || {
                    // A click asks for the next videos too: its own goes first.
                    std::thread::sleep(Duration::from_millis(50));
                    while let Some(id) = self.next_waiting() {
                        if let Err(e) = self.url_at(&id, unix_now()) {
                            log::warn!("prefetch {id}: {e}");
                        }
                    }
                });
            if worker.is_err() {
                self.state.lock().unwrap().workers -= 1;
            }
        }
    }
}

/// Returns once the address works: asks from a little before `ready_at`, and
/// stops asking a second after it (the player then reports what is wrong).
fn wait_ready(
    ready_at: u64,
    now: impl Fn() -> f64,
    sleep: impl Fn(Duration),
    works: impl Fn() -> bool,
) {
    let end = (ready_at as f64 + 1.0).min(now() + MAX_READY_WAIT_SECS);
    let early = end - 1.0 - EARLY_SECS - now();
    if early > 0.0 {
        sleep(Duration::from_secs_f64(early));
    }
    while now() < end && !works() {
        sleep(PROBE_EVERY);
    }
}

fn probe(url: &str) -> Result<(), ureq::Error> {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT
        .get_or_init(|| {
            ureq::Agent::config_builder()
                .user_agent(crate::radio::USER_AGENT)
                .timeout_global(Some(Duration::from_secs(3)))
                .build()
                .into()
        })
        .get(url)
        .header("Range", "bytes=0-1")
        .call()
        .map(drop)
}

/// A YouTube video id: 11 characters of the URL-safe base64 alphabet.
pub fn is_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// yt-dlp's two printed lines: the address and `available_at` ("NA" if none).
fn parse_fetched(stdout: &str) -> Option<Fetched> {
    let mut lines = stdout.lines().map(str::trim);
    let url = lines.find(|l| l.starts_with("https://"))?.to_string();
    let ready_at = lines.next().and_then(|l| l.parse().ok());
    Some(Fetched { url, ready_at })
}

fn fetch_audio_url(video_id: &str) -> anyhow::Result<Fetched> {
    let (bin_dir, cookies) = CONFIG
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| anyhow::anyhow!("yt-dlp ещё не настроен"))?;
    let mut cmd = Tools::find(&bin_dir).command()?;
    cmd.args([
        "--no-playlist",
        "--no-warnings",
        "--simulate",
        "-f",
        AUDIO_FORMAT,
    ])
    .args(["--print", "url", "--print", "available_at"]);
    if let Some(c) = cookies {
        cmd.arg("--cookies-from-browser").arg(c);
    }
    let out = cmd
        .arg("--")
        .arg(format!("https://www.youtube.com/watch?v={video_id}"))
        .output()?;
    match parse_fetched(&String::from_utf8_lossy(&out.stdout)) {
        Some(f) if out.status.success() => Ok(f),
        _ => anyhow::bail!(crate::ytlist::classify_error(&String::from_utf8_lossy(
            &out.stderr
        ))),
    }
}

/// The `expire=` unix time of a googlevideo address.
fn expires_at(url: &str) -> Option<u64> {
    let query = url.split_once('?')?.1;
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("expire="))
        .and_then(|v| v.parse().ok())
}

/// Only real YouTube addresses go to yt-dlp.
pub fn is_youtube_url(url: &str) -> bool {
    let Some(rest) = url.trim().strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    matches!(
        host,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be"
    )
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Download,
    Compress,
    /// Fetching the app's own yt-dlp.
    Install,
}

#[derive(Deserialize, Debug, PartialEq)]
pub struct Downloaded {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    pub filepath: PathBuf,
}

const PROGRESS_PREFIX: &str = "PROG ";
const RESULT_PREFIX: &str = "JSON ";

/// "PROG  42.5%" to 0.425.
fn parse_progress(line: &str) -> Option<f32> {
    let pct = line
        .strip_prefix(PROGRESS_PREFIX)?
        .trim()
        .trim_end_matches('%');
    pct.trim()
        .parse::<f32>()
        .ok()
        .map(|p| (p / 100.0).clamp(0.0, 1.0))
}

fn parse_result(line: &str) -> Option<Downloaded> {
    serde_json::from_str(line.strip_prefix(RESULT_PREFIX)?).ok()
}

/// Downloads the audio of one video into `dir`. Blocks; reports progress 0..1.
pub fn download(
    url: &str,
    dir: &Path,
    compact: bool,
    tools: &Tools,
    mut on_progress: impl FnMut(Stage, f32),
) -> anyhow::Result<Downloaded> {
    if !is_youtube_url(url) {
        anyhow::bail!("Это не ссылка на YouTube");
    }
    let ytdlp = tools
        .ytdlp
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("yt-dlp не установлен: нажми «Установить» в настройках"))?;
    std::fs::create_dir_all(dir)?;
    let template = dir.join("%(title).80B [%(id)s].%(ext)s");
    let mut child = Command::new(ytdlp)
        .args([
            "--no-playlist",
            "--newline",
            "--no-colors",
            // --print implies --quiet; --progress brings the progress lines back.
            "--progress",
            "-f",
            AUDIO_FORMAT,
        ])
        .args([
            "--progress-template",
            &format!("download:{PROGRESS_PREFIX}%(progress._percent_str)s"),
        ])
        .args([
            "--print",
            &format!(
                "after_move:{RESULT_PREFIX}%(.{{id,title,uploader,duration,thumbnail,filepath}})j"
            ),
        ])
        .arg("-o")
        .arg(&template)
        .arg("--")
        .arg(url.trim())
        .env("PATH", search_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut stderr = child.stderr.take().expect("piped stderr");
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let mut result = None;
    for line in BufReader::new(child.stdout.take().expect("piped stdout")).lines() {
        let line = line?;
        if let Some(p) = parse_progress(&line) {
            on_progress(Stage::Download, p);
        } else if let Some(r) = parse_result(&line) {
            result = Some(r);
        }
    }
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    let mut done = match (status.success(), result) {
        (true, Some(r)) => r,
        _ => {
            let reason = errors
                .lines()
                .rev()
                .find(|l| l.contains("ERROR"))
                .unwrap_or("yt-dlp завершился с ошибкой")
                .trim()
                .to_string();
            anyhow::bail!(reason);
        }
    };

    if compact {
        on_progress(Stage::Compress, 0.0);
        match compress(&done.filepath, done.duration, &mut on_progress) {
            Ok(path) => done.filepath = path,
            // The full-size file is still fine to keep.
            Err(e) => log::warn!("compress {}: {e}", done.filepath.display()),
        }
    }
    Ok(done)
}

/// Re-encodes to mono Ogg Vorbis next to the original, then removes the original.
pub fn compress(
    input: &Path,
    duration: Option<f64>,
    on_progress: &mut impl FnMut(Stage, f32),
) -> anyhow::Result<PathBuf> {
    use std::num::{NonZeroU8, NonZeroU32};
    use vorbis_enc::{BitrateManagementStrategy, EncoderBuilder};

    let file = std::fs::File::open(input)?;
    let len = file.metadata()?.len();
    let decoder = rodio::Decoder::builder()
        .with_data(BufReader::new(file))
        .with_byte_len(len)
        .with_hint("mp4")
        .build()
        .map_err(|e| anyhow::anyhow!("не удалось прочитать файл: {e}"))?;
    use rodio::Source;
    let channels = usize::from(decoder.channels().get());
    let rate = decoder.sample_rate().get();
    let total_frames = duration.map(|d| d * f64::from(rate)).filter(|t| *t > 0.0);

    let out = input.with_extension("part.ogg");
    let sink = std::io::BufWriter::new(std::fs::File::create(&out)?);
    let encode = || -> anyhow::Result<()> {
        let mut enc = EncoderBuilder::new(
            NonZeroU32::new(rate).ok_or_else(|| anyhow::anyhow!("частота 0"))?,
            NonZeroU8::new(1).expect("1"),
            sink,
        )
        .bitrate_management_strategy(BitrateManagementStrategy::QualityVbr {
            target_quality: COMPACT_QUALITY,
        })
        .build()?;
        const BLOCK: usize = 4096;
        let mut mono = Vec::with_capacity(BLOCK);
        let mut frame_sum = 0.0f32;
        let mut in_frame = 0;
        let mut frames: u64 = 0;
        for sample in decoder {
            frame_sum += sample;
            in_frame += 1;
            if in_frame < channels {
                continue;
            }
            mono.push(frame_sum / channels as f32);
            frame_sum = 0.0;
            in_frame = 0;
            if mono.len() == BLOCK {
                enc.encode_audio_block([&mono[..]])?;
                mono.clear();
                frames += BLOCK as u64;
                if let Some(t) = total_frames {
                    on_progress(Stage::Compress, (frames as f64 / t).min(1.0) as f32);
                }
            }
        }
        if !mono.is_empty() {
            enc.encode_audio_block([&mono[..]])?;
        }
        enc.finish()?.flush()?;
        Ok(())
    };
    if let Err(e) = encode() {
        let _ = std::fs::remove_file(&out);
        return Err(e);
    }
    let target = input.with_extension("ogg");
    std::fs::rename(&out, &target)?;
    if target != input {
        let _ = std::fs::remove_file(input);
    }
    on_progress(Stage::Compress, 1.0);
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_line_for_the_asset() {
        let h = "1f5896e8d8f6a29c97ce1b9831923284cbe852d086a52b9d7286065e5bbed619";
        let sums = format!(
            "{}  yt-dlp\n{h}  yt-dlp_macos\n{}  yt-dlp_macos.zip\n",
            "a".repeat(64),
            "b".repeat(64)
        );
        assert_eq!(checksum_for(&sums, "yt-dlp_macos").as_deref(), Some(h));
        assert_eq!(checksum_for(&sums, "yt-dlp_linux"), None);
        assert_eq!(checksum_for("zz  yt-dlp_macos", "yt-dlp_macos"), None);
    }

    #[test]
    fn expire_param_parsed() {
        let url = "https://rr7---sn.googlevideo.com/videoplayback?expire=1797863199&ei=x&itag=140";
        assert_eq!(expires_at(url), Some(1797863199));
        assert_eq!(expires_at("https://x/videoplayback?itag=140"), None);
        assert_eq!(expires_at("https://x/?expire=soon"), None);
    }

    fn counting_resolver(
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        fail: bool,
    ) -> Resolver {
        Resolver::with_fetch(Box::new(move |id: &str| {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            anyhow::ensure!(!fail, "boom");
            Ok(Fetched {
                url: format!("https://g/videoplayback?id={id}&n={n}&expire=10000"),
                ready_at: Some(1005),
            })
        }))
    }

    #[test]
    fn cached_url_reused_until_margin() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = counting_resolver(calls.clone(), false);
        let a = r.url_at("abc", 1000).unwrap();
        assert_eq!(r.url_at("abc", 9000).unwrap(), a);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Within 5 minutes of expiry: fetched again.
        let b = r.url_at("abc", 10000 - 299).unwrap();
        assert_ne!(a.url, b.url);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        // Another video has its own entry.
        r.url_at("xyz", 1000).unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[test]
    fn ready_time_kept_with_cached_url() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = counting_resolver(calls, false);
        assert_eq!(r.url_at("abc", 1000).unwrap().ready_at, 1005);
        // A cached address keeps its time: a prefetch a moment ago may not be usable yet.
        assert_eq!(r.url_at("abc", 1002).unwrap().ready_at, 1005);
    }

    #[test]
    fn a_click_during_a_prefetch_waits_for_it() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = calls.clone();
        let r = Resolver::with_fetch(Box::new(move |_: &str| {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            Ok(Fetched {
                url: "https://g/x?expire=10000".into(),
                ready_at: None,
            })
        }));
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| r.url_at("abc", 1000).unwrap());
            }
        });
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn addresses_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("tapedeck-links-{}", std::process::id()));
        let path = dir.join("yt-links.json");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = counting_resolver(calls.clone(), false);
        r.remember_in(path.clone(), 1000);
        let first = r.url_at("abc", 1000).unwrap();

        let r = counting_resolver(calls.clone(), false);
        r.remember_in(path.clone(), 2000);
        assert_eq!(r.url_at("abc", 2000).unwrap(), first);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Expired ones (at 10000) are not taken over.
        let r = counting_resolver(calls, false);
        r.remember_in(path, 10_001);
        assert!(r.state.lock().unwrap().known.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resolving_ahead_makes_way_for_a_click() {
        let order = std::sync::Arc::new(Mutex::new(Vec::new()));
        let log = order.clone();
        let r: &'static Resolver =
            Box::leak(Box::new(Resolver::with_fetch(Box::new(move |id: &str| {
                log.lock().unwrap().push(format!("{id} starts"));
                std::thread::sleep(Duration::from_millis(300));
                log.lock().unwrap().push(format!("{id} done"));
                Ok(Fetched {
                    url: "https://g/x".into(),
                    ready_at: None,
                })
            }))));
        r.prefetch(&["next".to_string()]);
        r.url("click").unwrap();
        r.url_at("next", unix_now()).unwrap();
        let order = order.lock().unwrap();
        assert_eq!(order[..2], ["click starts", "click done"]);
    }

    #[test]
    fn a_failed_fetch_lets_the_next_one_try() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = counting_resolver(calls.clone(), true);
        assert!(r.url_at("abc", 1000).is_err());
        assert!(r.url_at("abc", 1000).is_err());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn prefetch_takes_the_latest_wish_first_and_skips_known() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = counting_resolver(calls, false);
        let ids = |s: &str| s.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        r.url_at("k", 1000).unwrap();
        assert!(r.enqueue(&ids("abcghijm"), 1000));
        assert!(r.enqueue(&ids("kd"), 1000), "a second worker");
        assert!(!r.enqueue(&ids("bef"), 1000), "never a third");
        // The oldest wishes fall off after eight; "k" is known already.
        let got: Vec<String> = std::iter::from_fn(|| r.next_waiting()).collect();
        assert_eq!(got.concat(), "befdacgh");
        assert_eq!(r.next_waiting(), None);
        assert_eq!(r.state.lock().unwrap().workers, 0);
        assert!(!r.enqueue(&ids("k"), 1000), "nothing to do");
    }

    #[test]
    fn waiting_ends_when_the_address_answers() {
        use std::cell::Cell;
        let run = |ready_at: u64, works_from: f64| {
            let (clock, asked) = (Cell::new(100.0), Cell::new(0));
            wait_ready(
                ready_at,
                || clock.get(),
                |d| clock.set(clock.get() + d.as_secs_f64()),
                || {
                    asked.set(asked.get() + 1);
                    clock.get() >= works_from
                },
            );
            (clock.get(), asked.get())
        };
        // Works 2 s before its time: no waiting for the rest.
        let (at, _) = run(105, 103.0);
        assert!((103.0..103.5).contains(&at), "{at}");
        // Never works: gives up a second after its time.
        let (at, _) = run(105, f64::MAX);
        assert!((106.0..106.5).contains(&at), "{at}");
        // Long usable: no request at all.
        assert_eq!(run(50, 0.0), (100.0, 0));
        // A clock far off does not hang the player.
        assert!(run(100_000, f64::MAX).0 < 116.0);
    }

    #[test]
    fn video_ids_only() {
        assert!(is_video_id("dQw4w9WgXcQ") && is_video_id("a-b_c4w9WgX"));
        assert!(!is_video_id("dQw4w9WgXc") && !is_video_id("dQw4w9WgX&x"));
    }

    #[test]
    fn fetch_output_has_url_and_ready_time() {
        let out = "https://g/videoplayback?expire=10000&itag=140\n1797842830\n";
        assert_eq!(
            parse_fetched(out),
            Some(Fetched {
                url: "https://g/videoplayback?expire=10000&itag=140".into(),
                ready_at: Some(1797842830),
            })
        );
        let na = "https://g/videoplayback?x=1\nNA\n";
        assert_eq!(parse_fetched(na).unwrap().ready_at, None);
        assert_eq!(parse_fetched("WARNING: x\n"), None);
    }

    #[test]
    fn resolver_forgets_on_error() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = counting_resolver(calls.clone(), false);
        let a = r.url_at("abc", 1000).unwrap();
        r.forget("abc");
        let b = r.url_at("abc", 1000).unwrap();
        assert_ne!(a.url, b.url);
        let failing = counting_resolver(calls, true);
        assert!(failing.url_at("abc", 1000).is_err());
    }

    #[test]
    fn checksum_finds_zip_asset() {
        let sums = format!(
            "{}  yt-dlp_macos\n{}  yt-dlp_macos.zip\n",
            "a".repeat(64),
            "b".repeat(64)
        );
        assert_eq!(checksum_for(&sums, ASSET), Some("b".repeat(64)));
    }

    #[test]
    fn find_prefers_onedir_then_onefile() {
        let bin = std::env::temp_dir().join(format!("tapedeck-ytbin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bin);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("yt-dlp"), b"old").unwrap();
        let t = Tools::find(&bin);
        assert!(t.own && t.slow);
        assert_eq!(t.ytdlp.as_deref(), Some(bin.join("yt-dlp").as_path()));

        std::fs::create_dir_all(bin.join("yt-dlp_macos")).unwrap();
        std::fs::write(bin.join("yt-dlp_macos/yt-dlp_macos"), b"new").unwrap();
        let t = Tools::find(&bin);
        assert!(t.own && !t.slow);
        assert_eq!(
            t.ytdlp.as_deref(),
            Some(bin.join("yt-dlp_macos/yt-dlp_macos").as_path())
        );
        std::fs::remove_dir_all(&bin).unwrap();
    }

    #[test]
    fn compact_ogg_is_mono_smaller_and_plays() {
        let dir = std::env::temp_dir().join(format!("tapedeck-yt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A WAV stands in for the downloaded track: 3 s of stereo tones.
        let wav = dir.join("t.wav");
        let rate = 44100u32;
        let n = rate * 3;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + n * 4).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * 4).to_le_bytes());
        b.extend(4u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend((n * 4).to_le_bytes());
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let l = ((t * 300.0 * std::f32::consts::TAU).sin() * 9000.0) as i16;
            let r = ((t * 500.0 * std::f32::consts::TAU).sin() * 9000.0) as i16;
            b.extend(l.to_le_bytes());
            b.extend(r.to_le_bytes());
        }
        std::fs::write(&wav, &b).unwrap();
        let mut last = 0.0;
        let out = compress(&wav, Some(3.0), &mut |_, p| last = p).unwrap();
        assert_eq!(out.extension().unwrap(), "ogg");
        assert!(!wav.exists(), "the original is replaced");
        let size = std::fs::metadata(&out).unwrap().len();
        assert!(size < b.len() as u64 / 10, "ogg {size} bytes");
        assert_eq!(last, 1.0);
        let f = std::fs::File::open(&out).unwrap();
        let d = rodio::Decoder::builder()
            .with_data(f)
            .with_hint("ogg")
            .build()
            .unwrap();
        use rodio::Source;
        assert_eq!(d.channels().get(), 1);
        let frames = d.count() as f32;
        assert!((frames / rate as f32 - 3.0).abs() < 0.2, "{frames} frames");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn youtube_urls_only() {
        assert!(is_youtube_url("https://www.youtube.com/watch?v=abc"));
        assert!(is_youtube_url(" https://youtu.be/abc "));
        assert!(is_youtube_url("https://music.youtube.com/watch?v=abc"));
        assert!(!is_youtube_url("http://youtube.com/watch?v=abc"));
        assert!(!is_youtube_url("https://youtube.com.evil.example/x"));
        assert!(!is_youtube_url("https://example.com/?u=youtube.com"));
        assert!(!is_youtube_url("--exec=rm"));
    }

    #[test]
    fn progress_and_result_lines() {
        assert_eq!(parse_progress("PROG  42.5%"), Some(0.425));
        assert_eq!(parse_progress("PROG 100.0%"), Some(1.0));
        assert_eq!(parse_progress("PROG N/A"), None);
        assert_eq!(parse_progress("[download] 5%"), None);
        let r = parse_result(
            r#"JSON {"id": "x1", "title": "T", "uploader": "U", "duration": 19, "thumbnail": null, "filepath": "/tmp/T [x1].m4a"}"#,
        )
        .unwrap();
        assert_eq!(r.id, "x1");
        assert_eq!(r.duration, Some(19.0));
        assert_eq!(r.thumbnail, None);
        assert_eq!(r.filepath, PathBuf::from("/tmp/T [x1].m4a"));
        assert!(parse_result("JSON {broken").is_none());
    }
}

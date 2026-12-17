//! Audio from YouTube for listening later.
//!
//! yt-dlp fetches the AAC audio track YouTube already has (format 140, about
//! 128 kbps): no video and no re-encoding, so it is quick. The app keeps its
//! own copy of yt-dlp (the official standalone build, checked against the
//! release's SHA-256 list, updated with `-U`), so nothing has to be installed;
//! a yt-dlp already on the Mac is used when there is no own copy.
//!
//! "Compact" re-encodes the track inside the app to mono Ogg Vorbis (pure-Rust
//! encoder, no ffmpeg), about a third of the size and plenty for speech.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Homebrew and pip put tools here; apps started from Finder don't see the shell PATH.
/// yt-dlp also looks for a JavaScript runtime (deno) on the PATH it gets.
const EXTRA_DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];
const AUDIO_FORMAT: &str = "140/bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]";
const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// The standalone macOS build (Python inside), universal binary.
const ASSET: &str = "yt-dlp_macos";
const OWN_NAME: &str = "yt-dlp";
/// Vorbis quality for compact files: about 45–55 kbps for mono speech.
const COMPACT_QUALITY: f32 = 0.0;

#[derive(Serialize, Clone, Debug)]
pub struct Tools {
    pub ytdlp: Option<PathBuf>,
    /// The app's own copy (it can update itself), not one installed by the user.
    pub own: bool,
}

impl Tools {
    /// The own copy in `bin_dir` first, else one on the Mac.
    pub fn find(bin_dir: &Path) -> Self {
        let own = bin_dir.join(OWN_NAME);
        if own.is_file() {
            return Self {
                ytdlp: Some(own),
                own: true,
            };
        }
        Self {
            ytdlp: find_tool("yt-dlp"),
            own: false,
        }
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

/// Downloads the official standalone yt-dlp into `bin_dir`, checks its SHA-256
/// against the release's list, and makes it executable. Reports progress 0..1.
pub fn install(bin_dir: &Path, mut on_progress: impl FnMut(f32)) -> anyhow::Result<PathBuf> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(crate::radio::USER_AGENT)
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .timeout_recv_body(Some(std::time::Duration::from_secs(60)))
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
    let tmp = bin_dir.join(format!("{OWN_NAME}.part"));
    let resp = agent.get(format!("{RELEASE}/{ASSET}")).call()?;
    let total: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let mut body = resp.into_body().into_reader();
    let mut file = std::fs::File::create(&tmp)?;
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
            on_progress((got as f32 / t as f32).min(1.0));
        }
    }
    file.flush()?;
    drop(file);

    let actual = sha256_of(&tmp)?;
    if actual != expected {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!("Контрольная сумма yt-dlp не совпала, файл удалён");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    let target = bin_dir.join(OWN_NAME);
    std::fs::rename(&tmp, &target)?;
    on_progress(1.0);
    Ok(target)
}

/// Updates the app's own copy with yt-dlp's built-in updater (it checks the
/// release signature itself). Returns the version after the update.
pub fn update(tools: &Tools) -> anyhow::Result<String> {
    anyhow::ensure!(
        tools.own,
        "Это yt-dlp, установленный не приложением: обнови его сам"
    );
    let path = tools.ytdlp.as_ref().expect("own copy has a path");
    let out = Command::new(path)
        .arg("-U")
        .env("PATH", search_path())
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!(
            err.lines()
                .rev()
                .find(|l| l.contains("ERROR"))
                .unwrap_or("Не удалось обновить yt-dlp")
                .trim()
                .to_string()
        );
    }
    tools
        .version()
        .ok_or_else(|| anyhow::anyhow!("yt-dlp не запускается после обновления"))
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

//! New versions from GitHub releases: of the app itself, and of the app's own yt-dlp.
//!
//! The app update downloads the release's `Tapedeck.zip`, checks it against the
//! SHA-256 GitHub lists for the asset, unpacks it with `ditto`, checks the bundle
//! id, swaps it for the running bundle and starts the new one after this one quits.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const APP_REPO: &str = "SDH4114/tapedeck";
pub const YTDLP_REPO: &str = "yt-dlp/yt-dlp";
const ASSET: &str = "Tapedeck.zip";
const BUNDLE_ID: &str = "com.amikolabs.tapedeck";

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    /// The tag without a leading "v".
    pub version: String,
    pub name: String,
    /// Release notes, Markdown.
    pub notes: String,
    pub page: String,
    /// The app archive and its SHA-256, when the release has them.
    #[serde(skip)]
    pub zip_url: Option<String>,
    #[serde(skip)]
    pub zip_sha256: Option<String>,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(crate::radio::USER_AGENT)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn parse_release(json: &str) -> anyhow::Result<Release> {
    let raw: RawRelease = serde_json::from_str(json)?;
    anyhow::ensure!(!raw.draft && !raw.prerelease, "Это не готовый выпуск");
    let asset = raw.assets.iter().find(|a| a.name == ASSET);
    let notes = raw.body.unwrap_or_default();
    let zip_sha256 = asset.and_then(|a| {
        a.digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .map(str::to_string)
            .or_else(|| sha_in_notes(&notes))
            .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
            .map(|h| h.to_ascii_lowercase())
    });
    Ok(Release {
        version: raw.tag_name.trim_start_matches('v').to_string(),
        name: raw.name.unwrap_or_else(|| raw.tag_name.clone()),
        tag: raw.tag_name,
        notes,
        page: raw.html_url,
        zip_url: asset.map(|a| a.browser_download_url.clone()),
        zip_sha256,
    })
}

/// Older releases name the hash in their notes: "SHA-256 of `Tapedeck.zip`: `…`".
fn sha_in_notes(notes: &str) -> Option<String> {
    let line = notes
        .lines()
        .find(|l| l.contains("SHA-256") && l.contains(ASSET))?;
    line.split('`')
        .map(str::trim)
        .find(|p| p.len() == 64 && p.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
}

/// The newest published release of `repo` ("owner/name").
pub fn latest(repo: &str) -> anyhow::Result<Release> {
    let json = agent(Duration::from_secs(10))
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .call()?
        .into_body()
        .read_to_string()?;
    parse_release(&json)
}

/// The release of one tag, for "what's new" after an update.
pub fn by_tag(repo: &str, tag: &str) -> anyhow::Result<Release> {
    let json = agent(Duration::from_secs(10))
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/tags/{tag}"
        ))
        .header("Accept", "application/vnd.github+json")
        .call()?
        .into_body()
        .read_to_string()?;
    parse_release(&json)
}

/// "v1.10.0" → [1, 10, 0]; yt-dlp's "2026.12.12" works the same way.
fn version_parts(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .map_while(|p| p.parse().ok())
        .collect()
}

/// True when `latest` is a higher version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    let (a, b) = (version_parts(latest), version_parts(current));
    !a.is_empty() && a > b
}

/// The .app bundle the running program is in, if it runs from one.
pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    // …/Tapedeck.app/Contents/MacOS/tapedeck
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

fn sha256_of(path: &Path) -> anyhow::Result<String> {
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

fn bundle_id(app: &Path) -> Option<String> {
    let out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleIdentifier"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Downloads, checks and puts the new bundle in place of `target`.
/// Reports download progress 0..1. The running program keeps working
/// (macOS keeps its files open); call `relaunch` afterwards.
pub fn install(
    release: &Release,
    target: &Path,
    work_dir: &Path,
    mut on_progress: impl FnMut(f32),
) -> anyhow::Result<()> {
    let url = release
        .zip_url
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("В выпуске нет {ASSET}"))?;
    let expected = release
        .zip_sha256
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("У выпуска нет контрольной суммы: обнови вручную"))?;

    let _ = std::fs::remove_dir_all(work_dir);
    std::fs::create_dir_all(work_dir)?;
    let zip = work_dir.join(ASSET);
    let resp = agent(Duration::from_secs(600)).get(url).call()?;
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
            on_progress((got as f32 / t as f32).min(1.0));
        }
    }
    file.flush()?;
    drop(file);
    anyhow::ensure!(
        sha256_of(&zip)? == expected,
        "Контрольная сумма обновления не совпала"
    );

    let unpacked = work_dir.join("new");
    let ok = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&zip)
        .arg(&unpacked)
        .status()?
        .success();
    anyhow::ensure!(ok, "Не удалось распаковать обновление");
    let new_app = std::fs::read_dir(&unpacked)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| anyhow::anyhow!("В архиве нет приложения"))?;
    anyhow::ensure!(
        bundle_id(&new_app).as_deref() == Some(BUNDLE_ID),
        "В архиве чужое приложение"
    );

    // Old bundle aside first (next to it: a rename never crosses volumes),
    // so a failed copy can be undone.
    let old = target.with_file_name(".Tapedeck-old.app");
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(target, &old)
        .map_err(|e| anyhow::anyhow!("Нет прав заменить {}: {e}", target.display()))?;
    let copied = Command::new("/usr/bin/ditto")
        .arg(&new_app)
        .arg(target)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !copied {
        let _ = std::fs::remove_dir_all(target);
        std::fs::rename(&old, target)?;
        anyhow::bail!("Не удалось поставить новую версию, оставил старую");
    }
    // The running program does not need its files any more (it is mapped in memory).
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::remove_dir_all(work_dir);
    on_progress(1.0);
    Ok(())
}

/// Opens `app` once this process (pid) has exited.
pub fn relaunch(app: &Path) -> anyhow::Result<()> {
    let script = format!(
        "while kill -0 {} 2>/dev/null; do sleep 0.2; done; /usr/bin/open \"$0\"",
        std::process::id()
    );
    Command::new("/bin/sh")
        .args(["-c", &script])
        .arg(app)
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("v1.2.0", "1.1.0"));
        assert!(is_newer("v1.10.0", "1.9.3"));
        assert!(!is_newer("v1.1.0", "1.1.0"));
        assert!(!is_newer("v1.0.9", "1.1.0"));
        assert!(is_newer("2026.12.12", "2026.12.6"));
        assert!(!is_newer("2026.12.06", "2026.12.12"));
        assert!(!is_newer("nightly", "1.0.0"));
    }

    #[test]
    fn release_json_with_digest_or_hash_in_notes() {
        let h = "2fc3dfdf11c9071e6223fc27847d3cdd6b45e4c18f29d6141ae450215158709a";
        let with_digest = format!(
            r#"{{"tag_name":"v1.2.0","name":"Tapedeck 1.2","body":"New","html_url":"https://x/r",
            "assets":[{{"name":"Tapedeck.zip","browser_download_url":"https://x/z","digest":"sha256:{h}"}}]}}"#
        );
        let r = parse_release(&with_digest).unwrap();
        assert_eq!(r.version, "1.2.0");
        assert_eq!(r.zip_url.as_deref(), Some("https://x/z"));
        assert_eq!(r.zip_sha256.as_deref(), Some(h));

        let in_notes = format!(
            r#"{{"tag_name":"v1.0.0","body":"x\nSHA-256 of `Tapedeck.zip`: `{h}`\n","html_url":"u",
            "assets":[{{"name":"Tapedeck.zip","browser_download_url":"z"}}]}}"#
        );
        assert_eq!(
            parse_release(&in_notes).unwrap().zip_sha256.as_deref(),
            Some(h)
        );

        let none = r#"{"tag_name":"v1.0.0","html_url":"u","assets":[]}"#;
        let r = parse_release(none).unwrap();
        assert_eq!((r.zip_url, r.zip_sha256), (None, None));
        assert!(parse_release(r#"{"tag_name":"v2","html_url":"u","draft":true}"#).is_err());
    }
}

//! Which browser's YouTube cookies yt-dlp reads (`--cookies-from-browser`).
//!
//! Nothing is copied or stored: yt-dlp reads the browser's cookie database on
//! every call, so signing out in the browser signs the app out too. Zen and
//! other Firefox forks keep a `profiles.ini`; their profile folder is passed as
//! `firefox:<folder>`.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BrowserChoice {
    /// What goes after `--cookies-from-browser`.
    pub id: String,
    pub label: String,
}

/// Firefox-like browsers: label and the folder with `profiles.ini` under Application Support.
const FIREFOX_LIKE: &[(&str, &str)] = &[("Zen", "zen"), ("Firefox", "Firefox")];

/// Chromium browsers yt-dlp knows by name: label, app bundle, yt-dlp name.
const CHROMIUM: &[(&str, &str, &str)] = &[
    ("Chrome", "Google Chrome.app", "chrome"),
    ("Brave", "Brave Browser.app", "brave"),
    ("Edge", "Microsoft Edge.app", "edge"),
    ("Vivaldi", "Vivaldi.app", "vivaldi"),
];

/// The default profile of a `profiles.ini`: the one an install section names,
/// else the one marked `Default=1`, else the first. Paths as written in the file.
pub fn default_profile(ini: &str) -> Option<(String, bool)> {
    let mut install: Option<String> = None;
    let mut profiles: Vec<(String, bool, bool)> = Vec::new(); // path, relative, default
    let mut section = String::new();
    for line in ini.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
            if section.starts_with("Profile") {
                profiles.push((String::new(), true, false));
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if section.starts_with("Install") && key == "Default" && install.is_none() {
            install = Some(value.to_string());
        } else if section.starts_with("Profile")
            && let Some(p) = profiles.last_mut()
        {
            match key {
                "Path" => p.0 = value.to_string(),
                "IsRelative" => p.1 = value != "0",
                "Default" => p.2 = value == "1",
                _ => {}
            }
        }
    }
    profiles.retain(|p| !p.0.is_empty());
    if let Some(path) = install {
        let relative = profiles
            .iter()
            .find(|p| p.0 == path)
            .map_or(!path.starts_with('/'), |p| p.1);
        return Some((path, relative));
    }
    profiles
        .iter()
        .find(|p| p.2)
        .or(profiles.first())
        .map(|p| (p.0.clone(), p.1))
}

fn support_dir(home: &Path) -> PathBuf {
    home.join("Library/Application Support")
}

/// `firefox:<profile folder>` for a Firefox-like browser installed for this user.
fn firefox_like(home: &Path, folder: &str) -> Option<String> {
    let base = support_dir(home).join(folder);
    let ini = std::fs::read_to_string(base.join("profiles.ini")).ok()?;
    let (path, relative) = default_profile(&ini)?;
    let dir = if relative {
        base.join(path)
    } else {
        PathBuf::from(path)
    };
    dir.is_dir()
        .then(|| format!("firefox:{}", dir.to_string_lossy()))
}

/// Browsers found on this Mac, Zen first. `apps` is where app bundles live.
pub fn available(home: &Path, apps: &Path) -> Vec<BrowserChoice> {
    let mut out: Vec<BrowserChoice> = FIREFOX_LIKE
        .iter()
        .filter_map(|(label, folder)| {
            firefox_like(home, folder).map(|id| BrowserChoice {
                id,
                label: (*label).to_string(),
            })
        })
        .collect();
    for (label, bundle, name) in CHROMIUM {
        if apps.join(bundle).exists() {
            out.push(BrowserChoice {
                id: (*name).to_string(),
                label: (*label).to_string(),
            });
        }
    }
    // Arc is Chromium with its own folder.
    let arc = support_dir(home).join("Arc/User Data");
    if apps.join("Arc.app").exists() && arc.is_dir() {
        out.push(BrowserChoice {
            id: format!("chrome:{}", arc.to_string_lossy()),
            label: "Arc".into(),
        });
    }
    // Safari needs Full Disk Access for the app; the UI says so.
    out.push(BrowserChoice {
        id: "safari".into(),
        label: "Safari".into(),
    });
    out
}

/// The cookie source for a pref value: "auto" = Zen, else Firefox; "none" = no
/// cookies; anything else is passed through as given.
pub fn resolve(pref: &str, home: &Path) -> Option<String> {
    match pref.trim() {
        "" | "auto" => FIREFOX_LIKE
            .iter()
            .find_map(|(_, folder)| firefox_like(home, folder)),
        "none" => None,
        other => Some(other.to_string()),
    }
}

/// The label of a cookie source, for the status line.
pub fn label_of(spec: &str, home: &Path, apps: &Path) -> String {
    available(home, apps)
        .into_iter()
        .find(|b| b.id == spec)
        .map(|b| b.label)
        .unwrap_or_else(|| spec.split(':').next().unwrap_or(spec).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZEN_INI: &str = "[Install6ED35B3CA1B5D3AF]\nDefault=Profiles/r811y5au.Default (release)\nLocked=1\n\n[Profile1]\nName=Default Profile\nIsRelative=1\nPath=Profiles/o9kv2ujh.Default Profile\nDefault=1\n\n[Profile0]\nName=Default (release)\nIsRelative=1\nPath=Profiles/r811y5au.Default (release)\n\n[General]\nStartWithLastProfile=1\n";

    fn temp_home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tapedeck-br-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn add_profile(home: &Path, folder: &str, ini: &str, profile: &str) -> PathBuf {
        let base = support_dir(home).join(folder);
        std::fs::create_dir_all(base.join(profile)).unwrap();
        std::fs::write(base.join("profiles.ini"), ini).unwrap();
        base.join(profile)
    }

    #[test]
    fn zen_default_profile_from_install_section() {
        assert_eq!(
            default_profile(ZEN_INI),
            Some(("Profiles/r811y5au.Default (release)".into(), true))
        );
    }

    #[test]
    fn profile_default_flag_when_no_install_section() {
        let ini = "[Profile0]\nPath=Profiles/a\nIsRelative=1\n[Profile1]\nPath=Profiles/b\nIsRelative=1\nDefault=1\n";
        assert_eq!(default_profile(ini), Some(("Profiles/b".into(), true)));
        let first = "[Profile0]\nPath=Profiles/a\n";
        assert_eq!(default_profile(first), Some(("Profiles/a".into(), true)));
        assert_eq!(default_profile("[General]\nVersion=2\n"), None);
    }

    #[test]
    fn absolute_profile_path_kept() {
        let ini = "[Profile0]\nPath=/Volumes/x/profile\nIsRelative=0\nDefault=1\n";
        assert_eq!(
            default_profile(ini),
            Some(("/Volumes/x/profile".into(), false))
        );
    }

    #[test]
    fn auto_prefers_zen_then_firefox() {
        let home = temp_home("auto");
        assert_eq!(resolve("auto", &home), None);
        let ff = add_profile(
            &home,
            "Firefox",
            "[Profile0]\nPath=Profiles/f\nIsRelative=1\nDefault=1\n",
            "Profiles/f",
        );
        assert_eq!(
            resolve("auto", &home),
            Some(format!("firefox:{}", ff.display()))
        );
        let zen = add_profile(&home, "zen", ZEN_INI, "Profiles/r811y5au.Default (release)");
        assert_eq!(
            resolve("auto", &home),
            Some(format!("firefox:{}", zen.display()))
        );
        assert_eq!(
            resolve("", &home),
            Some(format!("firefox:{}", zen.display()))
        );

        let apps = home.join("Applications");
        std::fs::create_dir_all(apps.join("Brave Browser.app")).unwrap();
        let ids: Vec<String> = available(&home, &apps)
            .into_iter()
            .map(|b| b.label)
            .collect();
        assert_eq!(ids, ["Zen", "Firefox", "Brave", "Safari"]);
        assert_eq!(
            label_of(&format!("firefox:{}", zen.display()), &home, &apps),
            "Zen"
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn none_gives_no_cookies() {
        let home = temp_home("none");
        add_profile(&home, "zen", ZEN_INI, "Profiles/r811y5au.Default (release)");
        assert_eq!(resolve("none", &home), None);
        assert_eq!(resolve("chrome", &home).as_deref(), Some("chrome"));
        std::fs::remove_dir_all(&home).unwrap();
    }
}

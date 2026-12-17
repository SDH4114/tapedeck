//! Local audio: music folders (with the "My lo-fi" shelf) and audiobooks made
//! of your own files (one M4B/MP3 file, or a folder of chapter files).
//!
//! Folders are walked again every few seconds; only files that are new or
//! changed (size or modification time) get their tags read, so a rescan of a
//! large folder costs a directory walk.

use crate::shelf::{Episode, Show, ShowKind};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTagKey};
use symphonia::core::probe::Hint;

pub const MUSIC_SHOW: &str = "music";
pub const LOFI_SHOW: &str = "mylofi";
/// Deep enough for Artist/Album/CD1; stops loops through odd folder links.
const MAX_DEPTH: usize = 8;
const MAX_TRACKS: usize = 50_000;

const MUSIC_EXT: &[&str] = &[
    "mp3", "m4a", "aac", "flac", "wav", "aif", "aiff", "ogg", "oga",
];
const BOOK_EXT: &[&str] = &["m4b", "m4a", "mp3", "aac", "flac", "ogg", "oga", "wav"];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Track {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_no: Option<u32>,
    pub duration_secs: Option<f64>,
    pub size: u64,
    pub modified: u64,
}

/// Tracks of all music folders, cached in `music.json` between launches.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct MusicIndex {
    pub tracks: Vec<Track>,
}

#[derive(Default, Debug, PartialEq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_no: Option<u32>,
    pub duration_secs: Option<f64>,
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn is_music(path: &Path) -> bool {
    MUSIC_EXT.contains(&ext_of(path).as_str())
}

pub fn is_book_file(path: &Path) -> bool {
    BOOK_EXT.contains(&ext_of(path).as_str())
}

/// Audio files under `dir`, hidden entries skipped, symlinks not followed.
pub fn walk(dir: &Path, accept: fn(&Path) -> bool) -> Vec<(PathBuf, std::fs::Metadata)> {
    walk_skipping(dir, accept, &[])
}

/// Like `walk`, but never goes into the folders in `skip`.
pub fn walk_skipping(
    dir: &Path,
    accept: fn(&Path) -> bool,
    skip: &[PathBuf],
) -> Vec<(PathBuf, std::fs::Metadata)> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() && depth < MAX_DEPTH && !skip.contains(&path) {
                stack.push((path, depth + 1));
            } else if ft.is_file()
                && accept(&path)
                && let Ok(meta) = entry.metadata()
            {
                out.push((path, meta));
                if out.len() >= MAX_TRACKS {
                    return out;
                }
            }
        }
    }
    out
}

fn modified_secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Walks the folders again; returns the new index and whether it changed.
/// Tags are read only for files that are new or changed since `old`.
pub fn rescan(folders: &[PathBuf], old: &MusicIndex) -> (MusicIndex, bool) {
    rescan_skipping(folders, &[], old)
}

/// Like `rescan`, leaving out the folders in `skip` (the downloads folder
/// inside the Tapedeck folder holds speech, not music).
pub fn rescan_skipping(
    folders: &[PathBuf],
    skip: &[PathBuf],
    old: &MusicIndex,
) -> (MusicIndex, bool) {
    let known: HashMap<&str, &Track> = old.tracks.iter().map(|t| (t.path.as_str(), t)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut tracks = Vec::new();
    for folder in folders {
        for (path, meta) in walk_skipping(folder, is_music, skip) {
            let key = path.to_string_lossy().into_owned();
            if !seen.insert(key.clone()) {
                continue;
            }
            let (size, modified) = (meta.len(), modified_secs(&meta));
            match known.get(key.as_str()) {
                Some(t) if t.size == size && t.modified == modified => tracks.push((*t).clone()),
                _ => {
                    let tags = read_tags(&path).unwrap_or_default();
                    tracks.push(track_from(&path, tags, size, modified));
                }
            }
        }
    }
    tracks.sort_by(track_order);
    let index = MusicIndex { tracks };
    let changed = index != *old;
    (index, changed)
}

fn track_from(path: &Path, tags: Tags, size: u64, modified: u64) -> Track {
    Track {
        path: path.to_string_lossy().into_owned(),
        title: tags.title.unwrap_or_else(|| file_title(path)),
        artist: tags.artist.unwrap_or_default(),
        album: tags.album.unwrap_or_default(),
        track_no: tags.track_no,
        duration_secs: tags.duration_secs,
        size,
        modified,
    }
}

/// "03 - Night drive.mp3" → "03 - Night drive".
fn file_title(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Artist, album, track number, then title; empty artists last.
fn track_order(a: &Track, b: &Track) -> Ordering {
    let key = |t: &Track| {
        (
            t.artist.is_empty(),
            t.artist.to_lowercase(),
            t.album.to_lowercase(),
        )
    };
    key(a)
        .cmp(&key(b))
        .then(
            a.track_no
                .unwrap_or(u32::MAX)
                .cmp(&b.track_no.unwrap_or(u32::MAX)),
        )
        .then_with(|| natural_cmp(&a.title, &b.title))
        .then_with(|| a.path.cmp(&b.path))
}

/// Compares numbers inside names by value: "Chapter 2" before "Chapter 10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = a.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    a.next();
                }
                let mut nb = String::new();
                while let Some(c) = b.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(c);
                    b.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Title, artist, album, track number and length from the file's tags.
pub fn read_tags(path: &Path) -> anyhow::Result<Tags> {
    let file = std::fs::File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    hint.with_extension(&ext_of(path));
    let mut probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut tags = Tags::default();
    if let Some(rev) = probed.metadata.get().as_ref().and_then(|m| m.current()) {
        apply_tags(&mut tags, rev);
    }
    if let Some(rev) = probed.format.metadata().current() {
        apply_tags(&mut tags, rev);
    }
    if let Some(track) = probed.format.default_track() {
        let p = &track.codec_params;
        if let (Some(frames), Some(tb)) = (p.n_frames, p.time_base) {
            let t = tb.calc_time(frames);
            tags.duration_secs = Some(t.seconds as f64 + t.frac);
        } else if let (Some(frames), Some(rate)) = (p.n_frames, p.sample_rate) {
            tags.duration_secs = Some(frames as f64 / f64::from(rate));
        }
    }
    Ok(tags)
}

fn apply_tags(tags: &mut Tags, rev: &MetadataRevision) {
    for tag in rev.tags() {
        let value = tag.value.to_string().trim().to_string();
        if value.is_empty() {
            continue;
        }
        match tag.std_key {
            Some(StandardTagKey::TrackTitle) => tags.title = Some(value),
            Some(StandardTagKey::Artist) => tags.artist = Some(value),
            Some(StandardTagKey::AlbumArtist) if tags.artist.is_none() => tags.artist = Some(value),
            Some(StandardTagKey::Album) => tags.album = Some(value),
            Some(StandardTagKey::TrackNumber) => {
                // "3/12" or "3"
                tags.track_no = value.split('/').next().and_then(|n| n.trim().parse().ok());
            }
            _ => {}
        }
    }
}

/// A local track as something the player can play. Music never records a spot.
pub fn track_episode(t: &Track, show_id: &str) -> Episode {
    let artist = if t.artist.is_empty() {
        t.album.clone()
    } else {
        t.artist.clone()
    };
    Episode {
        id: format!("{show_id}|{}", t.path),
        show_id: show_id.to_string(),
        show_title: artist,
        kind: ShowKind::Music,
        title: t.title.clone(),
        url: t.path.clone(),
        artwork: String::new(),
        duration_secs: t.duration_secs,
        published: None,
        position_secs: 0.0,
        done: false,
    }
}

// ---- local audiobooks ----

/// FNV-1a: a short stable id from a path or a feed address.
pub fn short_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// A book from one file (its chapters are marks inside it) or from a folder
/// (each audio file is a chapter).
pub fn book_show(path: &Path) -> anyhow::Result<Show> {
    let meta = std::fs::metadata(path)?;
    let first = if meta.is_dir() {
        let files = book_files(path);
        anyhow::ensure!(!files.is_empty(), "В папке нет аудиофайлов");
        files[0].clone()
    } else {
        anyhow::ensure!(is_book_file(path), "Это не аудиофайл");
        path.to_path_buf()
    };
    let tags = read_tags(&first).unwrap_or_default();
    let name = if meta.is_dir() {
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        file_title(path)
    };
    let title = match (&tags.album, meta.is_dir()) {
        (Some(album), _) => album.clone(),
        (None, false) => tags.title.clone().unwrap_or(name),
        (None, true) => name,
    };
    let key = path.to_string_lossy().into_owned();
    Ok(Show {
        id: format!("local:{}", short_hash(&key)),
        kind: ShowKind::Book,
        title,
        author: tags.artist.unwrap_or_default(),
        feed: key,
        artwork: String::new(),
    })
}

fn book_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = walk(dir, is_book_file)
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    files.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    files
}

pub fn book_episodes(show: &Show) -> anyhow::Result<Vec<Episode>> {
    let root = Path::new(&show.feed);
    anyhow::ensure!(
        root.exists(),
        "Файл или папка книги не найдены: {}",
        show.feed
    );
    let files = if root.is_dir() {
        book_files(root)
    } else {
        vec![root.to_path_buf()]
    };
    Ok(files
        .iter()
        .map(|p| {
            let tags = read_tags(p).unwrap_or_default();
            let rel = p
                .strip_prefix(root)
                .ok()
                .filter(|r| !r.as_os_str().is_empty())
                .unwrap_or(p.file_name().map(Path::new).unwrap_or(p));
            let title = if root.is_dir() {
                tags.title.unwrap_or_else(|| file_title(p))
            } else {
                show.title.clone()
            };
            Episode {
                id: format!("{}|{}", show.id, rel.to_string_lossy()),
                show_id: show.id.clone(),
                show_title: show.title.clone(),
                kind: ShowKind::Book,
                title,
                url: p.to_string_lossy().into_owned(),
                artwork: String::new(),
                duration_secs: tags.duration_secs,
                published: None,
                position_secs: 0.0,
                done: false,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tapedeck-local-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A short valid WAV file (16-bit mono silence).
    fn wav(path: &Path, secs: u32) {
        let rate = 8000u32;
        let data = rate * 2 * secs;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * 2).to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data.to_le_bytes());
        b.extend(vec![0u8; data as usize]);
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn natural_order() {
        let mut names = vec![
            "Chapter 10",
            "chapter 2",
            "Chapter 1",
            "Intro",
            "Chapter 02b",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec![
                "Chapter 1",
                "chapter 2",
                "Chapter 02b",
                "Chapter 10",
                "Intro"
            ]
        );
    }

    #[test]
    fn scan_finds_audio_skips_hidden_and_reuses_unchanged() {
        let dir = temp_dir("scan");
        std::fs::create_dir_all(dir.join("Album/.hidden")).unwrap();
        wav(&dir.join("Album/02 Second.wav"), 1);
        wav(&dir.join("Album/01 First.wav"), 2);
        wav(&dir.join("Album/.hidden/x.wav"), 1);
        std::fs::write(dir.join("Album/cover.jpg"), b"jpg").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();

        let (index, changed) = rescan(std::slice::from_ref(&dir), &MusicIndex::default());
        assert!(changed);
        let titles: Vec<&str> = index.tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["01 First", "02 Second"]);
        let d = index.tracks[0].duration_secs.unwrap();
        assert!((d - 2.0).abs() < 0.01, "duration {d}");

        let (again, changed) = rescan(std::slice::from_ref(&dir), &index);
        assert!(!changed);
        assert_eq!(again, index);

        std::fs::remove_file(dir.join("Album/01 First.wav")).unwrap();
        let (fewer, changed) = rescan(std::slice::from_ref(&dir), &again);
        assert!(changed);
        assert_eq!(fewer.tracks.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skipped_folder_is_left_out() {
        let dir = temp_dir("skip");
        std::fs::create_dir_all(dir.join("YouTube")).unwrap();
        wav(&dir.join("beat.wav"), 1);
        wav(&dir.join("YouTube/talk.wav"), 1);
        let (index, _) = rescan_skipping(
            std::slice::from_ref(&dir),
            &[dir.join("YouTube")],
            &MusicIndex::default(),
        );
        let titles: Vec<&str> = index.tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["beat"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_book_lists_chapters_in_natural_order() {
        let dir = temp_dir("book");
        let book = dir.join("My Book");
        std::fs::create_dir_all(&book).unwrap();
        for name in ["Part 10.wav", "Part 2.wav", "Part 1.wav"] {
            wav(&book.join(name), 1);
        }
        let show = book_show(&book).unwrap();
        assert_eq!(show.title, "My Book");
        assert!(show.id.starts_with("local:"));
        assert_eq!(show.kind, ShowKind::Book);
        let eps = book_episodes(&show).unwrap();
        let titles: Vec<&str> = eps.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, vec!["Part 1", "Part 2", "Part 10"]);
        assert_eq!(eps[0].id, format!("{}|Part 1.wav", show.id));

        let single = book_show(&book.join("Part 1.wav")).unwrap();
        let one = book_episodes(&single).unwrap();
        assert_eq!(one.len(), 1);
        assert_ne!(single.id, show.id);

        assert!(book_show(&dir.join("missing")).is_err());
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        assert!(book_show(&dir.join("empty")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_is_stable() {
        assert_eq!(short_hash("abc"), short_hash("abc"));
        assert_ne!(short_hash("abc"), short_hash("abd"));
        assert_eq!(short_hash("").len(), 16);
    }
}

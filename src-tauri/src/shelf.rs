//! Podcasts, audiobooks and downloads: search, episode lists and the library
//! (subscriptions and where you stopped in each episode).
//!
//! Podcasts are found through the iTunes Search API and read from their RSS
//! feeds. Audiobooks are LibriVox recordings, searched and listed through
//! archive.org (LibriVox's own API only matches titles from the start).

use crate::radio;
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

/// Episodes this close to the end count as listened to.
const DONE_MARGIN_SECS: f64 = 20.0;
/// Feeds of long-running shows can be several megabytes.
const FEED_LIMIT_BYTES: u64 = 40 * 1024 * 1024;
const MAX_EPISODES: usize = 300;
pub const CONTINUE_LIMIT: usize = 6;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShowKind {
    Podcast,
    Book,
    Download,
    /// A track from a music folder: no saved spot, the queue moves on.
    Music,
    /// A YouTube video streamed from the account or search (url `yt:<id>`).
    Youtube,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Show {
    pub id: String,
    pub kind: ShowKind,
    pub title: String,
    pub author: String,
    /// RSS address for podcasts, archive.org identifier for LibriVox books,
    /// a file or folder path for local books (id `local:…`).
    pub feed: String,
    pub artwork: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Episode {
    /// Unique across shows: `<show id>|<guid, file name or video id>`.
    pub id: String,
    pub show_id: String,
    pub show_title: String,
    pub kind: ShowKind,
    pub title: String,
    /// http(s) address, or an absolute path for downloads.
    pub url: String,
    pub artwork: String,
    pub duration_secs: Option<f64>,
    pub published: Option<String>,
    /// Filled from the library when sent to the UI.
    #[serde(default)]
    pub position_secs: f64,
    #[serde(default)]
    pub done: bool,
}

/// YouTube videos longer than this keep their spot like podcasts; shorter
/// ones are songs and clips and play on like music.
pub const LONG_VIDEO_SECS: f64 = 1200.0;

impl Episode {
    /// Whether the spot and "played" are saved (podcasts, books, downloads, long videos).
    pub fn keeps_spot(&self) -> bool {
        match self.kind {
            ShowKind::Music => false,
            ShowKind::Youtube => self.duration_secs.is_some_and(|d| d > LONG_VIDEO_SECS),
            _ => true,
        }
    }

    /// Plays as a track of a queue: prev/next change track, the queue moves on.
    pub fn plays_as_track(&self) -> bool {
        matches!(self.kind, ShowKind::Music | ShowKind::Youtube) && !self.keeps_spot()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Progress {
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub done: bool,
    /// Unix seconds, for "continue listening" order.
    pub updated: u64,
    /// Kept so "continue listening" works without fetching the feed again.
    pub episode: Episode,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub position_secs: f64,
    /// Unix seconds.
    pub created: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Library {
    pub shows: Vec<Show>,
    pub progress: BTreeMap<String, Progress>,
    pub downloads: Vec<Episode>,
    /// By episode id, sorted by position.
    pub bookmarks: BTreeMap<String, Vec<Bookmark>>,
}

/// Bookmarks closer than this to an existing one replace nothing and add nothing.
const BOOKMARK_GAP_SECS: f64 = 2.0;

impl Library {
    /// Subscribes, or unsubscribes if already subscribed. Returns whether it is now in.
    pub fn toggle_show(&mut self, show: Show) -> bool {
        if let Some(i) = self.shows.iter().position(|s| s.id == show.id) {
            self.shows.remove(i);
            false
        } else {
            self.shows.push(show);
            true
        }
    }

    /// Remembers the spot in an episode. Near the end means done, and done
    /// episodes start over next time.
    pub fn record(&mut self, ep: &Episode, position: f64, duration: Option<f64>, now: u64) {
        let duration = duration.or(ep.duration_secs);
        let done = duration.is_some_and(|d| d > 0.0 && position >= d - DONE_MARGIN_SECS);
        let mut episode = ep.clone();
        episode.position_secs = 0.0;
        episode.done = false;
        if episode.duration_secs.is_none() {
            episode.duration_secs = duration;
        }
        self.progress.insert(
            ep.id.clone(),
            Progress {
                position_secs: if done { 0.0 } else { position.max(0.0) },
                duration_secs: duration,
                done,
                updated: now,
                episode,
            },
        );
    }

    pub fn mark_done(&mut self, ep: &Episode, now: u64) {
        let d = ep.duration_secs.unwrap_or(0.0);
        self.record(ep, d, Some(d.max(DONE_MARGIN_SECS)), now);
        if let Some(p) = self.progress.get_mut(&ep.id) {
            p.done = true;
            p.position_secs = 0.0;
        }
    }

    /// Puts saved positions into episodes before they go to the UI.
    pub fn annotate(&self, episodes: &mut [Episode]) {
        for ep in episodes {
            if let Some(p) = self.progress.get(&ep.id) {
                ep.position_secs = p.position_secs;
                ep.done = p.done;
                if ep.duration_secs.is_none() {
                    ep.duration_secs = p.duration_secs;
                }
            }
        }
    }

    pub fn resume_at(&self, ep: &Episode) -> f64 {
        self.progress
            .get(&ep.id)
            .filter(|p| !p.done)
            .map_or(0.0, |p| p.position_secs)
    }

    /// Started and not finished, most recent first.
    pub fn continue_listening(&self) -> Vec<Episode> {
        let mut started: Vec<&Progress> = self
            .progress
            .values()
            .filter(|p| !p.done && p.position_secs >= 5.0)
            .collect();
        started.sort_by_key(|p| std::cmp::Reverse(p.updated));
        started
            .into_iter()
            .take(CONTINUE_LIMIT)
            .map(|p| Episode {
                position_secs: p.position_secs,
                duration_secs: p.duration_secs.or(p.episode.duration_secs),
                ..p.episode.clone()
            })
            .collect()
    }

    pub fn downloads(&self) -> Vec<Episode> {
        let mut list = self.downloads.clone();
        self.annotate(&mut list);
        list
    }

    pub fn add_download(&mut self, ep: Episode) {
        self.downloads.retain(|d| d.id != ep.id);
        self.downloads.insert(0, ep);
    }

    pub fn remove_download(&mut self, id: &str) -> Option<Episode> {
        let i = self.downloads.iter().position(|d| d.id == id)?;
        self.progress.remove(id);
        self.bookmarks.remove(id);
        Some(self.downloads.remove(i))
    }

    /// Adds a bookmark unless one is already there; returns the episode's list.
    pub fn add_bookmark(&mut self, episode_id: &str, position: f64, now: u64) -> Vec<Bookmark> {
        let list = self.bookmarks.entry(episode_id.to_string()).or_default();
        let position = position.max(0.0);
        if !list
            .iter()
            .any(|b| (b.position_secs - position).abs() < BOOKMARK_GAP_SECS)
        {
            list.push(Bookmark {
                position_secs: position,
                created: now,
            });
            list.sort_by(|a, b| a.position_secs.total_cmp(&b.position_secs));
        }
        list.clone()
    }

    pub fn remove_bookmark(&mut self, episode_id: &str, position: f64) -> Vec<Bookmark> {
        let Some(list) = self.bookmarks.get_mut(episode_id) else {
            return Vec::new();
        };
        list.retain(|b| (b.position_secs - position).abs() >= 0.01);
        let out = list.clone();
        if out.is_empty() {
            self.bookmarks.remove(episode_id);
        }
        out
    }

    pub fn bookmarks_of(&self, episode_id: &str) -> Vec<Bookmark> {
        self.bookmarks.get(episode_id).cloned().unwrap_or_default()
    }

    /// Adds podcasts by feed address, skipping feeds that are already in.
    /// Returns how many were added.
    pub fn add_feeds(&mut self, shows: Vec<Show>) -> usize {
        let mut added = 0;
        for show in shows {
            let known = self
                .shows
                .iter()
                .any(|s| s.id == show.id || (s.kind == ShowKind::Podcast && s.feed == show.feed));
            if !known {
                self.shows.push(show);
                added += 1;
            }
        }
        added
    }
}

// ---- search ----

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(radio::USER_AGENT)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItunesShow {
    collection_id: u64,
    #[serde(default)]
    collection_name: String,
    #[serde(default)]
    artist_name: String,
    feed_url: Option<String>,
    #[serde(default)]
    artwork_url100: String,
    #[serde(default)]
    artwork_url600: String,
}

#[derive(Deserialize)]
struct ItunesResults {
    results: Vec<ItunesShow>,
}

pub fn search_podcasts(query: &str) -> anyhow::Result<Vec<Show>> {
    let body = agent()
        .get("https://itunes.apple.com/search")
        .query("media", "podcast")
        .query("entity", "podcast")
        .query("limit", "30")
        .query("term", query)
        .call()?
        .into_body()
        .read_to_string()?;
    Ok(parse_itunes(&body)?)
}

fn parse_itunes(body: &str) -> serde_json::Result<Vec<Show>> {
    let found: ItunesResults = serde_json::from_str(body)?;
    Ok(found
        .results
        .into_iter()
        .filter_map(|r| {
            let feed = r.feed_url.filter(|f| f.starts_with("http"))?;
            Some(Show {
                id: format!("pod:{}", r.collection_id),
                kind: ShowKind::Podcast,
                title: r.collection_name,
                author: r.artist_name,
                feed,
                artwork: if r.artwork_url600.is_empty() {
                    r.artwork_url100
                } else {
                    r.artwork_url600
                },
            })
        })
        .collect())
}

#[derive(Deserialize)]
struct ArchiveSearch {
    response: ArchiveDocs,
}

#[derive(Deserialize)]
struct ArchiveDocs {
    docs: Vec<ArchiveDoc>,
}

#[derive(Deserialize)]
struct ArchiveDoc {
    identifier: String,
    #[serde(default)]
    title: OneOrMany,
    #[serde(default)]
    creator: OneOrMany,
}

/// archive.org gives a string or a list of strings for the same field.
#[derive(Deserialize, Default)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
    #[default]
    None,
}

impl OneOrMany {
    fn joined(&self) -> String {
        match self {
            OneOrMany::One(s) => s.clone(),
            OneOrMany::Many(v) => v.join(", "),
            OneOrMany::None => String::new(),
        }
    }
}

/// Keeps letters, digits and spaces: the query goes into a Lucene expression.
fn plain_words(query: &str) -> String {
    query
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn search_books(query: &str) -> anyhow::Result<Vec<Show>> {
    let words = plain_words(query);
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let q = format!("collection:librivoxaudio AND (title:({words}) OR creator:({words}))");
    let body = agent()
        .get("https://archive.org/advancedsearch.php")
        .query("q", &q)
        .query("fl[]", "identifier")
        .query("fl[]", "title")
        .query("fl[]", "creator")
        .query("sort[]", "downloads desc")
        .query("rows", "30")
        .query("output", "json")
        .call()?
        .into_body()
        .read_to_string()?;
    Ok(parse_archive_search(&body)?)
}

fn parse_archive_search(body: &str) -> serde_json::Result<Vec<Show>> {
    let found: ArchiveSearch = serde_json::from_str(body)?;
    Ok(found
        .response
        .docs
        .into_iter()
        .map(|d| Show {
            id: format!("book:{}", d.identifier),
            kind: ShowKind::Book,
            title: d.title.joined(),
            author: d.creator.joined(),
            artwork: format!("https://archive.org/services/img/{}", d.identifier),
            feed: d.identifier,
        })
        .collect())
}

// ---- episodes ----

pub fn episodes(show: &Show) -> anyhow::Result<Vec<Episode>> {
    match show.kind {
        ShowKind::Podcast => {
            let body = agent()
                .get(&show.feed)
                .call()?
                .into_body()
                .with_config()
                .limit(FEED_LIMIT_BYTES)
                .read_to_string()?;
            Ok(parse_feed(&body, show))
        }
        ShowKind::Book if show.id.starts_with("local:") => crate::local::book_episodes(show),
        ShowKind::Book => {
            let body = agent()
                .get(format!("https://archive.org/metadata/{}", show.feed))
                .call()?
                .into_body()
                .with_config()
                .limit(FEED_LIMIT_BYTES)
                .read_to_string()?;
            Ok(parse_archive_files(&body, show)?)
        }
        ShowKind::Download | ShowKind::Music | ShowKind::Youtube => Ok(Vec::new()),
    }
}

/// "3600", "62:03" or "1:02:03" to seconds.
pub fn parse_duration(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut total = 0.0;
    for part in text.split(':') {
        let v: f64 = part.trim().parse().ok()?;
        total = total * 60.0 + v;
    }
    (total > 0.0).then_some(total)
}

#[derive(Default)]
struct RawItem {
    title: String,
    guid: String,
    url: String,
    duration: String,
    published: String,
    image: String,
}

/// Reads RSS items; broken markup ends the list instead of failing it.
pub fn parse_feed(xml: &str, show: &Show) -> Vec<Episode> {
    let mut reader = Reader::from_str(xml);
    let mut items = Vec::new();
    let mut item: Option<RawItem> = None;
    let mut text = String::new();
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(e) => e,
            Err(e) => {
                log::warn!("feed {}: {e}", show.feed);
                break;
            }
        };
        match event {
            Event::Start(e) => {
                text.clear();
                if e.name().as_ref() == "item" {
                    item = Some(RawItem::default());
                }
            }
            Event::Empty(e) => {
                let Some(it) = item.as_mut() else { continue };
                let attr = |name: &str| {
                    e.try_get_attribute(name).ok().flatten().and_then(|a| {
                        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .ok()
                            .map(|v| v.into_owned())
                    })
                };
                match e.name().as_ref() {
                    "enclosure" => {
                        let audio = attr("type").is_none_or(|t| t.starts_with("audio"));
                        if audio && it.url.is_empty() {
                            it.url = attr("url").unwrap_or_default();
                        }
                    }
                    "itunes:image" => it.image = attr("href").unwrap_or_default(),
                    _ => {}
                }
            }
            Event::Text(t) => text.push_str(&t.xml_content(quick_xml::XmlVersion::Implicit1_0)),
            Event::CData(t) => text.push_str(&t),
            Event::GeneralRef(r) => {
                let name = r.to_string();
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    text.push(c);
                } else {
                    text.push_str(match name.as_str() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Event::End(e) => {
                let Some(it) = item.as_mut() else { continue };
                let value = text.trim().to_string();
                match e.name().as_ref() {
                    "title" => it.title = value,
                    "guid" => it.guid = value,
                    "pubDate" => it.published = value,
                    "itunes:duration" => it.duration = value,
                    "item" => {
                        if let Some(done) = item.take()
                            && !done.url.is_empty()
                        {
                            items.push(done);
                            if items.len() >= MAX_EPISODES {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
                text.clear();
            }
            _ => {}
        }
    }
    items
        .into_iter()
        .map(|it| {
            let key = if it.guid.is_empty() {
                &it.url
            } else {
                &it.guid
            };
            Episode {
                id: format!("{}|{key}", show.id),
                show_id: show.id.clone(),
                show_title: show.title.clone(),
                kind: show.kind,
                title: if it.title.is_empty() {
                    it.url.rsplit('/').next().unwrap_or_default().to_string()
                } else {
                    it.title
                },
                url: it.url,
                artwork: if it.image.is_empty() {
                    show.artwork.clone()
                } else {
                    it.image
                },
                duration_secs: parse_duration(&it.duration),
                published: short_date(&it.published),
                position_secs: 0.0,
                done: false,
            }
        })
        .collect()
}

/// "Tue, 01 Dec 2026 22:43:29 +0000" to "01 Dec 2026".
fn short_date(rfc822: &str) -> Option<String> {
    let s = rfc822.trim();
    if s.is_empty() {
        return None;
    }
    let s = s.split_once(", ").map_or(s, |(_, rest)| rest);
    let parts: Vec<&str> = s.split_whitespace().take(3).collect();
    Some(parts.join(" "))
}

#[derive(Deserialize)]
struct ArchiveMeta {
    #[serde(default)]
    files: Vec<ArchiveFile>,
}

#[derive(Deserialize)]
struct ArchiveFile {
    name: String,
    #[serde(default)]
    format: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    length: Option<String>,
}

/// Chapters of a LibriVox book: the 64 kbps MP3s, in file order.
fn parse_archive_files(body: &str, show: &Show) -> serde_json::Result<Vec<Episode>> {
    let meta: ArchiveMeta = serde_json::from_str(body)?;
    let preferred = ["64Kbps MP3", "VBR MP3", "128Kbps MP3"];
    let Some(format) = preferred
        .iter()
        .find(|f| meta.files.iter().any(|x| x.format == **f))
    else {
        return Ok(Vec::new());
    };
    let mut files: Vec<&ArchiveFile> = meta.files.iter().filter(|f| f.format == *format).collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files
        .into_iter()
        .map(|f| Episode {
            id: format!("{}|{}", show.id, f.name),
            show_id: show.id.clone(),
            show_title: show.title.clone(),
            kind: ShowKind::Book,
            title: f
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| f.name.trim_end_matches(".mp3").to_string()),
            url: format!(
                "https://archive.org/download/{}/{}",
                show.feed,
                encode_path(&f.name)
            ),
            artwork: show.artwork.clone(),
            duration_secs: f.length.as_deref().and_then(parse_duration),
            published: None,
            position_secs: 0.0,
            done: false,
        })
        .collect())
}

/// Percent-encodes a file name for a URL path.
fn encode_path(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---- OPML ----

/// One podcast from an OPML file: its name there and its feed address.
#[derive(Debug, PartialEq)]
pub struct OpmlFeed {
    pub title: String,
    pub feed: String,
}

/// Every `<outline>` with an `xmlUrl`, at any depth (some apps group them).
pub fn parse_opml(xml: &str) -> Vec<OpmlFeed> {
    let mut reader = Reader::from_str(xml);
    let mut out: Vec<OpmlFeed> = Vec::new();
    loop {
        let e = match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => e,
            Ok(_) => continue,
        };
        if e.name().as_ref() != "outline" {
            continue;
        }
        let attr = |name: &str| {
            e.try_get_attribute(name).ok().flatten().and_then(|a| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.trim().to_string())
            })
        };
        let Some(feed) = attr("xmlUrl").filter(|u| u.starts_with("http")) else {
            continue;
        };
        if out.iter().any(|f| f.feed == feed) {
            continue;
        }
        let title = attr("text")
            .filter(|t| !t.is_empty())
            .or_else(|| attr("title"))
            .unwrap_or_else(|| feed.clone());
        out.push(OpmlFeed { title, feed });
    }
    out
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// OPML 2.0 with the subscribed podcasts, for other podcast apps.
pub fn to_opml(shows: &[Show]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  <head><title>Tapedeck podcasts</title></head>\n  <body>\n",
    );
    for s in shows.iter().filter(|s| s.kind == ShowKind::Podcast) {
        out.push_str(&format!(
            "    <outline type=\"rss\" text=\"{t}\" title=\"{t}\" xmlUrl=\"{u}\" />\n",
            t = xml_escape(&s.title),
            u = xml_escape(&s.feed)
        ));
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

/// Show title, author and cover from the top of a feed (before the first item).
pub fn parse_channel(xml: &str) -> (String, String, String) {
    let mut reader = Reader::from_str(xml);
    let (mut title, mut author, mut image) = (String::new(), String::new(), String::new());
    let mut path: Vec<String> = Vec::new();
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_string();
                if name == "item" {
                    break;
                }
                path.push(name);
                text.clear();
            }
            Ok(Event::Empty(e)) => {
                if e.name().as_ref() == "itunes:image" && image.is_empty() {
                    image = e
                        .try_get_attribute("href")
                        .ok()
                        .flatten()
                        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok())
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                }
            }
            Ok(Event::Text(t)) => text.push_str(&t.xml_content(quick_xml::XmlVersion::Implicit1_0)),
            Ok(Event::CData(t)) => text.push_str(&t),
            Ok(Event::End(_)) => {
                let name = path.pop().unwrap_or_default();
                let parent = path.last().map(String::as_str);
                let value = text.trim().to_string();
                match (parent, name.as_str()) {
                    (Some("channel"), "title") if title.is_empty() => title = value,
                    (Some("channel"), "itunes:author") if author.is_empty() => author = value,
                    (Some("image"), "url") if image.is_empty() => image = value,
                    _ => {}
                }
                text.clear();
            }
            Ok(_) => {}
        }
    }
    (title, author, image)
}

/// A podcast known only by its feed (from OPML): id `pod:feed:<hash>`.
/// The feed is read for its title and cover; if that fails, the OPML name stays.
pub fn feed_show(f: &OpmlFeed) -> Show {
    let mut show = Show {
        id: format!("pod:feed:{}", crate::local::short_hash(&f.feed)),
        kind: ShowKind::Podcast,
        title: f.title.clone(),
        author: String::new(),
        feed: f.feed.clone(),
        artwork: String::new(),
    };
    let body = agent().get(&f.feed).call().and_then(|r| {
        r.into_body()
            .with_config()
            .limit(FEED_LIMIT_BYTES)
            .read_to_string()
    });
    match body {
        Ok(xml) => {
            let (title, author, image) = parse_channel(&xml);
            if !title.is_empty() {
                show.title = title;
            }
            show.author = author;
            show.artwork = image;
        }
        Err(e) => log::warn!("feed {}: {e}", f.feed),
    }
    show
}

#[cfg(test)]
mod tests {
    use super::*;

    fn podcast() -> Show {
        Show {
            id: "pod:1".into(),
            kind: ShowKind::Podcast,
            title: "Show".into(),
            author: "A".into(),
            feed: "https://example.com/feed".into(),
            artwork: "https://example.com/a.jpg".into(),
        }
    }

    const FEED: &str = r#"<?xml version="1.0"?>
<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel>
<title>Show</title>
<item>
  <title>Ep &amp; two &#8211; ok</title>
  <guid isPermaLink="false">g2</guid>
  <pubDate>Tue, 01 Dec 2026 22:43:29 +0000</pubDate>
  <itunes:duration>1:02:03</itunes:duration>
  <enclosure url="https://cdn.example.com/2.mp3?a=1&amp;b=2" type="audio/mpeg" length="1"/>
  <itunes:image href="https://example.com/2.jpg"/>
</item>
<item>
  <title><![CDATA[Ep <one>]]></title>
  <enclosure url="https://cdn.example.com/1.mp3" type="audio/mpeg"/>
  <itunes:duration>754</itunes:duration>
</item>
<item><title>Video only</title><enclosure url="https://x/v.mp4" type="video/mp4"/></item>
</channel></rss>"#;

    #[test]
    fn feed_items_become_episodes() {
        let eps = parse_feed(FEED, &podcast());
        assert_eq!(eps.len(), 2);
        assert_eq!(eps[0].title, "Ep & two \u{2013} ok");
        assert_eq!(eps[0].id, "pod:1|g2");
        assert_eq!(eps[0].url, "https://cdn.example.com/2.mp3?a=1&b=2");
        assert_eq!(eps[0].duration_secs, Some(3723.0));
        assert_eq!(eps[0].published.as_deref(), Some("01 Dec 2026"));
        assert_eq!(eps[0].artwork, "https://example.com/2.jpg");
        assert_eq!(eps[1].title, "Ep <one>");
        assert_eq!(eps[1].id, "pod:1|https://cdn.example.com/1.mp3");
        assert_eq!(eps[1].artwork, "https://example.com/a.jpg");
        assert_eq!(eps[1].duration_secs, Some(754.0));
    }

    #[test]
    fn broken_feed_keeps_what_was_read() {
        let cut = &FEED[..FEED.find("<item><title>Video").unwrap()];
        let broken = format!("{cut}<item><title>x</wrong>");
        assert_eq!(parse_feed(&broken, &podcast()).len(), 2);
        assert!(parse_feed("not xml at all", &podcast()).is_empty());
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("3600"), Some(3600.0));
        assert_eq!(parse_duration("62:03"), Some(3723.0));
        assert_eq!(parse_duration("1:02:03"), Some(3723.0));
        assert_eq!(parse_duration("3906.5"), Some(3906.5));
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("soon"), None);
    }

    #[test]
    fn itunes_results_without_feed_are_dropped() {
        let body = r#"{"results":[
            {"collectionId":5,"collectionName":"A","artistName":"B","feedUrl":"https://f/a","artworkUrl100":"s","artworkUrl600":"l"},
            {"collectionId":6,"collectionName":"No feed"}]}"#;
        let shows = parse_itunes(body).unwrap();
        assert_eq!(shows.len(), 1);
        assert_eq!(shows[0].id, "pod:5");
        assert_eq!(shows[0].artwork, "l");
    }

    #[test]
    fn archive_search_and_chapters() {
        let body = r#"{"response":{"docs":[
            {"identifier":"holmes","title":"Adventures","creator":["Doyle","X"]},
            {"identifier":"bare"}]}}"#;
        let shows = parse_archive_search(body).unwrap();
        assert_eq!(shows[0].author, "Doyle, X");
        assert_eq!(shows[1].title, "");
        let book = &shows[0];
        let files = r#"{"files":[
            {"name":"b 02_64kb.mp3","format":"64Kbps MP3","title":"02 - Two","length":"59:06"},
            {"name":"a_01_64kb.mp3","format":"64Kbps MP3","title":"","length":"3906.12"},
            {"name":"a_01.mp3","format":"VBR MP3"},
            {"name":"cover.jpg","format":"JPEG"}]}"#;
        let eps = parse_archive_files(files, book).unwrap();
        assert_eq!(eps.len(), 2);
        assert_eq!(eps[0].title, "a_01_64kb");
        assert_eq!(eps[0].duration_secs, Some(3906.12));
        assert_eq!(
            eps[1].url,
            "https://archive.org/download/holmes/b%2002_64kb.mp3"
        );
        assert_eq!(eps[1].duration_secs, Some(3546.0));
    }

    #[test]
    fn query_is_reduced_to_words() {
        assert_eq!(plain_words("  sherlock) OR (x:*  "), "sherlock OR x");
        assert_eq!(plain_words("Война и мир"), "Война и мир");
    }

    fn ep(id: &str, dur: Option<f64>) -> Episode {
        Episode {
            id: id.into(),
            show_id: "pod:1".into(),
            show_title: "Show".into(),
            kind: ShowKind::Podcast,
            title: id.into(),
            url: format!("https://x/{id}.mp3"),
            artwork: String::new(),
            duration_secs: dur,
            published: None,
            position_secs: 0.0,
            done: false,
        }
    }

    fn kind_ep(kind: ShowKind, dur: Option<f64>) -> Episode {
        Episode {
            kind,
            ..ep("x", dur)
        }
    }

    #[test]
    fn short_youtube_is_a_track() {
        let e = kind_ep(ShowKind::Youtube, Some(900.0));
        assert!(!e.keeps_spot());
        assert!(e.plays_as_track());
    }

    #[test]
    fn long_youtube_keeps_spot() {
        let e = kind_ep(ShowKind::Youtube, Some(1500.0));
        assert!(e.keeps_spot());
        assert!(!e.plays_as_track());
        // The line itself: exactly 20 minutes is still a track.
        assert!(!kind_ep(ShowKind::Youtube, Some(1200.0)).keeps_spot());
    }

    #[test]
    fn unknown_duration_youtube_is_a_track() {
        assert!(kind_ep(ShowKind::Youtube, None).plays_as_track());
    }

    #[test]
    fn music_never_keeps_spot() {
        let e = kind_ep(ShowKind::Music, Some(5000.0));
        assert!(!e.keeps_spot());
        assert!(e.plays_as_track());
        let p = kind_ep(ShowKind::Podcast, Some(60.0));
        assert!(p.keeps_spot());
        assert!(!p.plays_as_track());
    }

    #[test]
    fn progress_resume_done_and_continue_order() {
        let mut lib = Library::default();
        let a = ep("a", Some(1000.0));
        let b = ep("b", None);
        lib.record(&a, 300.0, None, 10);
        lib.record(&b, 50.0, Some(600.0), 20);
        assert_eq!(lib.resume_at(&a), 300.0);
        let cont = lib.continue_listening();
        assert_eq!(
            cont.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(cont[0].duration_secs, Some(600.0));

        // Close to the end: done, and the next play starts over.
        lib.record(&a, 990.0, None, 30);
        assert!(lib.progress["a"].done);
        assert_eq!(lib.resume_at(&a), 0.0);
        assert_eq!(lib.continue_listening().len(), 1);

        let mut list = vec![ep("a", Some(1000.0)), ep("b", None), ep("c", None)];
        lib.annotate(&mut list);
        assert!(list[0].done);
        assert_eq!(list[1].position_secs, 50.0);
        assert_eq!(list[1].duration_secs, Some(600.0));
        assert_eq!(list[2].position_secs, 0.0);
    }

    #[test]
    fn subscriptions_and_downloads() {
        let mut lib = Library::default();
        assert!(lib.toggle_show(podcast()));
        assert!(!lib.toggle_show(podcast()));
        assert!(lib.shows.is_empty());

        lib.add_download(ep("d1", None));
        lib.add_download(ep("d2", None));
        lib.add_download(ep("d1", None));
        assert_eq!(
            lib.downloads
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["d1", "d2"]
        );
        lib.record(&ep("d1", None), 40.0, None, 1);
        assert_eq!(lib.downloads()[0].position_secs, 40.0);
        assert!(lib.remove_download("d1").is_some());
        assert!(!lib.progress.contains_key("d1"));
        assert!(lib.remove_download("nope").is_none());
    }

    #[test]
    fn mark_done_resets_position() {
        let mut lib = Library::default();
        let a = ep("a", Some(100.0));
        lib.record(&a, 40.0, None, 1);
        lib.mark_done(&a, 2);
        assert!(lib.progress["a"].done);
        assert_eq!(lib.resume_at(&a), 0.0);
    }
    #[test]
    fn opml_import_and_export() {
        let xml = r#"<?xml version="1.0"?>
<opml version="1.0"><head><title>x</title></head><body>
  <outline text="Group">
    <outline type="rss" text="Show &amp; Tell" xmlUrl="https://a.example/feed.xml"/>
    <outline type="rss" title="Only title" xmlUrl="https://b.example/rss"></outline>
  </outline>
  <outline type="rss" text="Dup" xmlUrl="https://a.example/feed.xml"/>
  <outline text="No feed"/>
</body></opml>"#;
        let feeds = parse_opml(xml);
        assert_eq!(
            feeds,
            vec![
                OpmlFeed {
                    title: "Show & Tell".into(),
                    feed: "https://a.example/feed.xml".into()
                },
                OpmlFeed {
                    title: "Only title".into(),
                    feed: "https://b.example/rss".into()
                },
            ]
        );
        let shows = vec![
            Show {
                title: "A <&> \"B\"".into(),
                ..podcast()
            },
            Show {
                kind: ShowKind::Book,
                ..podcast()
            },
        ];
        let out = to_opml(&shows);
        let back = parse_opml(&out);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].title, "A <&> \"B\"");
        assert_eq!(back[0].feed, podcast().feed);
    }

    #[test]
    fn channel_info_ignores_items() {
        let xml = r#"<rss><channel><title>Chan</title><itunes:author>Me</itunes:author>
<image><title>img title</title><url>https://x/i.jpg</url></image>
<item><title>Ep</title><itunes:author>Guest</itunes:author></item></channel></rss>"#;
        assert_eq!(
            parse_channel(xml),
            ("Chan".into(), "Me".into(), "https://x/i.jpg".into())
        );
    }

    #[test]
    fn bookmarks_sorted_and_deduplicated() {
        let mut lib = Library::default();
        lib.add_bookmark("e", 100.0, 1);
        lib.add_bookmark("e", 10.0, 2);
        let list = lib.add_bookmark("e", 101.0, 3);
        let at: Vec<f64> = list.iter().map(|b| b.position_secs).collect();
        assert_eq!(at, vec![10.0, 100.0]);
        assert_eq!(lib.remove_bookmark("e", 10.0).len(), 1);
        assert!(lib.remove_bookmark("e", 100.0).is_empty());
        assert!(!lib.bookmarks.contains_key("e"));
    }

    #[test]
    fn feeds_are_added_once() {
        let mut lib = Library::default();
        lib.toggle_show(podcast());
        let same_feed = Show {
            id: "pod:feed:1".into(),
            ..podcast()
        };
        let other = Show {
            id: "pod:feed:2".into(),
            feed: "https://other/rss".into(),
            ..podcast()
        };
        assert_eq!(lib.add_feeds(vec![same_feed, other.clone(), other]), 1);
        assert_eq!(lib.shows.len(), 2);
    }
}

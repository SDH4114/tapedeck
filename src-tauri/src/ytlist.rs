//! The YouTube account and search: lists read with yt-dlp (`--flat-playlist`,
//! one JSON line per entry), signed in with a browser's cookies.
//!
//! A video becomes an `Episode` with url `yt:<id>`; the player resolves that
//! to an audio address only when it starts (those addresses expire).

use crate::shelf::{Episode, ShowKind};
use crate::youtube::{Tools, is_video_id};
use serde::{Deserialize, Serialize};
use std::io::Read;

pub const PAGE: u32 = 100;
/// Search pages are shorter: YouTube sends about 20 results a request, so 100
/// take five requests in a row (over 4 s against 1.6 s).
pub const SEARCH_PAGE: u32 = 25;
/// Mixes sit thinly among the videos of the home page (2 in the first 100,
/// a dozen in 300), which is read in about 8 s.
const HOME_DEPTH: u32 = 300;
pub const NOT_SIGNED_IN: &str = "Не вошёл в YouTube в браузере";
const TEMPLATE: &str = "%(.{id,title,duration,channel,channel_id,uploader,playlist_channel,live_status,availability,url,ie_key})j";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Source {
    Liked,
    LikedMusic,
    WatchLater,
    Playlists,
    /// The mixes YouTube offers on the home page.
    Mixes,
    Subscriptions,
    /// A playlist, or a mix (`RD…`).
    Playlist(String),
    Channel(String),
    Search(String),
}

/// The video a mix was made from: `RD<video>`, `RDMM<video>` (My Mix),
/// `RDAMVM<video>`, `RDGMEM…VM<video>`. Other `RD…` lists are plain playlists.
fn mix_seed(list_id: &str) -> Option<&str> {
    let rest = list_id.strip_prefix("RD")?;
    let (head, seed) = rest.split_at_checked(rest.len().checked_sub(11)?)?;
    let known = head.is_empty() || head == "MM" || head.ends_with("VM");
    (known && is_video_id(seed)).then_some(seed)
}

impl Source {
    /// What yt-dlp is given. Search asks for results up to the page's end.
    pub fn url(&self, page: u32) -> String {
        let playlist = |id: &str| format!("https://www.youtube.com/playlist?list={id}");
        match self {
            Source::Liked => playlist("LL"),
            Source::LikedMusic => playlist("LM"),
            Source::WatchLater => playlist("WL"),
            Source::Playlists => "https://www.youtube.com/feed/playlists".into(),
            Source::Subscriptions => "https://www.youtube.com/feed/channels".into(),
            Source::Mixes => "https://www.youtube.com/".into(),
            // A mix has no page of its own ("unviewable"), only the panel beside its video.
            Source::Playlist(id) => match mix_seed(id) {
                Some(v) => format!("https://www.youtube.com/watch?v={v}&list={id}"),
                None => playlist(id),
            },
            Source::Channel(id) => format!("https://www.youtube.com/channel/{id}/videos"),
            Source::Search(q) => format!("ytsearch{}:{}", (page + 1) * SEARCH_PAGE, q.trim()),
        }
    }

    pub fn page_size(&self) -> u32 {
        match self {
            Source::Search(_) => SEARCH_PAGE,
            Source::Mixes => HOME_DEPTH,
            _ => PAGE,
        }
    }

    /// Search and channels are public: without cookies they come about 1.2 s
    /// sooner. A playlist may be the user's private one.
    pub fn needs_account(&self) -> bool {
        !matches!(self, Source::Search(_) | Source::Channel(_))
    }

    /// YouTube makes a mix anew on every read.
    pub fn is_mix(&self) -> bool {
        matches!(self, Source::Playlist(id) if mix_seed(id).is_some())
    }

    /// Part of the show id of its videos: `yt:<key>`.
    pub fn key(&self) -> String {
        match self {
            Source::Liked => "liked".into(),
            Source::LikedMusic => "liked_music".into(),
            Source::WatchLater => "watch_later".into(),
            Source::Playlists => "playlists".into(),
            Source::Mixes => "mixes".into(),
            Source::Subscriptions => "subscriptions".into(),
            Source::Playlist(id) => format!("pl:{id}"),
            Source::Channel(id) => format!("ch:{id}"),
            Source::Search(_) => "search".into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Item {
    Video {
        episode: Episode,
        /// Live or upcoming: HLS only, which the player can't play.
        live: bool,
    },
    Folder {
        source: Source,
        title: String,
        subtitle: String,
        /// Missing in lists cached by 1.2.0.
        #[serde(default)]
        artwork: String,
    },
}

pub struct Page {
    pub items: Vec<Item>,
    /// The page was full, so there may be another.
    pub more: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Entry {
    id: String,
    title: String,
    duration: Option<f64>,
    channel: Option<String>,
    channel_id: Option<String>,
    uploader: Option<String>,
    /// The channel whose page is listed (channel entries carry no channel of their own).
    playlist_channel: Option<String>,
    live_status: Option<String>,
    availability: Option<String>,
    url: Option<String>,
    ie_key: Option<String>,
}

pub fn thumbnail(video_id: &str) -> String {
    format!("https://i.ytimg.com/vi/{video_id}/mqdefault.jpg")
}

/// One line of yt-dlp output to an item; `None` for what can't be listened to
/// (private or deleted videos) and for the built-in lists that have their own keys.
pub fn parse_line(line: &str, source: &Source) -> Option<Item> {
    let e: Entry = serde_json::from_str(line.trim()).ok()?;
    if e.id.is_empty() {
        return None;
    }
    match source {
        Source::Playlists => {
            // Liked and Watch later have their own keys in the account view.
            if matches!(e.id.as_str(), "LL" | "WL" | "LM") {
                return None;
            }
            Some(Item::Folder {
                source: Source::Playlist(e.id),
                title: e.title,
                subtitle: e.channel.or(e.uploader).unwrap_or_default(),
                artwork: String::new(),
            })
        }
        Source::Mixes => {
            let artwork = thumbnail(mix_seed(&e.id)?);
            Some(Item::Folder {
                title: e.title.strip_prefix("Mix - ").unwrap_or(&e.title).into(),
                source: Source::Playlist(e.id),
                subtitle: String::new(),
                artwork,
            })
        }
        Source::Subscriptions => Some(Item::Folder {
            source: Source::Channel(e.channel_id.unwrap_or(e.id)),
            title: e.title,
            subtitle: String::new(),
            artwork: String::new(),
        }),
        _ => {
            let hidden = matches!(e.title.as_str(), "[Private video]" | "[Deleted video]")
                || matches!(
                    e.availability.as_deref(),
                    Some("private" | "premium_only" | "subscriber_only")
                );
            // Only videos: a channel page can also list playlists or shorts tabs.
            if hidden || e.ie_key.as_deref().is_some_and(|k| k != "Youtube") {
                return None;
            }
            let live = matches!(
                e.live_status.as_deref(),
                Some("is_live" | "is_upcoming" | "post_live")
            );
            let channel = e
                .channel
                .or(e.uploader)
                .or(e.playlist_channel)
                .unwrap_or_else(|| "YouTube".into());
            Some(Item::Video {
                episode: Episode {
                    id: format!("yt|{}", e.id),
                    show_id: format!("yt:{}", source.key()),
                    show_title: channel,
                    kind: ShowKind::Youtube,
                    title: e.title,
                    url: format!("yt:{}", e.id),
                    artwork: thumbnail(&e.id),
                    duration_secs: e.duration.filter(|d| *d > 0.0),
                    published: None,
                    position_secs: 0.0,
                    done: false,
                },
                live,
            })
        }
    }
}

/// What to tell the user from yt-dlp's error output.
pub fn classify_error(stderr: &str) -> String {
    let last = stderr
        .lines()
        .rev()
        .find(|l| l.contains("ERROR"))
        .map(str::trim);
    let Some(last) = last else {
        return "yt-dlp завершился с ошибкой".into();
    };
    let own_list = ["] LL:", "] WL:", "] LM:"].iter().any(|k| last.contains(k));
    if (last.contains("Sign in") && !last.contains("confirm your age"))
        || last.contains("cookies")
        || (own_list && last.contains("does not exist"))
    {
        return NOT_SIGNED_IN.into();
    }
    last.to_string()
}

/// yt-dlp's output to a page. Private and deleted videos are left out of the
/// items but count towards a full page.
fn parse_page(text: &str, source: &Source) -> Page {
    let mut items: Vec<Item> = text.lines().filter_map(|l| parse_line(l, source)).collect();
    if *source == Source::Mixes {
        // The personal "My Mix" first.
        items.sort_by_key(|i| {
            !matches!(i, Item::Folder { source: Source::Playlist(id), .. } if id.starts_with("RDMM"))
        });
    }
    Page {
        items,
        // The home page has no end and is shuffled on every read.
        more: *source != Source::Mixes
            && text.lines().filter(|l| l.starts_with('{')).count() >= source.page_size() as usize,
    }
}

/// One page (0-based) of a list. Public lists are read without cookies first,
/// and with them only if YouTube refuses (it sometimes asks to sign in).
pub fn list(
    tools: &Tools,
    cookies: Option<&str>,
    source: &Source,
    page: u32,
) -> anyhow::Result<Page> {
    if !source.needs_account() {
        match list_with(tools, None, source, page) {
            Err(e) if cookies.is_some() => log::info!("without cookies: {e}"),
            done => return done,
        }
    }
    list_with(tools, cookies, source, page)
}

fn list_with(
    tools: &Tools,
    cookies: Option<&str>,
    source: &Source,
    page: u32,
) -> anyhow::Result<Page> {
    let size = source.page_size();
    let first = page * size + 1;
    let mut cmd = tools.command()?;
    cmd.args([
        "--flat-playlist",
        "--no-warnings",
        "--ignore-no-formats-error",
    ])
    .arg("--playlist-items")
    .arg(format!("{first}-{}", first + size - 1))
    .args(["--print", TEMPLATE]);
    if let Some(c) = cookies {
        cmd.arg("--cookies-from-browser").arg(c);
    }
    let out = cmd
        .arg("--")
        .arg(source.url(page))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let output = out.wait_with_output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let got = parse_page(&text, source);
    // Past the last page yt-dlp may still exit with an error: what was read counts.
    if !output.status.success() && got.items.is_empty() {
        let mut err = String::new();
        let _ = (&output.stderr[..]).read_to_string(&mut err);
        anyhow::bail!(classify_error(&err));
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &str = r#"{"id": "S6u1rBtHiUU", "title": "A talk", "duration": 3725, "channel": "Some Channel", "channel_id": "UC123", "url": "https://www.youtube.com/watch?v=S6u1rBtHiUU", "ie_key": "Youtube", "_type": "url"}"#;

    fn video(item: Option<Item>) -> (Episode, bool) {
        match item {
            Some(Item::Video { episode, live }) => (episode, live),
            other => panic!("not a video: {other:?}"),
        }
    }

    #[test]
    fn video_line_becomes_episode() {
        let (ep, live) = video(parse_line(VIDEO, &Source::WatchLater));
        assert!(!live);
        assert_eq!(ep.id, "yt|S6u1rBtHiUU");
        assert_eq!(ep.url, "yt:S6u1rBtHiUU");
        assert_eq!(ep.show_id, "yt:watch_later");
        assert_eq!(ep.show_title, "Some Channel");
        assert_eq!(ep.kind, ShowKind::Youtube);
        assert_eq!(ep.title, "A talk");
        assert_eq!(ep.duration_secs, Some(3725.0));
        assert_eq!(
            ep.artwork,
            "https://i.ytimg.com/vi/S6u1rBtHiUU/mqdefault.jpg"
        );
    }

    #[test]
    fn hidden_videos_still_fill_a_page() {
        let hidden = r#"{"id": "abcdefghijk", "title": "[Private video]", "ie_key": "Youtube"}"#;
        let search = Source::Search("x".into());
        let text = format!("{}{hidden}\n", format!("{VIDEO}\n").repeat(24));
        let page = parse_page(&text, &search);
        assert_eq!(page.items.len(), 24);
        assert!(page.more);
        assert!(!parse_page(&text, &Source::Liked).more);
    }

    #[test]
    fn only_public_lists_go_without_cookies() {
        assert!(!Source::Search("x".into()).needs_account());
        assert!(!Source::Channel("UC1".into()).needs_account());
        assert!(Source::Liked.needs_account());
        assert!(Source::Playlist("PL1".into()).needs_account());
    }

    #[test]
    fn missing_duration_is_none() {
        let line = r#"{"id": "abcdefghijk", "title": "x", "uploader": "Up", "ie_key": "Youtube"}"#;
        let (ep, _) = video(parse_line(line, &Source::Search("x".into())));
        assert_eq!(ep.duration_secs, None);
        assert_eq!(ep.show_title, "Up");
    }

    #[test]
    fn channel_videos_take_the_channel_name() {
        let line = r#"{"id": "abcdefghijk", "title": "x", "playlist_channel": "Lofi Girl", "ie_key": "Youtube"}"#;
        let (ep, _) = video(parse_line(line, &Source::Channel("UC1".into())));
        assert_eq!(ep.show_title, "Lofi Girl");
    }

    #[test]
    fn live_video_marked_unplayable() {
        for status in ["is_live", "is_upcoming", "post_live"] {
            let line = format!(
                r#"{{"id": "abcdefghijk", "title": "radio", "live_status": "{status}", "ie_key": "Youtube"}}"#
            );
            assert!(video(parse_line(&line, &Source::Liked)).1, "{status}");
        }
        let done = r#"{"id": "abcdefghijk", "title": "old", "live_status": "was_live", "ie_key": "Youtube"}"#;
        assert!(!video(parse_line(done, &Source::Liked)).1);
    }

    #[test]
    fn private_and_deleted_entries_are_dropped() {
        for line in [
            r#"{"id": "abcdefghijk", "title": "[Private video]", "ie_key": "Youtube"}"#,
            r#"{"id": "abcdefghijk", "title": "[Deleted video]", "ie_key": "Youtube"}"#,
            r#"{"id": "abcdefghijk", "title": "x", "availability": "private", "ie_key": "Youtube"}"#,
            r#"{"id": "", "title": "x", "ie_key": "Youtube"}"#,
            "not json",
        ] {
            assert_eq!(parse_line(line, &Source::Liked), None, "{line}");
        }
    }

    #[test]
    fn playlist_line_becomes_folder() {
        let line = r#"{"id": "PLxyz", "title": "Night mix", "channel": "Me", "url": "https://www.youtube.com/playlist?list=PLxyz", "ie_key": "YoutubeTab", "_type": "url"}"#;
        assert_eq!(
            parse_line(line, &Source::Playlists),
            Some(Item::Folder {
                source: Source::Playlist("PLxyz".into()),
                title: "Night mix".into(),
                subtitle: "Me".into(),
                artwork: String::new(),
            })
        );
        for own in ["LL", "WL"] {
            let line = format!(
                r#"{{"id": "{own}", "title": "x", "url": "https://www.youtube.com/playlist?list={own}", "ie_key": "YoutubeTab"}}"#
            );
            assert_eq!(parse_line(&line, &Source::Playlists), None);
        }
    }

    #[test]
    fn home_page_gives_only_mixes_my_mix_first() {
        let text = format!(
            "{VIDEO}\n{}\n{}\n{}\n",
            r#"{"id": "RD2c_dTbAMYLU", "title": "Mix - A song", "ie_key": "YoutubeTab"}"#,
            r#"{"id": "PLxyz", "title": "A playlist", "ie_key": "YoutubeTab"}"#,
            r#"{"id": "RDMMJRH_29Y2xzU", "title": "My Mix", "ie_key": "YoutubeTab"}"#,
        );
        let folder = |id: &str, title: &str, video: &str| Item::Folder {
            source: Source::Playlist(id.into()),
            title: title.into(),
            subtitle: String::new(),
            artwork: thumbnail(video),
        };
        let page = parse_page(&text, &Source::Mixes);
        assert_eq!(
            page.items,
            [
                folder("RDMMJRH_29Y2xzU", "My Mix", "JRH_29Y2xzU"),
                folder("RD2c_dTbAMYLU", "A song", "2c_dTbAMYLU"),
            ]
        );
        assert!(!parse_page(&text.repeat(100), &Source::Mixes).more);
    }

    #[test]
    fn mixes_open_beside_their_video() {
        for (id, video) in [
            ("RD2c_dTbAMYLU", "2c_dTbAMYLU"),
            ("RDMM2c_dTbAMYLU", "2c_dTbAMYLU"),
            ("RDAMVM2c_dTbAMYLU", "2c_dTbAMYLU"),
            ("RDGMEMCMFH2exzjBeE_zAHHJOdxgVMTUL680IyBSc", "TUL680IyBSc"),
        ] {
            let mix = Source::Playlist(id.into());
            assert!(mix.is_mix(), "{id}");
            assert_eq!(
                mix.url(0),
                format!("https://www.youtube.com/watch?v={video}&list={id}")
            );
        }
        for id in [
            "PLx",
            "RD",
            "RDшшшшшшш",
            "RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs",
        ] {
            let list = Source::Playlist(id.into());
            assert!(!list.is_mix(), "{id}");
            assert!(list.url(0).contains("/playlist?list="), "{id}");
        }
    }

    #[test]
    fn channel_line_becomes_folder() {
        let line = r#"{"id": "UCabc", "title": "A Channel", "channel": "A Channel", "channel_id": "UCabc", "url": "https://www.youtube.com/channel/UCabc", "ie_key": "YoutubeTab", "_type": "url"}"#;
        assert_eq!(
            parse_line(line, &Source::Subscriptions),
            Some(Item::Folder {
                source: Source::Channel("UCabc".into()),
                title: "A Channel".into(),
                subtitle: String::new(),
                artwork: String::new(),
            })
        );
    }

    #[test]
    fn source_urls() {
        assert_eq!(
            Source::Liked.url(0),
            "https://www.youtube.com/playlist?list=LL"
        );
        assert_eq!(
            Source::LikedMusic.url(0),
            "https://www.youtube.com/playlist?list=LM"
        );
        assert_eq!(
            Source::WatchLater.url(0),
            "https://www.youtube.com/playlist?list=WL"
        );
        assert_eq!(
            Source::Playlists.url(0),
            "https://www.youtube.com/feed/playlists"
        );
        assert_eq!(
            Source::Subscriptions.url(0),
            "https://www.youtube.com/feed/channels"
        );
        assert_eq!(
            Source::Channel("UCabc".into()).url(0),
            "https://www.youtube.com/channel/UCabc/videos"
        );
        assert_eq!(
            Source::Playlist("PLx".into()).url(0),
            "https://www.youtube.com/playlist?list=PLx"
        );
    }

    #[test]
    fn search_url_has_page_end() {
        assert_eq!(Source::Search("lo fi".into()).url(0), "ytsearch25:lo fi");
        assert_eq!(Source::Search("lo fi".into()).url(1), "ytsearch50:lo fi");
        assert_eq!(Source::Search("q".into()).key(), "search");
        assert_eq!(Source::Playlist("PLx".into()).key(), "pl:PLx");
        assert_eq!(Source::Channel("UCa".into()).key(), "ch:UCa");
    }

    #[test]
    fn source_json_for_the_ui() {
        let s: Source = serde_json::from_str(r#"{"kind":"playlist","id":"PLx"}"#).unwrap();
        assert_eq!(s, Source::Playlist("PLx".into()));
        let s: Source = serde_json::from_str(r#"{"kind":"liked_music"}"#).unwrap();
        assert_eq!(s, Source::LikedMusic);
    }

    #[test]
    fn errors_are_classified() {
        let signin = "WARNING: x\nERROR: [youtube:tab] LL: Sign in to confirm you're not a bot. Use --cookies-from-browser";
        assert_eq!(classify_error(signin), NOT_SIGNED_IN);
        let db = "ERROR: could not find firefox cookies database in /x";
        assert_eq!(classify_error(db), NOT_SIGNED_IN);
        let private = "ERROR: [youtube:tab] WL: The playlist does not exist.";
        assert_eq!(classify_error(private), NOT_SIGNED_IN);
        let other = "WARNING: a\nERROR: [youtube] x: Video unavailable\n";
        assert_eq!(
            classify_error(other),
            "ERROR: [youtube] x: Video unavailable"
        );
        assert_eq!(classify_error(""), "yt-dlp завершился с ошибкой");
        // An account is signed in, but the video itself needs an age check.
        let age =
            "ERROR: [youtube] x: Sign in to confirm your age. This video may be inappropriate";
        assert_eq!(
            classify_error(age),
            "ERROR: [youtube] x: Sign in to confirm your age. This video may be inappropriate"
        );
    }
}

//! Radio Browser client (https://api.radio-browser.info): free, keyless catalog.
//! Moods are tag searches; only streams we can decode are kept.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Read;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("tapedeck/", env!("CARGO_PKG_VERSION"));

const SERVERS: &[&str] = &[
    "https://all.api.radio-browser.info",
    "https://de1.api.radio-browser.info",
    "https://de2.api.radio-browser.info",
    "https://fi1.api.radio-browser.info",
];

/// Codecs rodio/symphonia decode. AAC+ (HE-AAC) is left out: symphonia only does AAC-LC.
const PLAYABLE_CODECS: &[&str] = &["MP3", "AAC", "OGG", "FLAC"];

/// Below this the "lofi" tag usually means low quality (talk radio), not the genre.
/// 0 means the station did not report a bitrate, so it stays.
const MIN_BITRATE: u32 = 64;

#[derive(Serialize, Clone, Debug)]
pub struct Mood {
    pub id: &'static str,
    pub label: &'static str,
    pub tag: &'static str,
}

pub const MOODS: &[Mood] = &[
    Mood {
        id: "lofi",
        label: "Lo-fi",
        tag: "lofi",
    },
    Mood {
        id: "jazz",
        label: "Джаз",
        tag: "jazz",
    },
    Mood {
        id: "ambient",
        label: "Эмбиент",
        tag: "ambient",
    },
    Mood {
        id: "chillout",
        label: "Чилаут",
        tag: "chillout",
    },
    Mood {
        id: "synthwave",
        label: "Синтвейв",
        tag: "synthwave",
    },
    Mood {
        id: "classical",
        label: "Классика",
        tag: "classical",
    },
    Mood {
        id: "blues",
        label: "Блюз",
        tag: "blues",
    },
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Station {
    pub id: String,
    pub name: String,
    pub url: String,
    pub codec: String,
    pub bitrate: u32,
    pub favicon: String,
    pub country: String,
    pub tags: String,
}

#[derive(Deserialize, Debug)]
struct RawStation {
    stationuuid: String,
    name: String,
    #[serde(default)]
    url_resolved: String,
    #[serde(default)]
    codec: String,
    #[serde(default)]
    bitrate: u32,
    #[serde(default)]
    favicon: String,
    #[serde(default)]
    countrycode: String,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    hls: u8,
    #[serde(default)]
    lastcheckok: u8,
}

impl RawStation {
    fn playable(&self) -> bool {
        self.hls == 0
            && self.lastcheckok == 1
            && !self.url_resolved.is_empty()
            && PLAYABLE_CODECS.contains(&self.codec.to_uppercase().as_str())
            && (self.bitrate == 0 || self.bitrate >= MIN_BITRATE)
            && !self.looks_like_opus()
    }

    /// Radio Browser labels Ogg/Opus streams as "OGG"; symphonia has no Opus decoder.
    fn looks_like_opus(&self) -> bool {
        self.name.to_lowercase().contains("opus")
            || self.url_resolved.to_lowercase().contains("opus")
    }

    fn into_station(self) -> Station {
        Station {
            id: self.stationuuid,
            name: self.name.trim().to_string(),
            url: self.url_resolved,
            codec: self.codec.to_uppercase(),
            bitrate: self.bitrate,
            favicon: self.favicon,
            country: self.countrycode,
            tags: self.tags,
        }
    }
}

/// Keeps playable stations, drops duplicates by URL and by name, caps the list.
fn filter_stations(raw: Vec<RawStation>, limit: usize) -> Vec<Station> {
    let mut urls = HashSet::new();
    let mut names = HashSet::new();
    raw.into_iter()
        .filter(RawStation::playable)
        .filter(|s| urls.insert(s.url_resolved.clone()))
        .filter(|s| names.insert(s.name.trim().to_lowercase()))
        .take(limit)
        .map(RawStation::into_station)
        .collect()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into()
}

fn search(params: &[(&str, &str)]) -> anyhow::Result<Vec<Station>> {
    let agent = agent();
    let mut last_err = None;
    for server in SERVERS {
        let mut req = agent
            .get(format!("{server}/json/stations/search"))
            .query("order", "votes")
            .query("reverse", "true")
            .query("hidebroken", "true")
            .query("limit", "80");
        for (k, v) in params {
            req = req.query(*k, *v);
        }
        match req.call().and_then(|r| r.into_body().read_to_string()) {
            Ok(body) => {
                let raw: Vec<RawStation> = serde_json::from_str(&body)?;
                return Ok(filter_stations(raw, 40));
            }
            Err(e) => {
                log::warn!("radio-browser {server}: {e}");
                last_err = Some(e);
            }
        }
    }
    Err(anyhow::anyhow!(
        "Radio Browser недоступен: {}",
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

pub fn by_tag(tag: &str) -> anyhow::Result<Vec<Station>> {
    search(&[("tag", tag)])
}

pub fn by_name(query: &str) -> anyhow::Result<Vec<Station>> {
    search(&[("name", query)])
}

/// Prefix of stations the user added by hand; they are not in Radio Browser.
pub const CUSTOM_PREFIX: &str = "custom:";

/// The first stream address in an M3U or PLS playlist.
fn playlist_entry(text: &str) -> Option<String> {
    text.lines().map(str::trim).find_map(|line| {
        // PLS: "File1=http://..."; M3U: a bare address line.
        let value = match line.split_once('=') {
            Some((key, v)) if key.to_ascii_lowercase().starts_with("file") => v.trim(),
            _ => line,
        };
        (value.starts_with("http://") || value.starts_with("https://")).then(|| value.to_string())
    })
}

fn is_hls(text: &str) -> bool {
    text.contains("#EXT-X-")
}

/// What the address of a user's own station turned out to be.
#[derive(Debug, PartialEq)]
pub struct Probe {
    pub url: String,
    pub codec: String,
    pub bitrate: u32,
}

fn codec_of(content_type: &str) -> Option<&'static str> {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("mpeg") && !ct.contains("mpegurl") {
        Some("MP3")
    } else if ct.contains("aac") || ct.contains("mp4") {
        Some("AAC")
    } else if ct.contains("ogg") {
        Some("OGG")
    } else if ct.contains("flac") {
        Some("FLAC")
    } else {
        None
    }
}

/// Checks a stream address before it is saved: follows one M3U/PLS playlist,
/// refuses web pages and HLS (which the player can't play).
pub fn probe_stream(url: &str) -> anyhow::Result<Probe> {
    let mut url = url.trim().to_string();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(8)))
        .timeout_per_call(None)
        .http_status_as_error(false)
        .build()
        .into();
    for _ in 0..2 {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            anyhow::bail!("Адрес должен начинаться с http:// или https://");
        }
        let resp = agent.get(&url).header("Icy-MetaData", "1").call()?;
        if !resp.status().is_success() {
            anyhow::bail!("Сервер ответил {}", resp.status());
        }
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let ct = header("content-type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let bitrate = header("icy-br")
            .and_then(|b| b.split(',').next()?.trim().parse().ok())
            .unwrap_or(0);
        let lower = url.to_ascii_lowercase();
        let looks_like_list = ct.contains("mpegurl")
            || ct.contains("scpls")
            || lower.ends_with(".m3u")
            || lower.ends_with(".m3u8")
            || lower.ends_with(".pls");
        if looks_like_list {
            let mut text = String::new();
            resp.into_body()
                .into_reader()
                .take(64 * 1024)
                .read_to_string(&mut text)?;
            if is_hls(&text) {
                anyhow::bail!("Это HLS-поток, он не поддерживается");
            }
            url = playlist_entry(&text)
                .ok_or_else(|| anyhow::anyhow!("В плейлисте нет адреса потока"))?;
            continue;
        }
        if ct.starts_with("text/html") {
            anyhow::bail!("Это веб-страница, а не поток: нужна прямая ссылка на поток");
        }
        let codec = codec_of(&ct);
        if codec.is_none() && header("icy-name").is_none() && !ct.starts_with("audio/") {
            anyhow::bail!("Это не похоже на аудиопоток ({ct})");
        }
        if ct.contains("opus") {
            anyhow::bail!("Opus не поддерживается");
        }
        return Ok(Probe {
            url,
            codec: codec.unwrap_or_default().to_string(),
            bitrate,
        });
    }
    anyhow::bail!("Плейлист ведёт на другой плейлист")
}

/// Radio Browser asks clients to report plays; failures don't matter.
pub fn count_click(station_id: &str) {
    if station_id.starts_with(CUSTOM_PREFIX) {
        return;
    }
    let agent = agent();
    for server in SERVERS {
        if agent
            .get(format!("{server}/json/url/{station_id}"))
            .call()
            .is_ok()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_give_the_first_stream() {
        let m3u = "#EXTM3U\n#EXTINF:-1,Radio\nhttp://s.example/live\nhttp://s2.example/live\n";
        assert_eq!(
            playlist_entry(m3u).as_deref(),
            Some("http://s.example/live")
        );
        let pls = "[playlist]\nNumberOfEntries=1\nFile1=https://s.example/a.mp3\nTitle1=X\n";
        assert_eq!(
            playlist_entry(pls).as_deref(),
            Some("https://s.example/a.mp3")
        );
        assert_eq!(playlist_entry("#EXTM3U\nnothing here"), None);
        assert!(is_hls("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nx.m3u8"));
        assert_eq!(codec_of("audio/mpeg"), Some("MP3"));
        assert_eq!(codec_of("audio/aacp"), Some("AAC"));
        assert_eq!(codec_of("audio/x-mpegurl"), None);
    }

    /// Serves one canned HTTP response per connection, in order.
    fn serve(responses: Vec<String>) -> String {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for (resp, conn) in responses.into_iter().zip(listener.incoming()) {
                let mut conn = conn.unwrap();
                let mut buf = [0u8; 2048];
                let _ = conn.read(&mut buf);
                let _ = conn.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    fn http(ct: &str, extra: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn probe_follows_a_playlist_and_refuses_pages() {
        // The playlist is on one server and points to the stream on another.
        let stream_base = serve(vec![http("audio/mpeg", "icy-br: 128\r\n", "ID3")]);
        let list_base = serve(vec![http(
            "audio/x-mpegurl",
            "",
            &format!("#EXTM3U\n{stream_base}/live\n"),
        )]);
        let p = probe_stream(&format!("{list_base}/radio.m3u")).unwrap();
        assert_eq!(p.url, format!("{stream_base}/live"));
        assert_eq!(p.codec, "MP3");
        assert_eq!(p.bitrate, 128);

        let page = serve(vec![http("text/html; charset=utf-8", "", "<html>")]);
        assert!(probe_stream(&page).is_err());
        assert!(probe_stream("ftp://x").is_err());
    }

    fn raw(name: &str, url: &str, codec: &str, hls: u8, ok: u8) -> RawStation {
        RawStation {
            stationuuid: format!("id-{name}"),
            name: name.into(),
            url_resolved: url.into(),
            codec: codec.into(),
            bitrate: 128,
            favicon: String::new(),
            countrycode: "DE".into(),
            tags: "lofi".into(),
            hls,
            lastcheckok: ok,
        }
    }

    #[test]
    fn keeps_only_playable() {
        let list = vec![
            raw("a", "http://a", "MP3", 0, 1),
            raw("hls", "http://b", "MP3", 1, 1),
            raw("broken", "http://c", "MP3", 0, 0),
            raw("aacplus", "http://d", "AAC+", 0, 1),
            raw("nourl", "", "MP3", 0, 1),
            raw("ogg", "http://e", "ogg", 0, 1),
        ];
        let names: Vec<_> = filter_stations(list, 10)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, vec!["a", "ogg"]);
    }

    #[test]
    fn drops_low_bitrate_but_keeps_unknown() {
        let mut low = raw("news", "http://a", "MP3", 0, 1);
        low.bitrate = 32;
        let mut unknown = raw("unknown", "http://b", "MP3", 0, 1);
        unknown.bitrate = 0;
        let names: Vec<_> = filter_stations(vec![low, unknown], 10)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, vec!["unknown"]);
    }

    #[test]
    fn drops_opus_labelled_as_ogg() {
        let list = vec![
            raw("Plaza OPUS 96", "http://x/stream", "OGG", 0, 1),
            raw("Plaza", "http://x/opus", "OGG", 0, 1),
            raw("Vorbis", "http://x/vorbis", "OGG", 0, 1),
        ];
        let names: Vec<_> = filter_stations(list, 10)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, vec!["Vorbis"]);
    }

    #[test]
    fn dedupes_by_url_and_name_and_limits() {
        let list = vec![
            raw("Lofi", "http://a", "MP3", 0, 1),
            raw("Other", "http://a", "MP3", 0, 1),
            raw(" lofi ", "http://b", "MP3", 0, 1),
            raw("Two", "http://c", "MP3", 0, 1),
            raw("Three", "http://d", "MP3", 0, 1),
        ];
        let names: Vec<_> = filter_stations(list, 2)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, vec!["Lofi", "Two"]);
    }

    #[test]
    fn parses_api_json() {
        let json = r#"[{"stationuuid":"u1","name":"Chill ","url_resolved":"https://x/s.mp3",
            "codec":"mp3","bitrate":192,"favicon":"","countrycode":"NL","tags":"lofi,chill",
            "hls":0,"lastcheckok":1,"votes":10}]"#;
        let raw: Vec<RawStation> = serde_json::from_str(json).unwrap();
        let s = &filter_stations(raw, 5)[0];
        assert_eq!(s.name, "Chill");
        assert_eq!(s.codec, "MP3");
        assert_eq!(s.bitrate, 192);
    }
}

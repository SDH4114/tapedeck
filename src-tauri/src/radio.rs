//! Radio Browser client (https://api.radio-browser.info): free, keyless catalog.
//! Moods are tag searches; only streams we can decode are kept.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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

/// Radio Browser asks clients to report plays; failures don't matter.
pub fn count_click(station_id: &str) {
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

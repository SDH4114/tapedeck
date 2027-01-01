//! YouTube lists kept between starts, so a list opens at once and is read again
//! behind it.
//!
//! First pages of the account's lists go to `yt-lists.json`; searches and later
//! pages stay in memory. Everything belongs to one browser: choosing another, or
//! signing out in it, empties the cache.

use crate::ytlist::{Item, NOT_SIGNED_IN, Page, Source};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Older lists are still shown, but read again.
pub const TTL_SECS: u64 = 30 * 60;
/// Lists kept on disk, newest first (about 40 KB each).
const KEEP: usize = 40;

type Key = (Source, u32);

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    source: Source,
    page: u32,
    /// Unix time it was read.
    at: u64,
    more: bool,
    items: Vec<Item>,
    /// Order of reading within this run.
    #[serde(skip)]
    seq: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    browser: Option<String>,
    lists: Vec<Entry>,
}

#[derive(Default)]
struct Inner {
    browser: Option<String>,
    /// Grows when the cache is emptied: a read begun before that is not kept.
    epoch: u64,
    seq: u64,
    lists: HashMap<Key, Entry>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Listed {
    pub items: Vec<Item>,
    pub more: bool,
    /// False: from an older read, worth asking again with `refresh`.
    pub fresh: bool,
}

pub struct ListCache {
    path: PathBuf,
    inner: Mutex<Inner>,
    /// One read of a list at a time; whoever waited takes its result.
    gates: Mutex<HashMap<Key, Arc<Mutex<()>>>>,
}

fn is_fresh(at: u64, now: u64) -> bool {
    now.saturating_sub(at) < TTL_SECS
}

impl ListCache {
    /// A missing or broken file is an empty cache.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("yt-lists.json");
        let saved: Saved = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let lists = saved
            .lists
            .into_iter()
            .map(|e| ((e.source.clone(), e.page), e))
            .collect();
        Self {
            path,
            inner: Mutex::new(Inner {
                browser: saved.browser,
                lists,
                ..Inner::default()
            }),
            gates: Mutex::new(HashMap::new()),
        }
    }

    /// Whose lists these are; another browser empties the cache.
    pub fn set_browser(&self, browser: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.browser != browser {
            inner.browser = browser;
            self.empty(&mut inner);
        }
    }

    pub fn has(&self, source: &Source) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.lists.contains_key(&(source.clone(), 0))
    }

    /// A list page: the cached one whatever its age, or with `refresh` (or
    /// nothing cached) a new one from `fetch`. An old mix is read anew: a list
    /// with other songs must not replace it under the pointer. Blocks while fetching.
    pub fn read(
        &self,
        source: &Source,
        page: u32,
        refresh: bool,
        now: u64,
        fetch: impl FnOnce() -> anyhow::Result<Page>,
    ) -> anyhow::Result<Listed> {
        let key = (source.clone(), page);
        let (asked, epoch) = {
            let inner = self.inner.lock().unwrap();
            if !refresh
                && let Some(e) = inner.lists.get(&key)
                && (is_fresh(e.at, now) || !source.is_mix())
            {
                return Ok(Listed {
                    items: e.items.clone(),
                    more: e.more,
                    fresh: is_fresh(e.at, now),
                });
            }
            (inner.seq, inner.epoch)
        };
        let gate = self
            .gates
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let _one = gate.lock().unwrap_or_else(|e| e.into_inner());
        // Someone else read it while this call waited.
        if let Some(e) = self.inner.lock().unwrap().lists.get(&key)
            && e.seq > asked
        {
            return Ok(Listed {
                items: e.items.clone(),
                more: e.more,
                fresh: true,
            });
        }
        let got = match fetch() {
            Ok(got) => got,
            Err(e) => {
                let mut inner = self.inner.lock().unwrap();
                if e.to_string() == NOT_SIGNED_IN && inner.epoch == epoch {
                    self.empty(&mut inner);
                }
                return Err(e);
            }
        };
        let mut inner = self.inner.lock().unwrap();
        if inner.epoch == epoch {
            if page == 0 {
                // Later pages continue the old first page.
                inner.lists.retain(|(s, p), _| s != source || *p == 0);
            }
            inner.seq += 1;
            let entry = Entry {
                source: source.clone(),
                page,
                at: now,
                more: got.more,
                items: got.items.clone(),
                seq: inner.seq,
            };
            inner.lists.insert(key, entry);
            if page == 0 && !matches!(source, Source::Search(_)) {
                self.save(&inner);
            }
        }
        Ok(Listed {
            items: got.items,
            more: got.more,
            fresh: true,
        })
    }

    fn empty(&self, inner: &mut Inner) {
        inner.lists.clear();
        inner.epoch += 1;
        self.save(inner);
    }

    /// Losing this file only means reading the lists again.
    fn save(&self, inner: &Inner) {
        let mut lists: Vec<Entry> = inner
            .lists
            .values()
            .filter(|e| e.page == 0 && !matches!(e.source, Source::Search(_)))
            .cloned()
            .collect();
        lists.sort_by_key(|e| std::cmp::Reverse(e.at));
        lists.truncate(KEEP);
        let saved = Saved {
            browser: inner.browser.clone(),
            lists,
        };
        if let Err(e) = crate::store::save_json(&self.path, &saved, false) {
            log::warn!("save YouTube lists: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ytlist::parse_line;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tapedeck-ytc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn page(id: &str) -> Page {
        let line = format!(r#"{{"id": "{id}", "title": "T", "ie_key": "Youtube"}}"#);
        Page {
            items: vec![parse_line(&line, &Source::Liked).unwrap()],
            more: true,
        }
    }

    fn never() -> anyhow::Result<Page> {
        panic!("must not be fetched")
    }

    #[test]
    fn an_old_mix_is_read_anew() {
        let d = dir("mix");
        let c = ListCache::load(&d);
        let mix = Source::Playlist("RD2c_dTbAMYLU".into());
        c.read(&mix, 0, false, 1000, || Ok(page("a"))).unwrap();
        let kept = c.read(&mix, 0, false, 1001, never).unwrap();
        assert_eq!(kept.items, page("a").items);
        let new = c.read(&mix, 0, false, 1000 + TTL_SECS, || Ok(page("b")));
        assert_eq!(new.unwrap().items, page("b").items);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn survives_a_restart_and_says_when_it_is_old() {
        let d = dir("restart");
        let c = ListCache::load(&d);
        c.set_browser(Some("zen".into()));
        let first = c.read(&Source::Liked, 0, false, 1000, || Ok(page("a")));
        assert!(first.unwrap().fresh);
        c.read(&Source::Search("q".into()), 0, false, 1000, || {
            Ok(page("s"))
        })
        .unwrap();

        let c = ListCache::load(&d);
        c.set_browser(Some("zen".into()));
        let got = c.read(&Source::Liked, 0, false, 1001, never).unwrap();
        assert_eq!(got.items, page("a").items);
        assert!(got.more && got.fresh);
        let old = c.read(&Source::Liked, 0, false, 1000 + TTL_SECS, never);
        assert!(!old.unwrap().fresh);
        assert!(
            !c.has(&Source::Search("q".into())),
            "searches are not saved"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn refresh_replaces_and_drops_later_pages() {
        let d = dir("refresh");
        let c = ListCache::load(&d);
        c.read(&Source::Liked, 0, false, 1, || Ok(page("a")))
            .unwrap();
        c.read(&Source::Liked, 1, false, 1, || Ok(page("b")))
            .unwrap();
        c.read(&Source::Liked, 0, true, 2, || Ok(page("c")))
            .unwrap();
        let again = c.read(&Source::Liked, 0, false, 3, never).unwrap();
        assert_eq!(again.items, page("c").items);
        let next = c
            .read(&Source::Liked, 1, false, 3, || Ok(page("d")))
            .unwrap();
        assert_eq!(next.items, page("d").items);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn another_browser_or_signing_out_empties_it() {
        let d = dir("browser");
        let c = ListCache::load(&d);
        c.set_browser(Some("zen".into()));
        c.read(&Source::Liked, 0, false, 1, || Ok(page("a")))
            .unwrap();
        c.set_browser(Some("zen".into()));
        assert!(c.has(&Source::Liked));
        // A plain failure keeps what there is.
        let failed = c.read(&Source::Liked, 0, true, 2, || anyhow::bail!("no network"));
        assert!(failed.is_err() && c.has(&Source::Liked));
        let out = c.read(&Source::Liked, 0, true, 2, || anyhow::bail!(NOT_SIGNED_IN));
        assert!(out.is_err() && !c.has(&Source::Liked));

        c.read(&Source::Liked, 0, false, 3, || Ok(page("a")))
            .unwrap();
        // The browser changes while a list is being read: that list is not kept.
        c.read(&Source::WatchLater, 0, false, 4, || {
            c.set_browser(Some("chrome".into()));
            Ok(page("w"))
        })
        .unwrap();
        assert!(!c.has(&Source::Liked) && !c.has(&Source::WatchLater));
        assert!(!ListCache::load(&d).has(&Source::Liked), "also on disk");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn two_readers_share_one_fetch() {
        let d = dir("share");
        let c = ListCache::load(&d);
        let calls = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    c.read(&Source::Liked, 0, true, 1, || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(300));
                        Ok(page("a"))
                    })
                    .unwrap()
                });
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

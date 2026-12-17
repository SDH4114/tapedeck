//! A remote audio file that can be read and sought like a local one.
//!
//! Podcast episodes and audiobook chapters are plain files on a web server.
//! Seeking (resuming where you stopped, skipping 30 s) opens a new HTTP request
//! with a `Range` header instead of downloading everything first.

use crate::radio;
use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use ureq::ResponseExt;

/// Final addresses after redirects, by the address we were given. Podcast hosts
/// often redirect through two or three trackers, which can take seconds; a
/// seek restarts playback, and it should not pay for that again.
fn resolved() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Small forward jumps are cheaper to read through than to reconnect.
const SKIP_READ_LIMIT: u64 = 256 * 1024;

pub struct HttpFile {
    agent: ureq::Agent,
    /// After redirects, so seeks don't walk the redirect chain again.
    url: String,
    len: u64,
    pos: u64,
    /// The open response body and the file offset it is at.
    body: Mutex<Option<(u64, Box<dyn Read + Send>)>>,
}

impl HttpFile {
    pub fn open(url: &str) -> anyhow::Result<Self> {
        let known = resolved().lock().unwrap().get(url).cloned();
        if let Some(direct) = known {
            match Self::open_at(&direct) {
                Ok(f) => return Ok(f),
                // Signed CDN links expire: go through the redirects again.
                Err(e) => log::info!("cached address failed, resolving again: {e}"),
            }
        }
        let f = Self::open_at(url)?;
        let mut cache = resolved().lock().unwrap();
        if cache.len() > 200 {
            cache.clear();
        }
        cache.insert(url.to_string(), f.url.clone());
        Ok(f)
    }

    fn open_at(url: &str) -> anyhow::Result<Self> {
        let agent = file_agent();
        let resp = agent.get(url).header("Range", "bytes=0-").call()?;
        let final_url = resp.get_uri().to_string();
        let len = total_length(resp.headers())
            .ok_or_else(|| anyhow::anyhow!("Сервер не сообщил размер файла"))?;
        let body: Box<dyn Read + Send> = Box::new(resp.into_body().into_reader());
        Ok(Self {
            agent,
            url: final_url,
            len,
            pos: 0,
            body: Mutex::new(Some((0, body))),
        })
    }

    pub fn byte_len(&self) -> u64 {
        self.len
    }

    fn reopen(&self, at: u64) -> io::Result<Box<dyn Read + Send>> {
        let resp = self
            .agent
            .get(&self.url)
            .header("Range", format!("bytes={at}-"))
            .call()
            .map_err(io::Error::other)?;
        let ranged = resp.status().as_u16() == 206;
        let mut body: Box<dyn Read + Send> = Box::new(resp.into_body().into_reader());
        if !ranged && at > 0 {
            // The server ignored the range: read up to the wanted spot.
            io::copy(&mut (&mut body).take(at), &mut io::sink())?;
        }
        Ok(body)
    }
}

impl Read for HttpFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let pos = self.pos;
        let mut current = self.body.get_mut().unwrap().take();
        match &mut current {
            Some((at, _)) if *at == pos => {}
            Some((at, body)) if pos > *at && pos - *at <= SKIP_READ_LIMIT => {
                io::copy(&mut (&mut *body).take(pos - *at), &mut io::sink())?;
                *at = pos;
            }
            _ => current = None,
        }
        let mut current = match current {
            Some(c) => c,
            None => (pos, self.reopen(pos)?),
        };
        let n = current.1.read(buf)?;
        current.0 += n as u64;
        self.pos += n as u64;
        *self.body.get_mut().unwrap() = Some(current);
        Ok(n)
    }
}

impl Seek for HttpFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        // Nothing is fetched here; the next read reconnects if it has to.
        self.pos = target;
        Ok(target)
    }
}

/// Size of the whole file from `Content-Range: bytes 0-99/1234` or `Content-Length`.
fn total_length(headers: &ureq::http::HeaderMap) -> Option<u64> {
    if let Some(range) = headers.get("content-range").and_then(|v| v.to_str().ok())
        && let Some(total) = range.rsplit('/').next().and_then(|t| t.trim().parse().ok())
    {
        return Some(total);
    }
    headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok())
}

/// Files end, unlike radio, but a stalled server must still fail.
fn file_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(radio::USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(Duration::from_secs(20)))
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    /// Serves `data` and honours `Range: bytes=N-`; counts requests.
    fn serve(data: Vec<u8>, ranges: bool) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.mp3", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { return };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut req = [0u8; 2048];
                let n = conn.read(&mut req).unwrap_or(0);
                let req = String::from_utf8_lossy(&req[..n]).to_lowercase();
                let start = req
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| {
                        r.trim_end_matches('-')
                            .trim()
                            .trim_end_matches('-')
                            .parse()
                            .ok()
                    })
                    .unwrap_or(0usize);
                let (head, body) = if ranges {
                    (
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len() - 1,
                            data.len(),
                            data.len() - start
                        ),
                        &data[start..],
                    )
                } else {
                    (
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        ),
                        &data[..],
                    )
                };
                let _ = conn.write_all(head.as_bytes());
                let _ = conn.write_all(body);
            }
        });
        (url, hits)
    }

    fn data() -> Vec<u8> {
        (0..2_000_000u32).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn reads_and_seeks_with_ranges() {
        let (url, hits) = serve(data(), true);
        let mut f = HttpFile::open(&url).unwrap();
        assert_eq!(f.byte_len(), 2_000_000);
        let mut buf = [0u8; 4];
        f.read_exact(&mut buf).unwrap();
        assert_eq!(buf, [0, 1, 2, 3]);

        // A far jump reconnects at the new offset.
        f.seek(SeekFrom::Start(1_500_000)).unwrap();
        f.read_exact(&mut buf).unwrap();
        assert_eq!(buf[0], (1_500_000u32 % 251) as u8);
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        // A short hop forward reads through on the same connection.
        f.seek(SeekFrom::Current(1000)).unwrap();
        f.read_exact(&mut buf).unwrap();
        assert_eq!(buf[0], (1_501_004u32 % 251) as u8);
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        assert_eq!(f.seek(SeekFrom::End(-1)).unwrap(), 1_999_999);
        assert!(f.seek(SeekFrom::Current(-3_000_000)).is_err());
    }

    #[test]
    fn server_without_ranges_still_seeks() {
        let (url, _) = serve(data(), false);
        let mut f = HttpFile::open(&url).unwrap();
        f.seek(SeekFrom::Start(1_000_000)).unwrap();
        let mut buf = [0u8; 2];
        f.read_exact(&mut buf).unwrap();
        assert_eq!(buf[0], (1_000_000u32 % 251) as u8);
        f.seek(SeekFrom::End(0)).unwrap();
        assert_eq!(f.read(&mut buf).unwrap(), 0);
    }
}

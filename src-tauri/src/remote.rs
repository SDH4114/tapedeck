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

/// Waits before a failed read is tried again.
const RETRY_AFTER: [Duration; 3] = [
    Duration::from_millis(100),
    Duration::from_millis(700),
    Duration::from_secs(2),
];

/// One request for a file read in pieces: about a minute of YouTube audio.
const PIECE: u64 = 1024 * 1024;

pub struct HttpFile {
    agent: ureq::Agent,
    /// After redirects, so seeks don't walk the redirect chain again.
    url: String,
    len: u64,
    pos: u64,
    /// The open response body and the file offset it is at.
    body: Mutex<Option<(u64, Box<dyn Read + Send>)>>,
    /// The longest range to ask for; `None` asks for the rest of the file.
    piece: Option<u64>,
}

fn range(at: u64, piece: Option<u64>) -> String {
    match piece {
        Some(p) => format!("bytes={at}-{}", at + p - 1),
        None => format!("bytes={at}-"),
    }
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

    /// For YouTube, which slows an open-ended range down to about 30 KB/s but
    /// sends a bounded one at full speed: reads the file piece by piece.
    pub fn open_in_pieces(url: &str) -> anyhow::Result<Self> {
        Self::request(url, Some(PIECE))
    }

    fn open_at(url: &str) -> anyhow::Result<Self> {
        Self::request(url, None)
    }

    fn request(url: &str, piece: Option<u64>) -> anyhow::Result<Self> {
        let agent = file_agent(piece.is_some());
        let resp = agent.get(url).header("Range", range(0, piece)).call()?;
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
            piece,
        })
    }

    pub fn byte_len(&self) -> u64 {
        self.len
    }

    fn reopen(&self, at: u64) -> io::Result<Box<dyn Read + Send>> {
        let resp = self
            .agent
            .get(&self.url)
            .header("Range", range(at, self.piece))
            .call()
            .map_err(|e| {
                // The decoder reports only "an IO error".
                log::warn!("range request at {at}: {e}");
                io::Error::other(e)
            })?;
        let ranged = resp.status().as_u16() == 206;
        let mut body: Box<dyn Read + Send> = Box::new(resp.into_body().into_reader());
        if !ranged && at > 0 {
            // The server ignored the range: read up to the wanted spot.
            io::copy(&mut (&mut body).take(at), &mut io::sink())?;
        }
        Ok(body)
    }
}

/// The server answered and said no (403, 404…): asking again won't help.
fn refused(e: &io::Error) -> bool {
    matches!(
        e.get_ref().and_then(|e| e.downcast_ref::<ureq::Error>()),
        Some(ureq::Error::StatusCode(400..=499))
    )
}

impl Read for HttpFile {
    /// A dropped connection is opened again at the same byte: the player's
    /// four seconds of buffer usually cover it.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        for wait in RETRY_AFTER {
            match self.read_once(buf) {
                Err(e) if !refused(&e) => std::thread::sleep(wait),
                done => return done,
            }
        }
        self.read_once(buf)
    }
}

impl HttpFile {
    fn read_once(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pos = self.pos;
        let mut current = self.body.get_mut().unwrap().take();
        match &mut current {
            Some((at, _)) if *at == pos => {}
            Some((at, body)) if pos > *at && pos - *at <= SKIP_READ_LIMIT => {
                *at += io::copy(&mut (&mut *body).take(pos - *at), &mut io::sink())?;
                if *at < pos {
                    // The piece ended before the wanted spot.
                    current = None;
                }
            }
            _ => current = None,
        }
        let mut current = match current {
            Some(c) => c,
            None => (pos, self.reopen(pos)?),
        };
        let failed = |e: &io::Error| log::warn!("read at {pos}: {e}");
        let mut n = current.1.read(buf).inspect_err(failed)?;
        if n == 0 && self.piece.is_some() {
            // The end of a piece, not of the file.
            current = (pos, self.reopen(pos)?);
            n = current.1.read(buf).inspect_err(failed)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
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
/// Pieces come from fast servers: a stall there is noticed before the buffer runs dry.
fn file_agent(pieces: bool) -> ureq::Agent {
    let secs = |slow, fast| Some(Duration::from_secs(if pieces { fast } else { slow }));
    ureq::Agent::config_builder()
        .user_agent(radio::USER_AGENT)
        .timeout_connect(secs(10, 4))
        .timeout_recv_response(secs(15, 4))
        .timeout_per_read(secs(20, 4))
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
                let (start, end) = req
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| r.trim().split_once('-'))
                    .map_or((0, data.len()), |(from, to)| {
                        let end = to.parse().map_or(data.len(), |t: usize| t + 1);
                        (from.parse().unwrap_or(0), end.min(data.len()))
                    });
                let (head, body) = if ranges {
                    (
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            end - 1,
                            data.len(),
                            end - start
                        ),
                        &data[start..end],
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

    /// Sends `data` by range; the first answer from `break_from` on stops halfway
    /// (or every one is a 403 with `refuse`).
    fn serve_broken(data: Vec<u8>, break_from: usize, refuse: bool) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        thread::spawn(move || {
            let mut broken = false;
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { return };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut req = [0u8; 2048];
                let n = conn.read(&mut req).unwrap_or(0);
                let req = String::from_utf8_lossy(&req[..n]).to_lowercase();
                let range = req.split("bytes=").nth(1).unwrap();
                let (from, to) = range.lines().next().unwrap().split_once('-').unwrap();
                let from: usize = from.parse().unwrap();
                let end = to.trim().parse().map_or(data.len(), |t: usize| t + 1);
                let end = end.min(data.len());
                if refuse && from >= break_from {
                    let _ = conn.write_all(
                        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                }
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    end - 1,
                    data.len(),
                    end - from
                );
                let _ = conn.write_all(head.as_bytes());
                let stop = if from >= break_from && !broken {
                    broken = true;
                    from + (end - from) / 2
                } else {
                    end
                };
                let _ = conn.write_all(&data[from..stop]);
            }
        });
        (url, hits)
    }

    #[test]
    fn a_dropped_connection_goes_on_at_the_same_byte() {
        let all: Vec<u8> = (0..PIECE as usize * 2).map(|i| (i / 7) as u8).collect();
        for break_from in [0, PIECE as usize] {
            let (url, hits) = serve_broken(all.clone(), break_from, false);
            let mut f = HttpFile::open_in_pieces(&url).unwrap();
            let mut got = Vec::new();
            f.read_to_end(&mut got).unwrap();
            assert!(got == all, "{} bytes of {}", got.len(), all.len());
            assert!(hits.load(Ordering::SeqCst) >= 3);
        }
    }

    #[test]
    fn a_refusal_is_not_asked_again() {
        let (url, hits) = serve_broken(vec![1; PIECE as usize * 2], PIECE as usize, true);
        let mut f = HttpFile::open_in_pieces(&url).unwrap();
        let err = f.read_to_end(&mut Vec::new()).unwrap_err();
        assert!(refused(&err), "{err}");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn pieces_join_into_the_whole_file() {
        let all: Vec<u8> = (0..PIECE as usize * 2 + 5000)
            .map(|i| (i / 7) as u8)
            .collect();
        let (url, hits) = serve(all.clone(), true);
        let mut f = HttpFile::open_in_pieces(&url).unwrap();
        assert_eq!(f.byte_len(), all.len() as u64);
        let mut got = Vec::new();
        f.read_to_end(&mut got).unwrap();
        assert!(got == all, "{} bytes of {}", got.len(), all.len());
        assert_eq!(hits.load(Ordering::SeqCst), 3);

        // A short hop over the end of a piece lands on the right byte.
        let near = PIECE - 100;
        let mut f = HttpFile::open_in_pieces(&url).unwrap();
        io::copy(&mut (&mut f).take(near), &mut io::sink()).unwrap();
        f.seek(SeekFrom::Current(300)).unwrap();
        let mut b = [0u8; 4];
        f.read_exact(&mut b).unwrap();
        let at = near as usize + 300;
        assert_eq!(b, all[at..at + 4]);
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

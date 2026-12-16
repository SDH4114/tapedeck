//! ICY (SHOUTcast/Icecast) metadata: radio servers interleave a metadata block
//! every `icy-metaint` bytes of audio. This reader strips those blocks from the
//! audio data and reports the `StreamTitle` it finds.

use std::io::{self, Read};

pub struct IcyReader<R, F> {
    inner: R,
    metaint: usize,
    until_meta: usize,
    on_title: F,
    last_title: Option<String>,
}

impl<R: Read, F: FnMut(String)> IcyReader<R, F> {
    /// `metaint == 0` means the server sends no metadata: plain passthrough.
    pub fn new(inner: R, metaint: usize, on_title: F) -> Self {
        Self {
            inner,
            metaint,
            until_meta: metaint,
            on_title,
            last_title: None,
        }
    }

    fn read_meta_block(&mut self) -> io::Result<()> {
        let mut len = [0u8; 1];
        self.inner.read_exact(&mut len)?;
        let size = len[0] as usize * 16;
        if size > 0 {
            let mut meta = vec![0u8; size];
            self.inner.read_exact(&mut meta)?;
            if let Some(title) = parse_stream_title(&meta)
                && self.last_title.as_deref() != Some(title.as_str())
            {
                self.last_title = Some(title.clone());
                (self.on_title)(title);
            }
        }
        self.until_meta = self.metaint;
        Ok(())
    }
}

impl<R: Read, F: FnMut(String)> Read for IcyReader<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.metaint == 0 || buf.is_empty() {
            return self.inner.read(buf);
        }
        if self.until_meta == 0 {
            self.read_meta_block()?;
        }
        let want = buf.len().min(self.until_meta);
        let n = self.inner.read(&mut buf[..want])?;
        self.until_meta -= n;
        Ok(n)
    }
}

/// Extracts `StreamTitle='...';` from a metadata block. Empty titles give `None`.
pub fn parse_stream_title(meta: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(meta);
    let text = text.trim_end_matches('\0');
    let start = text.find("StreamTitle='")? + "StreamTitle='".len();
    let rest = &text[start..];
    let end = rest.find("';").unwrap_or(rest.len());
    let title = rest[..end].trim();
    (!title.is_empty()).then(|| title.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta_block(s: &str) -> Vec<u8> {
        let mut body = s.as_bytes().to_vec();
        let blocks = body.len().div_ceil(16);
        body.resize(blocks * 16, 0);
        let mut out = vec![blocks as u8];
        out.extend(body);
        out
    }

    #[test]
    fn parses_title() {
        let t = parse_stream_title(b"StreamTitle='Artist - Song';StreamUrl='';\0\0");
        assert_eq!(t.as_deref(), Some("Artist - Song"));
    }

    #[test]
    fn empty_title_is_none() {
        assert_eq!(parse_stream_title(b"StreamTitle='';\0"), None);
        assert_eq!(parse_stream_title(b"garbage"), None);
    }

    #[test]
    fn strips_metadata_and_reports_titles() {
        let mut data = b"abcd".to_vec();
        data.extend(meta_block("StreamTitle='One';"));
        data.extend(b"efgh");
        data.push(0); // empty metadata block
        data.extend(b"ijkl");
        data.extend(meta_block("StreamTitle='Two';"));
        data.extend(b"mn");

        let mut titles = Vec::new();
        let mut audio = Vec::new();
        IcyReader::new(&data[..], 4, |t| titles.push(t))
            .read_to_end(&mut audio)
            .unwrap();

        assert_eq!(audio, b"abcdefghijklmn");
        assert_eq!(titles, vec!["One".to_string(), "Two".to_string()]);
    }

    #[test]
    fn repeated_title_reported_once() {
        let mut data = Vec::new();
        for _ in 0..3 {
            data.extend(b"xy");
            data.extend(meta_block("StreamTitle='Same';"));
        }
        let mut titles = Vec::new();
        let mut audio = Vec::new();
        IcyReader::new(&data[..], 2, |t| titles.push(t))
            .read_to_end(&mut audio)
            .unwrap();
        assert_eq!(audio, b"xyxyxy");
        assert_eq!(titles.len(), 1);
    }

    #[test]
    fn zero_metaint_passes_through() {
        let mut audio = Vec::new();
        IcyReader::new(&b"raw"[..], 0, |_| panic!("no titles"))
            .read_to_end(&mut audio)
            .unwrap();
        assert_eq!(audio, b"raw");
    }
}

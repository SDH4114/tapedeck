//! Fast opening of YouTube's M4A files.
//!
//! They are "fragmented" MP4: a short header, an index (`sidx`) and then about
//! ten seconds of sound per fragment. symphonia looks through every fragment of
//! a seekable file before the first sample, which over HTTP means downloading
//! all of it (half a minute for a 20-minute video). Here the index is read
//! instead, and the decoder gets the header followed by the file from the
//! wanted fragment on, as a stream it cannot seek in.

use std::io::{self, Cursor, Read, Seek, SeekFrom};

/// The header and the index are a few KB; two hours of sound make about 9 KB.
const MAX_BOX: u64 = 1024 * 1024;

#[derive(Debug, PartialEq)]
struct Fragment {
    offset: u64,
    start_secs: f64,
}

#[derive(Debug, PartialEq)]
struct Index {
    fragments: Vec<Fragment>,
    duration_secs: f64,
}

pub struct Opened<R> {
    /// Header, then the file from the fragment on.
    pub stream: io::Chain<Cursor<Vec<u8>>, R>,
    /// Where the stream's sound begins, at or before the wanted time.
    pub start_secs: f64,
    pub duration_secs: f64,
}

/// `file` ready to play from `at_secs`, or the file back at its beginning when
/// it is not a fragmented MP4 with an index.
pub fn open<R: Read + Seek>(mut file: R, at_secs: f64) -> io::Result<Result<Opened<R>, R>> {
    let mut header = Vec::new();
    let mut pos = 0u64;
    loop {
        let mut head = [0u8; 8];
        if file.read_exact(&mut head).is_err() {
            break;
        }
        let size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let kind = &head[4..8];
        // Sound before an index, or a size this reader has no use for.
        if matches!(kind, b"mdat" | b"moof") || !(8..=MAX_BOX).contains(&size) {
            break;
        }
        let mut body = vec![0u8; size as usize - 8];
        file.read_exact(&mut body)?;
        pos += size;
        if kind != b"sidx" {
            header.extend_from_slice(&head);
            header.extend_from_slice(&body);
            continue;
        }
        let Some(index) = parse_index(&body, pos) else {
            break;
        };
        let wanted = index
            .fragments
            .iter()
            .rev()
            .find(|f| f.start_secs <= at_secs)
            .unwrap_or(&index.fragments[0]);
        file.seek(SeekFrom::Start(wanted.offset))?;
        return Ok(Ok(Opened {
            stream: Cursor::new(header).chain(file),
            start_secs: wanted.start_secs,
            duration_secs: index.duration_secs,
        }));
    }
    file.seek(SeekFrom::Start(0))?;
    Ok(Err(file))
}

/// A `sidx` box without its 8-byte head; `end` is the file offset after the box,
/// from which its offsets count.
fn parse_index(body: &[u8], end: u64) -> Option<Index> {
    let u32_at = |i: usize| Some(u32::from_be_bytes(body.get(i..i + 4)?.try_into().ok()?));
    let u64_at = |i: usize| Some(u64::from_be_bytes(body.get(i..i + 8)?.try_into().ok()?));
    let timescale = f64::from(u32_at(8)?);
    let (first_offset, at) = match body.first()? {
        0 => (u64::from(u32_at(16)?), 20),
        _ => (u64_at(20)?, 28),
    };
    let count = usize::from(u16::from_be_bytes(
        body.get(at + 2..at + 4)?.try_into().ok()?,
    ));
    if timescale == 0.0 || count == 0 {
        return None;
    }
    let mut offset = end.checked_add(first_offset)?;
    let mut ticks = 0u64;
    let mut fragments = Vec::with_capacity(count);
    for i in 0..count {
        let entry = at + 4 + i * 12;
        let size = u32_at(entry)?;
        // The top bit marks an index of indexes, which YouTube does not use.
        if size >> 31 == 1 {
            return None;
        }
        fragments.push(Fragment {
            offset,
            start_secs: ticks as f64 / timescale,
        });
        offset += u64::from(size);
        ticks += u64::from(u32_at(entry + 4)?);
    }
    Some(Index {
        fragments,
        duration_secs: ticks as f64 / timescale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
        b.extend_from_slice(kind);
        b.extend_from_slice(body);
        b
    }

    /// Three fragments of 10, 10 and 5 s; each is a `moof` holding its number.
    fn file(version: u8) -> Vec<u8> {
        let frags: Vec<Vec<u8>> = (1..=3u8).map(|n| boxed(b"moof", &[n; 20])).collect();
        let mut sidx = vec![version, 0, 0, 0, 0, 0, 0, 1];
        sidx.extend(1000u32.to_be_bytes());
        sidx.extend(vec![0; if version == 0 { 8 } else { 16 }]);
        sidx.extend([0, 0, 0, 3]);
        for (f, secs) in frags.iter().zip([10u32, 10, 5]) {
            sidx.extend((f.len() as u32).to_be_bytes());
            sidx.extend((secs * 1000).to_be_bytes());
            sidx.extend([0x90, 0, 0, 0]);
        }
        let mut all = [boxed(b"ftyp", b"dash"), boxed(b"moov", b"tracks")].concat();
        all.extend(boxed(b"sidx", &sidx));
        all.extend(frags.concat());
        all
    }

    #[test]
    fn starts_at_the_fragment_with_the_wanted_time() {
        for version in [0, 1] {
            for (at, start, number) in [
                (0.0, 0.0, 1),
                (9.9, 0.0, 1),
                (12.0, 10.0, 2),
                (99.0, 20.0, 3),
            ] {
                let Ok(mut o) = open(Cursor::new(file(version)), at).unwrap() else {
                    panic!("no index found");
                };
                assert_eq!((o.start_secs, o.duration_secs), (start, 25.0));
                let mut got = Vec::new();
                o.stream.read_to_end(&mut got).unwrap();
                let header = [boxed(b"ftyp", b"dash"), boxed(b"moov", b"tracks")].concat();
                assert!(got.starts_with(&header));
                let rest = &got[header.len()..];
                assert_eq!(&rest[..9], &boxed(b"moof", &[number; 20])[..9]);
                assert_eq!(rest.len(), 28 * (4 - usize::from(number)));
            }
        }
    }

    #[test]
    fn other_files_come_back_untouched() {
        let plain = [boxed(b"ftyp", b"M4A "), boxed(b"mdat", &[7; 50])].concat();
        let mut cut = file(0);
        cut.truncate(60); // inside the index
        for data in [plain, b"ID3 not an mp4 at all".to_vec(), Vec::new()] {
            let Err(mut f) = open(Cursor::new(data.clone()), 5.0).unwrap() else {
                panic!("not fragmented");
            };
            let mut got = Vec::new();
            f.read_to_end(&mut got).unwrap();
            assert_eq!(got, data);
        }
        assert!(
            open(Cursor::new(cut), 0.0).is_err(),
            "a cut file is an error"
        );
    }
}

//! Chapter marks inside audio files: MP4/M4B (Nero `chpl` atom or a QuickTime
//! chapter text track) and MP3 (ID3v2 `CHAP` frames, used by many podcasts).
//!
//! Only headers are read: for a remote file that is a few ranged requests.

use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};

/// More than this is not a chapter list a person scrolls through.
const MAX_CHAPTERS: usize = 1000;
/// The `moov` box holds sample tables; for a 40-hour book it stays a few MB.
const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ID3_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Chapter {
    pub title: String,
    pub start_secs: f64,
}

/// Chapters of the file, sorted by start; empty when it has none.
pub fn read<R: Read + Seek>(r: &mut R) -> anyhow::Result<Vec<Chapter>> {
    let mut head = [0u8; 12];
    r.seek(SeekFrom::Start(0))?;
    let n = read_up_to(r, &mut head)?;
    let mut list = if n >= 3 && &head[..3] == b"ID3" {
        id3_chapters(r)?
    } else if n >= 8 && &head[4..8] == b"ftyp" {
        mp4_chapters(r)?
    } else {
        Vec::new()
    };
    list.retain(|c| c.start_secs.is_finite() && c.start_secs >= 0.0);
    list.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    list.truncate(MAX_CHAPTERS);
    for (i, c) in list.iter_mut().enumerate() {
        if c.title.trim().is_empty() {
            c.title = format!("{}", i + 1);
        }
    }
    Ok(list)
}

/// The chapter that `position` falls in, and where the next one starts.
pub fn around(chapters: &[Chapter], position: f64) -> Option<(usize, Option<f64>)> {
    let i = chapters
        .iter()
        .rposition(|c| c.start_secs <= position + 0.25)?;
    Some((i, chapters.get(i + 1).map(|c| c.start_secs)))
}

fn read_up_to<R: Read>(r: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn read_exact_vec<R: Read>(r: &mut R, len: u64) -> anyhow::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(len as usize);
    r.take(len).read_to_end(&mut buf)?;
    anyhow::ensure!(buf.len() as u64 == len, "файл обрывается");
    Ok(buf)
}

// ---- ID3v2 ----

fn syncsafe(b: &[u8]) -> u32 {
    b.iter().fold(0, |acc, &x| (acc << 7) | u32::from(x & 0x7f))
}

fn id3_chapters<R: Read + Seek>(r: &mut R) -> anyhow::Result<Vec<Chapter>> {
    r.seek(SeekFrom::Start(0))?;
    let header = read_exact_vec(r, 10)?;
    let version = header[3];
    let flags = header[5];
    let size = u64::from(syncsafe(&header[6..10]));
    if !(3..=4).contains(&version) || size > MAX_ID3_BYTES {
        return Ok(Vec::new());
    }
    let mut body = read_exact_vec(r, size)?;
    if flags & 0x80 != 0 {
        body = unsync(&body);
    }
    let mut at = 0;
    if flags & 0x40 != 0 && body.len() >= 4 {
        // Extended header: its size counts itself in v4, not in v3.
        let ext = if version == 4 {
            syncsafe(&body[..4]) as usize
        } else {
            u32::from_be_bytes(body[..4].try_into()?) as usize + 4
        };
        at = ext.min(body.len());
    }
    let mut out = Vec::new();
    for (id, data) in id3_frames(&body[at..], version) {
        if id == b"CHAP"
            && let Some(c) = chap_frame(data, version)
        {
            out.push(c);
        }
    }
    Ok(out)
}

fn unsync(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        out.push(data[i]);
        if data[i] == 0xff && data.get(i + 1) == Some(&0) {
            i += 1;
        }
        i += 1;
    }
    out
}

fn id3_frames(mut data: &[u8], version: u8) -> Vec<(&[u8], &[u8])> {
    let mut frames = Vec::new();
    while data.len() >= 10 && data[0] != 0 {
        let id = &data[..4];
        let size = if version == 4 {
            syncsafe(&data[4..8])
        } else {
            u32::from_be_bytes([data[4], data[5], data[6], data[7]])
        } as usize;
        let Some(body) = data.get(10..10 + size) else {
            break;
        };
        frames.push((id, body));
        data = &data[10 + size..];
    }
    frames
}

fn chap_frame(data: &[u8], version: u8) -> Option<Chapter> {
    let id_end = data.iter().position(|&b| b == 0)?;
    let rest = data.get(id_end + 1..)?;
    let start_ms = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?);
    let sub = rest.get(16..).unwrap_or_default();
    let title = id3_frames(sub, version)
        .into_iter()
        .find(|(id, _)| *id == b"TIT2")
        .map(|(_, d)| id3_text(d))
        .unwrap_or_default();
    Some(Chapter {
        title,
        start_secs: f64::from(start_ms) / 1000.0,
    })
}

fn id3_text(data: &[u8]) -> String {
    let Some((&enc, text)) = data.split_first() else {
        return String::new();
    };
    let s = match enc {
        0 => text.iter().map(|&b| char::from(b)).collect(),
        1 | 2 => {
            let (big, body) = match text {
                [0xff, 0xfe, rest @ ..] => (false, rest),
                [0xfe, 0xff, rest @ ..] => (true, rest),
                _ => (enc == 2, text),
            };
            let units: Vec<u16> = body
                .chunks_exact(2)
                .map(|c| {
                    if big {
                        u16::from_be_bytes([c[0], c[1]])
                    } else {
                        u16::from_le_bytes([c[0], c[1]])
                    }
                })
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(text).into_owned(),
    };
    s.trim_end_matches('\0').trim().to_string()
}

// ---- MP4 ----

/// Box type, header length, body length (None: up to the end of the file).
type BoxHeader = ([u8; 4], u64, Option<u64>);

fn box_header<R: Read>(r: &mut R) -> anyhow::Result<Option<BoxHeader>> {
    let mut h = [0u8; 8];
    if read_up_to(r, &mut h)? < 8 {
        return Ok(None);
    }
    let size = u64::from(u32::from_be_bytes(h[..4].try_into()?));
    let kind: [u8; 4] = h[4..8].try_into()?;
    Ok(Some(match size {
        0 => (kind, 8, None),
        1 => {
            let mut l = [0u8; 8];
            r.read_exact(&mut l)?;
            let big = u64::from_be_bytes(l);
            anyhow::ensure!(big >= 16, "битый размер блока");
            (kind, 16, Some(big - 16))
        }
        s => {
            anyhow::ensure!(s >= 8, "битый размер блока");
            (kind, 8, Some(s - 8))
        }
    }))
}

fn mp4_chapters<R: Read + Seek>(r: &mut R) -> anyhow::Result<Vec<Chapter>> {
    r.seek(SeekFrom::Start(0))?;
    let mut pos = 0u64;
    let moov = loop {
        let Some((kind, head, body)) = box_header(r)? else {
            return Ok(Vec::new());
        };
        if &kind == b"moov" {
            let len = body.unwrap_or(MAX_MOOV_BYTES).min(MAX_MOOV_BYTES);
            break read_exact_vec(r, len).or_else(|_| {
                // A box "up to the end" may be shorter than the cap.
                r.seek(SeekFrom::Start(pos + head))?;
                let mut v = Vec::new();
                r.take(MAX_MOOV_BYTES).read_to_end(&mut v)?;
                Ok::<_, anyhow::Error>(v)
            })?;
        }
        let Some(body) = body else {
            return Ok(Vec::new());
        };
        pos += head + body;
        r.seek(SeekFrom::Start(pos))?;
    };
    let nero = children(&moov)
        .into_iter()
        .find(|(k, _)| k == b"udta")
        .and_then(|(_, udta)| children(udta).into_iter().find(|(k, _)| k == b"chpl"))
        .map(|(_, chpl)| parse_chpl(chpl))
        .unwrap_or_default();
    if !nero.is_empty() {
        return Ok(nero);
    }
    text_track_chapters(&moov, r)
}

/// Child boxes inside a box body held in memory.
fn children(mut data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while data.len() >= 8 {
        let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as u64;
        let kind: [u8; 4] = [data[4], data[5], data[6], data[7]];
        let (head, total) = match size {
            0 => (8, data.len() as u64),
            1 if data.len() >= 16 => (16, u64::from_be_bytes(data[8..16].try_into().unwrap())),
            s => (8, s),
        };
        if total < head || total > data.len() as u64 {
            break;
        }
        out.push((kind, &data[head as usize..total as usize]));
        data = &data[total as usize..];
    }
    out
}

fn child<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    let mut cur = data;
    for kind in path {
        cur = children(cur).into_iter().find(|(k, _)| k == *kind)?.1;
    }
    Some(cur)
}

/// Nero chapters: start times in 100 ns units and Pascal strings.
fn parse_chpl(data: &[u8]) -> Vec<Chapter> {
    let Some(&version) = data.first() else {
        return Vec::new();
    };
    let mut at = if version > 0 { 8 } else { 4 };
    let Some(&count) = data.get(at) else {
        return Vec::new();
    };
    at += 1;
    let mut out = Vec::new();
    for _ in 0..count {
        let Some(start) = data.get(at..at + 8) else {
            break;
        };
        let start = u64::from_be_bytes(start.try_into().unwrap());
        let Some(&len) = data.get(at + 8) else { break };
        let Some(title) = data.get(at + 9..at + 9 + len as usize) else {
            break;
        };
        out.push(Chapter {
            title: String::from_utf8_lossy(title).trim().to_string(),
            start_secs: start as f64 / 10_000_000.0,
        });
        at += 9 + len as usize;
    }
    out
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn be64(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

struct Track<'a> {
    id: u32,
    chap_refs: Vec<u32>,
    handler: [u8; 4],
    timescale: u32,
    stbl: &'a [u8],
}

fn track(trak: &[u8]) -> Option<Track<'_>> {
    let tkhd = child(trak, &[b"tkhd"])?;
    let id = if tkhd.first() == Some(&1) {
        be32(tkhd, 20)?
    } else {
        be32(tkhd, 12)?
    };
    let chap_refs = child(trak, &[b"tref", b"chap"])
        .map(|d| {
            d.chunks_exact(4)
                .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
                .collect()
        })
        .unwrap_or_default();
    let mdhd = child(trak, &[b"mdia", b"mdhd"])?;
    let timescale = if mdhd.first() == Some(&1) {
        be32(mdhd, 20)?
    } else {
        be32(mdhd, 12)?
    };
    let hdlr = child(trak, &[b"mdia", b"hdlr"])?;
    let handler: [u8; 4] = hdlr.get(8..12)?.try_into().ok()?;
    let stbl = child(trak, &[b"mdia", b"minf", b"stbl"])?;
    Some(Track {
        id,
        chap_refs,
        handler,
        timescale,
        stbl,
    })
}

/// QuickTime chapters: a text track referenced by the audio track's `tref/chap`;
/// each sample is one chapter title, its time is the sum of earlier durations.
fn text_track_chapters<R: Read + Seek>(moov: &[u8], r: &mut R) -> anyhow::Result<Vec<Chapter>> {
    let tracks: Vec<Track> = children(moov)
        .into_iter()
        .filter(|(k, _)| k == b"trak")
        .filter_map(|(_, t)| track(t))
        .collect();
    let referenced: Vec<u32> = tracks.iter().flat_map(|t| t.chap_refs.clone()).collect();
    let Some(text) = tracks
        .iter()
        .find(|t| referenced.contains(&t.id))
        .or_else(|| tracks.iter().find(|t| &t.handler == b"text"))
    else {
        return Ok(Vec::new());
    };
    if text.timescale == 0 {
        return Ok(Vec::new());
    }
    let stbl = text.stbl;
    let starts = sample_starts(stbl).unwrap_or_default();
    let offsets = sample_offsets(stbl).unwrap_or_default();
    let mut out = Vec::new();
    for (start, (offset, size)) in starts.iter().zip(offsets).take(MAX_CHAPTERS) {
        let title = if size >= 2 {
            r.seek(SeekFrom::Start(offset))?;
            let data = read_exact_vec(r, u64::from(size.min(1024)))?;
            let len = u16::from_be_bytes([data[0], data[1]]) as usize;
            String::from_utf8_lossy(data.get(2..2 + len).unwrap_or(&data[2..]))
                .trim()
                .to_string()
        } else {
            String::new()
        };
        out.push(Chapter {
            title,
            start_secs: *start as f64 / f64::from(text.timescale),
        });
    }
    Ok(out)
}

/// Start time of each sample from `stts` (runs of equal durations).
fn sample_starts(stbl: &[u8]) -> Option<Vec<u64>> {
    let stts = child(stbl, &[b"stts"])?;
    let n = be32(stts, 4)? as usize;
    let mut out = Vec::new();
    let mut t = 0u64;
    for i in 0..n {
        let count = be32(stts, 8 + i * 8)?;
        let delta = be32(stts, 12 + i * 8)?;
        for _ in 0..count.min(MAX_CHAPTERS as u32) {
            out.push(t);
            t += u64::from(delta);
        }
        if out.len() >= MAX_CHAPTERS {
            break;
        }
    }
    Some(out)
}

/// File offset and size of each sample from `stsz`, `stsc` and `stco`/`co64`.
fn sample_offsets(stbl: &[u8]) -> Option<Vec<(u64, u32)>> {
    let stsz = child(stbl, &[b"stsz"])?;
    let fixed = be32(stsz, 4)?;
    let count = (be32(stsz, 8)? as usize).min(MAX_CHAPTERS);
    let sizes: Vec<u32> = (0..count)
        .map(|i| {
            if fixed != 0 {
                Some(fixed)
            } else {
                be32(stsz, 12 + i * 4)
            }
        })
        .collect::<Option<_>>()?;
    let chunks: Vec<u64> = if let Some(stco) = child(stbl, &[b"stco"]) {
        let n = be32(stco, 4)? as usize;
        (0..n.min(MAX_CHAPTERS))
            .map(|i| be32(stco, 8 + i * 4).map(u64::from))
            .collect::<Option<_>>()?
    } else {
        let co64 = child(stbl, &[b"co64"])?;
        let n = be32(co64, 4)? as usize;
        (0..n.min(MAX_CHAPTERS))
            .map(|i| be64(co64, 8 + i * 8))
            .collect::<Option<_>>()?
    };
    // stsc: runs of (first chunk, samples per chunk), 1-based chunks.
    let stsc = child(stbl, &[b"stsc"])?;
    let runs = be32(stsc, 4)? as usize;
    let runs: Vec<(usize, usize)> = (0..runs)
        .map(|i| {
            Some((
                be32(stsc, 8 + i * 12)? as usize,
                be32(stsc, 12 + i * 12)? as usize,
            ))
        })
        .collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(count);
    let mut sample = 0;
    for (ci, &chunk_off) in chunks.iter().enumerate() {
        let per = runs
            .iter()
            .rev()
            .find(|(first, _)| *first <= ci + 1)
            .map_or(1, |r| r.1);
        let mut off = chunk_off;
        for _ in 0..per {
            if sample >= count {
                return Some(out);
            }
            out.push((off, sizes[sample]));
            off += u64::from(sizes[sample]);
            sample += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(id: &[u8; 4], body: &[u8], version: u8) -> Vec<u8> {
        let mut f = id.to_vec();
        let len = body.len() as u32;
        if version == 4 {
            f.extend([
                (len >> 21) as u8 & 0x7f,
                (len >> 14) as u8 & 0x7f,
                (len >> 7) as u8 & 0x7f,
                len as u8 & 0x7f,
            ]);
        } else {
            f.extend(len.to_be_bytes());
        }
        f.extend([0, 0]);
        f.extend(body);
        f
    }

    fn id3_with_chapters(version: u8, chapters: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut frames = Vec::new();
        frames.extend(frame(b"TIT2", b"\x03Show title", version));
        for (id, start, title) in chapters {
            let mut body = id.as_bytes().to_vec();
            body.push(0);
            body.extend(start.to_be_bytes());
            body.extend((start + 1000).to_be_bytes());
            body.extend([0xff; 8]);
            body.extend(frame(b"TIT2", title, version));
            frames.extend(frame(b"CHAP", &body, version));
        }
        let len = frames.len() as u32;
        let mut tag = b"ID3".to_vec();
        tag.extend([version, 0, 0]);
        tag.extend([
            (len >> 21) as u8 & 0x7f,
            (len >> 14) as u8 & 0x7f,
            (len >> 7) as u8 & 0x7f,
            len as u8 & 0x7f,
        ]);
        tag.extend(frames);
        tag.extend([0xff, 0xfb, 0x90, 0x00]);
        tag
    }

    #[test]
    fn id3_chap_frames_in_v3_and_v4() {
        for version in [3, 4] {
            let utf16: Vec<u8> = [1u8, 0xff, 0xfe]
                .into_iter()
                .chain("Глава".encode_utf16().flat_map(|u| u.to_le_bytes()))
                .collect();
            let data = id3_with_chapters(
                version,
                &[
                    ("ch1", 61_500, b"\x03Second"),
                    ("ch0", 0, b"\x00Intro"),
                    ("ch2", 120_000, &utf16),
                ],
            );
            let list = read(&mut Cursor::new(data)).unwrap();
            assert_eq!(
                list,
                vec![
                    Chapter {
                        title: "Intro".into(),
                        start_secs: 0.0
                    },
                    Chapter {
                        title: "Second".into(),
                        start_secs: 61.5
                    },
                    Chapter {
                        title: "Глава".into(),
                        start_secs: 120.0
                    },
                ],
                "ID3v2.{version}"
            );
        }
    }

    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }

    #[test]
    fn nero_chapters_in_mp4() {
        let mut chpl = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
        for (start, title) in [(0u64, "One"), (905_000_000u64, "Two")] {
            chpl.extend(start.to_be_bytes());
            chpl.push(title.len() as u8);
            chpl.extend(title.as_bytes());
        }
        let moov = mp4_box(b"moov", &mp4_box(b"udta", &mp4_box(b"chpl", &chpl)));
        let mut file = mp4_box(b"ftyp", b"M4B \0\0\0\0");
        file.extend(mp4_box(b"mdat", &[0; 64]));
        file.extend(moov);
        let list = read(&mut Cursor::new(file)).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].title, "Two");
        assert!((list[1].start_secs - 90.5).abs() < 1e-9);
    }

    fn full(kind: &[u8; 4], fields: &[u32]) -> Vec<u8> {
        let body: Vec<u8> = [0u32]
            .iter()
            .chain(fields)
            .flat_map(|v| v.to_be_bytes())
            .collect();
        mp4_box(kind, &body)
    }

    #[test]
    fn quicktime_chapter_text_track() {
        // mdat holds two text samples: u16 length + title.
        let ftyp = mp4_box(b"ftyp", b"M4A \0\0\0\0");
        let samples: Vec<u8> = [&b"\0\x05Start"[..], &b"\0\x06Middle"[..]].concat();
        let mdat = mp4_box(b"mdat", &samples);
        let first = (ftyp.len() + 8) as u32;

        let audio_trak = mp4_box(
            b"trak",
            &[
                full(b"tkhd", &[0, 0, 1, 0, 0]),
                mp4_box(b"tref", &mp4_box(b"chap", &2u32.to_be_bytes())),
                mp4_box(
                    b"mdia",
                    &[
                        full(b"mdhd", &[0, 0, 44100, 0]),
                        full(b"hdlr", &[0, u32::from_be_bytes(*b"soun")]),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        );
        let stbl = [
            full(b"stts", &[2, 1, 30_000, 1, 1]),
            full(b"stsz", &[0, 2, 7, 8]),
            full(b"stsc", &[1, 1, 2, 1]),
            full(b"stco", &[1, first]),
        ]
        .concat();
        let text_trak = mp4_box(
            b"trak",
            &[
                full(b"tkhd", &[0, 0, 2, 0, 0]),
                mp4_box(
                    b"mdia",
                    &[
                        full(b"mdhd", &[0, 0, 1000, 0]),
                        full(b"hdlr", &[0, u32::from_be_bytes(*b"text")]),
                        mp4_box(b"minf", &mp4_box(b"stbl", &stbl)),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        );
        let mut file = ftyp;
        file.extend(mdat);
        file.extend(mp4_box(b"moov", &[audio_trak, text_trak].concat()));
        let list = read(&mut Cursor::new(file)).unwrap();
        assert_eq!(
            list,
            vec![
                Chapter {
                    title: "Start".into(),
                    start_secs: 0.0
                },
                Chapter {
                    title: "Middle".into(),
                    start_secs: 30.0
                },
            ]
        );
    }

    #[test]
    fn plain_files_have_no_chapters() {
        assert!(
            read(&mut Cursor::new(vec![0xff, 0xfb, 0x90, 0, 1, 2]))
                .unwrap()
                .is_empty()
        );
        assert!(read(&mut Cursor::new(Vec::new())).unwrap().is_empty());
    }

    #[test]
    fn chapter_around_a_position() {
        let list = vec![
            Chapter {
                title: "a".into(),
                start_secs: 0.0,
            },
            Chapter {
                title: "b".into(),
                start_secs: 100.0,
            },
        ];
        assert_eq!(around(&list, 50.0), Some((0, Some(100.0))));
        assert_eq!(around(&list, 150.0), Some((1, None)));
        assert_eq!(around(&[], 1.0), None);
    }
}

//! Radio playback.
//!
//! Network and decoding run on their own thread and fill a ring buffer; the
//! audio callback only reads from it, so a slow connection gives a moment of
//! silence instead of a stalled audio device. Live radio has no real pause:
//! stopping drops the connection, playing again reconnects.

use crate::icy::IcyReader;
use crate::radio::{self, Station};
use rodio::{ChannelCount, Decoder, Player, SampleRate, Source};
use serde::Serialize;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const RECONNECT_ATTEMPTS: u32 = 3;
const BUFFER_SECONDS: usize = 4;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Connecting,
    Playing,
    Error,
}

#[derive(Serialize, Clone, Debug)]
pub struct PlayerState {
    pub status: Status,
    pub station: Option<Station>,
    /// Current track from ICY metadata, if the station sends it.
    pub title: Option<String>,
    pub error: Option<String>,
    pub volume: f32,
}

type OnChange = Arc<dyn Fn(PlayerState) + Send + Sync>;

enum Cmd {
    Play(Station),
    Stop,
    Volume(f32),
}

/// Cheap to clone; all clones talk to the same audio thread.
#[derive(Clone)]
pub struct PlayerHandle {
    tx: Sender<Cmd>,
    state: Arc<Mutex<PlayerState>>,
}

impl PlayerHandle {
    pub fn spawn(volume: f32, on_change: OnChange) -> Self {
        let state = Arc::new(Mutex::new(PlayerState {
            status: Status::Stopped,
            station: None,
            title: None,
            error: None,
            volume,
        }));
        let (tx, rx) = mpsc::channel();
        let shared = Shared {
            state: state.clone(),
            on_change,
        };
        thread::Builder::new()
            .name("audio".into())
            .spawn(move || audio_thread(rx, shared))
            .expect("spawn audio thread");
        Self { tx, state }
    }

    pub fn play(&self, station: Station) {
        let _ = self.tx.send(Cmd::Play(station));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    pub fn set_volume(&self, v: f32) {
        let _ = self.tx.send(Cmd::Volume(v.clamp(0.0, 1.0)));
    }

    pub fn state(&self) -> PlayerState {
        self.state.lock().unwrap().clone()
    }

    /// Stop if something is playing, otherwise (re)start the given station.
    pub fn toggle(&self, fallback: Option<Station>) {
        let s = self.state();
        match s.status {
            Status::Playing | Status::Connecting => self.stop(),
            Status::Stopped | Status::Error => {
                if let Some(st) = s.station.or(fallback) {
                    self.play(st);
                }
            }
        }
    }
}

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<PlayerState>>,
    on_change: OnChange,
}

impl Shared {
    fn update(&self, f: impl FnOnce(&mut PlayerState)) {
        let snapshot = {
            let mut s = self.state.lock().unwrap();
            f(&mut s);
            s.clone()
        };
        (self.on_change)(snapshot);
    }
}

struct Session {
    cancel: Arc<AtomicBool>,
    player: Arc<Player>,
}

impl Session {
    fn end(self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.player.stop();
    }
}

fn audio_thread(rx: Receiver<Cmd>, shared: Shared) {
    // The device sink must live on this thread for as long as we play.
    let mut sink = match rodio::DeviceSinkBuilder::open_default_sink() {
        Ok(s) => s,
        Err(e) => {
            shared.update(|s| {
                s.status = Status::Error;
                s.error = Some(format!("Нет аудиоустройства: {e}"));
            });
            return;
        }
    };
    sink.log_on_drop(false);
    let mut session: Option<Session> = None;

    for cmd in rx {
        match cmd {
            Cmd::Play(station) => {
                if let Some(old) = session.take() {
                    old.end();
                }
                let player = Arc::new(Player::connect_new(sink.mixer()));
                player.set_volume(shared.state.lock().unwrap().volume);
                let cancel = Arc::new(AtomicBool::new(false));
                shared.update(|s| {
                    s.status = Status::Connecting;
                    s.station = Some(station.clone());
                    s.title = None;
                    s.error = None;
                });
                let (p, c, sh) = (player.clone(), cancel.clone(), shared.clone());
                thread::Builder::new()
                    .name("stream".into())
                    .spawn(move || stream_thread(station, p, c, sh))
                    .expect("spawn stream thread");
                session = Some(Session { cancel, player });
            }
            Cmd::Stop => {
                if let Some(old) = session.take() {
                    old.end();
                }
                shared.update(|s| {
                    s.status = Status::Stopped;
                    s.title = None;
                    s.error = None;
                });
            }
            Cmd::Volume(v) => {
                if let Some(sess) = &session {
                    sess.player.set_volume(v);
                }
                shared.update(|s| s.volume = v);
            }
        }
    }
}

fn stream_thread(station: Station, player: Arc<Player>, cancel: Arc<AtomicBool>, shared: Shared) {
    thread::spawn({
        let id = station.id.clone();
        move || radio::count_click(&id)
    });

    let mut attempts = 0;
    loop {
        let result = play_once(&station, &player, &cancel, &shared);
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        // A stream that played for a while and dropped gets a fresh set of retries.
        let (msg, played) = match result {
            Ok(played) => ("Поток оборвался".to_string(), played),
            Err(e) => (e.to_string(), false),
        };
        attempts = if played { 1 } else { attempts + 1 };
        log::warn!("{}: {msg} (attempt {attempts})", station.name);
        if attempts > RECONNECT_ATTEMPTS {
            shared.update(|s| {
                s.status = Status::Error;
                s.error = Some(msg);
            });
            return;
        }
        shared.update(|s| s.status = Status::Connecting);
        thread::sleep(Duration::from_secs(2));
        if cancel.load(Ordering::SeqCst) {
            return;
        }
    }
}

/// Plays until the stream ends, fails or is cancelled. `Ok(true)` means audio was played.
fn play_once(
    station: &Station,
    player: &Player,
    cancel: &AtomicBool,
    shared: &Shared,
) -> anyhow::Result<bool> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(radio::USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(8)))
        .build()
        .into();
    let resp = agent.get(&station.url).header("Icy-MetaData", "1").call()?;
    let metaint = resp
        .headers()
        .get("icy-metaint")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);

    let title_shared = shared.clone();
    let reader = IcyReader::new(resp.into_body().into_reader(), metaint, move |title| {
        title_shared.update(|s| s.title = Some(title));
    });
    let decoder = Decoder::builder()
        .with_data(NoSeek::new(reader))
        .with_hint(&codec_hint(&station.codec))
        .with_seekable(false)
        .build()
        .map_err(|e| anyhow::anyhow!("Не удалось декодировать поток: {e}"))?;

    let channels = decoder.channels();
    let rate = decoder.sample_rate();
    let capacity = rate.get() as usize * channels.get() as usize * BUFFER_SECONDS;
    let (mut producer, consumer) = rtrb::RingBuffer::new(capacity);
    let finished = Arc::new(AtomicBool::new(false));
    player.append(RingSource {
        consumer,
        channels,
        rate,
        finished: finished.clone(),
    });

    let mut played = false;
    for sample in decoder {
        loop {
            if cancel.load(Ordering::SeqCst) {
                finished.store(true, Ordering::SeqCst);
                return Ok(played);
            }
            match producer.push(sample) {
                Ok(()) => break,
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
        if !played && producer.slots() < capacity / 2 {
            played = true;
            shared.update(|s| s.status = Status::Playing);
        }
    }
    finished.store(true, Ordering::SeqCst);
    Ok(played)
}

fn codec_hint(codec: &str) -> String {
    match codec.to_uppercase().as_str() {
        "OGG" => "ogg".into(),
        "FLAC" => "flac".into(),
        "AAC" => "aac".into(),
        _ => "mp3".into(),
    }
}

/// rodio wants `Read + Seek`; a live stream can't seek, and the decoder is told so.
struct NoSeek<R> {
    inner: Mutex<R>,
    pos: u64,
}

impl<R> NoSeek<R> {
    fn new(inner: R) -> Self {
        Self {
            inner: Mutex::new(inner),
            pos: 0,
        }
    }
}

impl<R: Read> Read for NoSeek<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.get_mut().unwrap().read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R> Seek for NoSeek<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match pos {
            SeekFrom::Current(0) => Ok(self.pos),
            _ => Err(io::Error::new(io::ErrorKind::Unsupported, "live stream")),
        }
    }
}

/// Reads decoded samples from the ring; plays silence while the network catches up.
struct RingSource {
    consumer: rtrb::Consumer<f32>,
    channels: ChannelCount,
    rate: SampleRate,
    finished: Arc<AtomicBool>,
}

impl Iterator for RingSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        match self.consumer.pop() {
            Ok(s) => Some(s),
            Err(_) if self.finished.load(Ordering::SeqCst) => None,
            Err(_) => Some(0.0),
        }
    }
}

impl Source for RingSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        self.channels
    }
    fn sample_rate(&self) -> SampleRate {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZero;

    #[test]
    fn no_seek_reports_position_and_refuses_seeks() {
        let mut r = NoSeek::new(&b"hello"[..]);
        let mut buf = [0u8; 3];
        r.read_exact(&mut buf).unwrap();
        assert_eq!(r.stream_position().unwrap(), 3);
        assert!(r.seek(SeekFrom::Start(0)).is_err());
    }

    #[test]
    fn ring_source_fills_gaps_with_silence_and_ends_when_finished() {
        let (mut p, consumer) = rtrb::RingBuffer::new(4);
        let finished = Arc::new(AtomicBool::new(false));
        let mut src = RingSource {
            consumer,
            channels: NonZero::new(2).unwrap(),
            rate: NonZero::new(44_100).unwrap(),
            finished: finished.clone(),
        };
        p.push(0.5).unwrap();
        assert_eq!(src.next(), Some(0.5));
        assert_eq!(src.next(), Some(0.0));
        p.push(0.25).unwrap();
        finished.store(true, Ordering::SeqCst);
        assert_eq!(src.next(), Some(0.25));
        assert_eq!(src.next(), None);
    }

    #[test]
    fn codec_hints() {
        assert_eq!(codec_hint("MP3"), "mp3");
        assert_eq!(codec_hint("aac"), "aac");
        assert_eq!(codec_hint("OGG"), "ogg");
        assert_eq!(codec_hint("unknown"), "mp3");
    }
}

//! Radio playback.
//!
//! Network and decoding run on their own thread and fill a ring buffer; the
//! audio callback only reads from it, so a slow connection gives a moment of
//! silence instead of a stalled audio device. Live radio has no real pause:
//! stopping drops the connection, playing again reconnects.
//!
//! The same audio thread also runs the ambient mix and the pomodoro chime, so
//! they share one output device with the radio.

use crate::ambient::{AmbientControls, AmbientMix, Chime, ChimeKind};
use crate::analyzer::{Tap, TapWriter};
use crate::dsp::{Gain, Smoother};
use crate::eq::{EqControls, Equalizer};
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
/// A stream that sends nothing for this long is treated as dropped and reconnected.
const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Radio ducking (breaks, sleep fade) glides over about this many seconds.
const RADIO_GAIN_GLIDE_S: f32 = 0.7;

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
    Chime(ChimeKind),
}

/// Cheap to clone; all clones talk to the same audio thread.
#[derive(Clone)]
pub struct PlayerHandle {
    tx: Sender<Cmd>,
    state: Arc<Mutex<PlayerState>>,
    radio_gain: Gain,
    ambient: AmbientControls,
    eq: EqControls,
    radio_tap: Tap,
    ambient_tap: Tap,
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
        let radio_gain = Gain::new(1.0);
        let ambient = AmbientControls::new();
        let eq = EqControls::default();
        let (radio_tap, ambient_tap) = (Tap::new(), Tap::new());
        let shared = Shared {
            state: state.clone(),
            on_change,
            radio_gain: radio_gain.clone(),
            eq: eq.clone(),
            tap: radio_tap.clone(),
        };
        let mix = AmbientMix::new(&ambient).with_tap(&ambient_tap);
        thread::Builder::new()
            .name("audio".into())
            .spawn(move || audio_thread(rx, shared, mix))
            .expect("spawn audio thread");
        Self {
            tx,
            state,
            radio_gain,
            ambient,
            eq,
            radio_tap,
            ambient_tap,
        }
    }

    pub fn eq(&self) -> &EqControls {
        &self.eq
    }

    /// Copies of what the radio and the ambient mix are playing, for the spectrum.
    pub fn taps(&self) -> Vec<Tap> {
        vec![self.radio_tap.clone(), self.ambient_tap.clone()]
    }

    /// Extra radio gain on top of the volume: ducking on breaks, the sleep fade.
    pub fn set_radio_gain(&self, g: f32) {
        self.radio_gain.set(g);
    }

    pub fn ambient(&self) -> &AmbientControls {
        &self.ambient
    }

    pub fn chime(&self, kind: ChimeKind) {
        let _ = self.tx.send(Cmd::Chime(kind));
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
    radio_gain: Gain,
    eq: EqControls,
    tap: Tap,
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

fn audio_thread(rx: Receiver<Cmd>, shared: Shared, ambient: AmbientMix) {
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
    // Always running; it outputs silence and skips work while every level is zero.
    sink.mixer().add(ambient);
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
            Cmd::Chime(kind) => sink.mixer().add(Chime::new(kind)),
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
    let resp = stream_agent(STREAM_READ_TIMEOUT)
        .get(&station.url)
        .header("Icy-MetaData", "1")
        .call()?;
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
        smooth: Smoother::new(
            shared.radio_gain.get(),
            (rate.get() * u32::from(channels.get())) as f32,
            RADIO_GAIN_GLIDE_S,
        ),
        gain: shared.radio_gain.clone(),
        eq: Equalizer::new(shared.eq.clone(), rate.get(), channels.get()),
        tap: shared.tap.writer(rate.get(), channels.get()),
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

/// No total timeout (a stream never ends), but a silent server must not hang us forever.
fn stream_agent(read_timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(radio::USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(8)))
        .timeout_per_read(Some(read_timeout))
        .build()
        .into()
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
    gain: Gain,
    smooth: Smoother,
    eq: Equalizer,
    tap: TapWriter,
}

impl Iterator for RingSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let g = self.smooth.next(self.gain.get());
        let s = match self.consumer.pop() {
            Ok(s) => s,
            Err(_) if self.finished.load(Ordering::SeqCst) => return None,
            Err(_) => 0.0,
        };
        let out = self.eq.process(s) * g;
        self.tap.push(out);
        Some(out)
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
            gain: Gain::new(1.0),
            smooth: Smoother::new(1.0, 88_200.0, 0.7),
            eq: Equalizer::new(EqControls::default(), 44_100, 2),
            tap: Tap::new().writer(44_100, 2),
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
    fn ring_source_glides_to_new_gain() {
        let (mut p, consumer) = rtrb::RingBuffer::new(400_000);
        let gain = Gain::new(1.0);
        let mut src = RingSource {
            consumer,
            channels: NonZero::new(2).unwrap(),
            rate: NonZero::new(44_100).unwrap(),
            finished: Arc::new(AtomicBool::new(false)),
            gain: gain.clone(),
            smooth: Smoother::new(1.0, 88_200.0, 0.7),
            eq: Equalizer::new(EqControls::default(), 44_100, 2),
            tap: Tap::new().writer(44_100, 2),
        };
        for _ in 0..400_000 {
            p.push(0.5).unwrap(); // below the EQ limiter knee
        }
        gain.set(0.15);
        let first = src.next().unwrap();
        assert!(first > 0.495, "no jump: {first}");
        // Four seconds is almost six time constants.
        let later = src.nth(88_200 * 4).unwrap();
        assert!((later - 0.075).abs() < 0.005, "{later}");
    }

    #[test]
    fn stalled_stream_times_out_instead_of_hanging() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = conn.read(&mut req);
            conn.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: audio/mpeg\r\n\r\nabc")
                .unwrap();
            thread::sleep(Duration::from_secs(3));
        });

        let resp = stream_agent(Duration::from_millis(300))
            .get(&url)
            .call()
            .unwrap();
        let mut body = resp.into_body().into_reader();
        let start = Instant::now();
        let mut buf = Vec::new();
        let result = body.read_to_end(&mut buf);
        assert!(result.is_err(), "stall must surface as an error");
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        server.join().unwrap();
    }

    #[test]
    fn codec_hints() {
        assert_eq!(codec_hint("MP3"), "mp3");
        assert_eq!(codec_hint("aac"), "aac");
        assert_eq!(codec_hint("OGG"), "ogg");
        assert_eq!(codec_hint("unknown"), "mp3");
    }
}

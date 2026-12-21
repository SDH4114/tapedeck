//! Playback of radio stations and of episodes (podcasts, audiobook chapters,
//! downloads).
//!
//! Network and decoding run on their own thread and fill a ring buffer; the
//! audio callback only reads from it, so a slow connection gives a moment of
//! silence instead of a stalled audio device. Live radio has no real pause:
//! stopping drops the connection, playing again reconnects. Episodes pause the
//! same way, but remember the position and resume from it with a ranged request.
//!
//! The same audio thread also runs the ambient mix and the pomodoro chime, so
//! they share one output device with the radio.

use crate::ambient::{AmbientControls, AmbientMix, Chime, ChimeKind};
use crate::analyzer::{Tap, TapWriter};
use crate::chapters::{self, Chapter};
use crate::dsp::{Gain, SharedF32, Smoother};
use crate::eq::{EqControls, Equalizer};
use crate::icy::IcyReader;
use crate::radio::{self, Station};
use crate::remote::HttpFile;
use crate::shelf::{Episode, ShowKind};
use crate::stretch::Stretch;
use rodio::{ChannelCount, Decoder, Player, SampleRate, Source};
use serde::Serialize;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const RECONNECT_ATTEMPTS: u32 = 3;
const BUFFER_SECONDS: usize = 4;
/// A stream that sends nothing for this long is treated as dropped and reconnected.
const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Radio ducking (breaks, sleep fade) glides over about this many seconds.
const RADIO_GAIN_GLIDE_S: f32 = 0.7;
/// How often the playing position is reported while an episode plays.
const POSITION_EVERY: Duration = Duration::from_millis(500);
/// How long the decoder waits for the audio callback to drop the queue.
const FLUSH_WAIT: Duration = Duration::from_millis(300);
/// An episode that stops this far before its known end has failed, not finished.
const EARLY_END_SECS: f64 = 10.0;
/// Below about −50 dBFS counts as silence when trimming pauses.
const SILENCE_LEVEL: f32 = 0.003;
/// Pauses are shortened to this, not removed: speech needs some air.
const SILENCE_KEEP_S: f64 = 0.35;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Connecting,
    Playing,
    /// Only episodes pause; the position is kept.
    Paused,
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
    /// What plays instead of a station; one of `station` and `episode` is set.
    pub episode: Option<Episode>,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    /// The episode played to its end (not stopped or paused).
    pub ended: bool,
    /// Chapter marks inside the episode file, if it has any.
    pub chapters: Vec<Chapter>,
    /// Playback speed of episodes (music and radio always play at 1).
    pub speed: f32,
}

impl PlayerState {
    pub fn is_active(&self) -> bool {
        matches!(self.status, Status::Playing | Status::Connecting)
    }
}

type OnChange = Arc<dyn Fn(PlayerState) + Send + Sync>;

enum Cmd {
    Play(Station),
    PlayEpisode(Episode, f64),
    Pause,
    Seek(f64),
    Stop,
    Volume(f32),
    Chime(ChimeKind),
    /// Sends a state the handle changed itself (speed) to the UI.
    Notify(Box<PlayerState>),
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
    speed: SharedF32,
    trim_silence: Arc<AtomicBool>,
}

impl PlayerHandle {
    pub fn spawn(volume: f32, on_change: OnChange) -> Self {
        let state = Arc::new(Mutex::new(PlayerState {
            status: Status::Stopped,
            station: None,
            title: None,
            error: None,
            volume,
            episode: None,
            position_secs: 0.0,
            duration_secs: None,
            ended: false,
            chapters: Vec::new(),
            speed: 1.0,
        }));
        let (tx, rx) = mpsc::channel();
        let speed = SharedF32::new(1.0);
        let trim_silence = Arc::new(AtomicBool::new(false));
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
            speed: speed.clone(),
            trim_silence: trim_silence.clone(),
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
            speed,
            trim_silence,
        }
    }

    /// Takes effect at once, also in the middle of an episode.
    pub fn set_speed(&self, speed: f32) {
        let speed = speed.clamp(crate::stretch::MIN_SPEED, crate::stretch::MAX_SPEED);
        self.speed.set(speed);
        let snapshot = {
            let mut s = self.state.lock().unwrap();
            s.speed = speed;
            s.clone()
        };
        let _ = self.tx.send(Cmd::Notify(Box::new(snapshot)));
    }

    pub fn set_trim_silence(&self, on: bool) {
        self.trim_silence.store(on, Ordering::SeqCst);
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

    /// Starts an episode at `start_secs`.
    pub fn play_episode(&self, episode: Episode, start_secs: f64) {
        let _ = self.tx.send(Cmd::PlayEpisode(episode, start_secs.max(0.0)));
    }

    pub fn pause(&self) {
        let _ = self.tx.send(Cmd::Pause);
    }

    /// Jumps to a position in the current episode; does nothing for radio.
    pub fn seek(&self, secs: f64) {
        let _ = self.tx.send(Cmd::Seek(secs));
    }

    /// Relative jump in the current episode, clamped to its length.
    pub fn skip(&self, delta_secs: f64) {
        let s = self.state();
        if s.episode.is_some() {
            self.seek(s.position_secs + delta_secs);
        }
    }

    pub fn set_volume(&self, v: f32) {
        let _ = self.tx.send(Cmd::Volume(v.clamp(0.0, 1.0)));
    }

    pub fn state(&self) -> PlayerState {
        self.state.lock().unwrap().clone()
    }

    /// Pause or stop what plays, otherwise resume the episode or (re)start the
    /// station; with nothing loaded, start the fallback station.
    pub fn toggle(&self, fallback: Option<Station>) {
        let s = self.state();
        if s.is_active() {
            if s.episode.is_some() {
                self.pause();
            } else {
                self.stop();
            }
        } else if let Some(ep) = s.episode {
            let at = if s.ended { 0.0 } else { s.position_secs };
            self.play_episode(ep, at);
        } else if let Some(st) = s.station.or(fallback) {
            self.play(st);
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
    speed: SharedF32,
    trim_silence: Arc<AtomicBool>,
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
                    s.episode = None;
                    s.position_secs = 0.0;
                    s.duration_secs = None;
                    s.ended = false;
                    s.chapters.clear();
                });
                let (p, c, sh) = (player.clone(), cancel.clone(), shared.clone());
                thread::Builder::new()
                    .name("stream".into())
                    .spawn(move || stream_thread(station, p, c, sh))
                    .expect("spawn stream thread");
                session = Some(Session { cancel, player });
            }
            Cmd::PlayEpisode(episode, start) => {
                if let Some(old) = session.take() {
                    old.end();
                }
                session = Some(start_episode(&sink, &shared, episode, start));
            }
            Cmd::Seek(secs) => {
                let s = shared.state.lock().unwrap().clone();
                let active = s.is_active();
                let Some(episode) = s.episode else { continue };
                let end = s.duration_secs.unwrap_or(f64::MAX);
                let to = secs.clamp(0.0, (end - 1.0).max(0.0));
                if active {
                    if let Some(old) = session.take() {
                        old.end();
                    }
                    session = Some(start_episode(&sink, &shared, episode, to));
                } else {
                    shared.update(|s| {
                        s.position_secs = to;
                        s.ended = false;
                    });
                }
            }
            // An episode keeps its place on stop: stopping it is pausing it.
            Cmd::Stop | Cmd::Pause => {
                if let Some(old) = session.take() {
                    old.end();
                }
                shared.update(|s| {
                    s.status = if s.episode.is_some() {
                        Status::Paused
                    } else {
                        Status::Stopped
                    };
                    s.title = None;
                    s.error = None;
                });
            }
            Cmd::Chime(kind) => sink.mixer().add(Chime::new(kind)),
            Cmd::Notify(state) => (shared.on_change)(*state),
            Cmd::Volume(v) => {
                if let Some(sess) = &session {
                    sess.player.set_volume(v);
                }
                shared.update(|s| s.volume = v);
            }
        }
    }
}

fn start_episode(
    sink: &rodio::MixerDeviceSink,
    shared: &Shared,
    episode: Episode,
    start: f64,
) -> Session {
    let player = Arc::new(Player::connect_new(sink.mixer()));
    player.set_volume(shared.state.lock().unwrap().volume);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut same = false;
    shared.update(|s| {
        same = s.episode.as_ref().is_some_and(|e| e.id == episode.id);
        s.status = Status::Connecting;
        s.station = None;
        s.title = None;
        s.error = None;
        if !same {
            s.duration_secs = episode.duration_secs;
            s.chapters.clear();
        }
        s.episode = Some(episode.clone());
        s.position_secs = start;
        s.ended = false;
    });
    // Seeks restart the session with the same episode: its chapters are known.
    // YouTube audio has no chapter marks.
    if !same && !matches!(episode.kind, ShowKind::Music | ShowKind::Youtube) {
        let (ep, sh) = (episode.clone(), shared.clone());
        let _ = thread::Builder::new()
            .name("chapters".into())
            .spawn(move || load_chapters(ep, sh));
    }
    let (p, c, sh) = (player.clone(), cancel.clone(), shared.clone());
    thread::Builder::new()
        .name("episode".into())
        .spawn(move || episode_thread(episode, start, p, c, sh))
        .expect("spawn episode thread");
    Session { cancel, player }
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
    let flush = Arc::new(AtomicBool::new(false));
    player.append(RingSource {
        consumer,
        channels,
        rate,
        finished: finished.clone(),
        flush: flush.clone(),
        sent: 0,
        silent: false,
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

trait ReadSeek: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

/// A local path or an http(s) address, with its size for seeking.
fn open_media(url: &str) -> anyhow::Result<(Box<dyn ReadSeek>, u64)> {
    if let Some(video_id) = url.strip_prefix("yt:") {
        let f = HttpFile::open_in_pieces(&crate::youtube::Resolver::global().url(video_id)?)?;
        let len = f.byte_len();
        Ok((Box::new(f), len))
    } else if url.starts_with("http://") || url.starts_with("https://") {
        let f = HttpFile::open(url)?;
        let len = f.byte_len();
        Ok((Box::new(f), len))
    } else {
        let f = std::fs::File::open(url)
            .map_err(|e| anyhow::anyhow!("Файл недоступен ({url}): {e}"))?;
        let len = f.metadata()?.len();
        Ok((Box::new(f), len))
    }
}

/// Container hint from the file name, so the probe picks the right format first.
fn file_hint(url: &str) -> &'static str {
    // YouTube audio is format 140 or another M4A.
    if url.starts_with("yt:") {
        return "mp4";
    }
    let path = url.split(['?', '#']).next().unwrap_or(url).to_lowercase();
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "m4a" | "m4b" | "mp4" | "aac" => "mp4",
        "ogg" | "oga" => "ogg",
        "flac" => "flac",
        "wav" => "wav",
        "aif" | "aiff" => "aiff",
        _ => "mp3",
    }
}

fn load_chapters(episode: Episode, shared: Shared) {
    let list = open_media(&episode.url).and_then(|(mut r, _)| chapters::read(&mut r));
    match list {
        Ok(list) if !list.is_empty() => shared.update(|s| {
            if s.episode.as_ref().is_some_and(|e| e.id == episode.id) {
                s.chapters = list;
            }
        }),
        Ok(_) => {}
        Err(e) => log::warn!("chapters of {}: {e}", episode.title),
    }
}

enum EpisodeEnd {
    Finished,
    Cancelled,
}

fn episode_thread(
    episode: Episode,
    start: f64,
    player: Arc<Player>,
    cancel: Arc<AtomicBool>,
    shared: Shared,
) {
    let mut attempts = 0;
    let mut from = start;
    loop {
        let result = play_episode_once(&episode, from, &player, &cancel, &shared);
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        let (position, duration) = {
            let s = shared.state.lock().unwrap();
            (s.position_secs, s.duration_secs)
        };
        let msg = match result {
            Ok(EpisodeEnd::Cancelled) => return,
            Ok(EpisodeEnd::Finished) if duration.is_none_or(|d| position >= d - EARLY_END_SECS) => {
                shared.update(|s| {
                    s.status = Status::Paused;
                    s.position_secs = s.duration_secs.unwrap_or(s.position_secs);
                    s.ended = true;
                });
                return;
            }
            Ok(EpisodeEnd::Finished) => "Файл оборвался".to_string(),
            Err(e) => e.to_string(),
        };
        // Progress since the last try earns a fresh set of retries.
        attempts = if position > from + 5.0 {
            1
        } else {
            attempts + 1
        };
        from = position;
        log::warn!("{}: {msg} (attempt {attempts})", episode.title);
        if attempts > RECONNECT_ATTEMPTS {
            shared.update(|s| {
                s.status = Status::Error;
                s.error = Some(msg);
            });
            return;
        }
        shared.update(|s| s.status = Status::Connecting);
        // A YouTube address may have expired or been revoked: only then get a
        // new one, which takes seconds.
        if let Some(video_id) = episode.url.strip_prefix("yt:") {
            let resolver = crate::youtube::Resolver::global();
            if attempts > 1 {
                resolver.forget(video_id);
            } else {
                resolver.forget_if_refused(video_id);
            }
        }
        thread::sleep(if attempts > 1 {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(300)
        });
        if cancel.load(Ordering::SeqCst) {
            return;
        }
    }
}

/// Decodes from `start` until the file ends or playback is cancelled, then waits
/// for the ring to drain so the last seconds are heard.
/// Samples waiting in the ring.
fn queued_samples(producer: &rtrb::Producer<f32>, capacity: usize) -> f64 {
    (capacity - producer.slots()) as f64
}

type MediaDecoder = Decoder<Box<dyn ReadSeek>>;

/// A decoder standing at `start`, the spot it really stands at, and the length
/// when the file's index tells it.
fn open_decoder(episode: &Episode, start: f64) -> anyhow::Result<(MediaDecoder, f64, Option<f64>)> {
    let cannot = |e| anyhow::anyhow!("Не удалось декодировать файл: {e}");
    let (mut reader, len) = open_media(&episode.url)?;
    if episode.url.starts_with("yt:") {
        match crate::fragments::open(reader, start)? {
            Ok(o) => {
                let mut decoder = Decoder::builder()
                    .with_data(Box::new(NoSeek::new(o.stream)) as Box<dyn ReadSeek>)
                    .with_seekable(false)
                    .with_hint("mp4")
                    .build()
                    .map_err(cannot)?;
                // The fragment begins up to ten seconds early: drop that part.
                let rate = f64::from(decoder.sample_rate().get());
                let early = ((start - o.start_secs).max(0.0) * rate) as usize;
                let samples = early * usize::from(decoder.channels().get());
                if samples > 0 {
                    decoder.by_ref().take(samples).for_each(drop);
                }
                let at = o.start_secs.max(start);
                return Ok((decoder, at, Some(o.duration_secs)));
            }
            Err(file) => reader = file,
        }
    }
    let mut decoder = Decoder::builder()
        .with_data(reader)
        .with_byte_len(len)
        .with_seekable(true)
        // Exact seeking in MP3 reads the file from the start; coarse jumps by bitrate.
        .with_coarse_seek(true)
        .with_hint(file_hint(&episode.url))
        .build()
        .map_err(cannot)?;
    let mut base = start;
    if start > 0.5
        && let Err(e) = decoder.try_seek(Duration::from_secs_f64(start))
    {
        log::warn!("seek to {start:.0}s failed, playing from the start: {e}");
        base = 0.0;
    }
    Ok((decoder, base, None))
}

fn play_episode_once(
    episode: &Episode,
    start: f64,
    player: &Player,
    cancel: &AtomicBool,
    shared: &Shared,
) -> anyhow::Result<EpisodeEnd> {
    let (mut decoder, base, known_duration) = open_decoder(episode, start)?;
    if cancel.load(Ordering::SeqCst) {
        return Ok(EpisodeEnd::Cancelled);
    }
    if let Some(total) =
        known_duration.or_else(|| decoder.total_duration().map(|d| d.as_secs_f64()))
    {
        shared.update(|s| s.duration_secs = Some(total));
    }
    let channels = decoder.channels();
    let rate = decoder.sample_rate();
    let per_sec = rate.get() as f64 * f64::from(channels.get());
    let capacity = rate.get() as usize * channels.get() as usize * BUFFER_SECONDS;
    let (mut producer, consumer) = rtrb::RingBuffer::new(capacity);
    let finished = Arc::new(AtomicBool::new(false));
    let flush = Arc::new(AtomicBool::new(false));
    player.append(RingSource {
        consumer,
        channels,
        rate,
        finished: finished.clone(),
        flush: flush.clone(),
        sent: 0,
        silent: false,
        smooth: Smoother::new(
            shared.radio_gain.get(),
            (rate.get() * u32::from(channels.get())) as f32,
            RADIO_GAIN_GLIDE_S,
        ),
        gain: shared.radio_gain.clone(),
        eq: Equalizer::new(shared.eq.clone(), rate.get(), channels.get()),
        tap: shared.tap.writer(rate.get(), channels.get()),
    });

    let music = episode.kind == ShowKind::Music;
    // Every file plays at the chosen speed, music too; only live radio has none.
    let speed_now = || f64::from(shared.speed.get());
    // Samples taken from the file (also the trimmed ones), so file time is
    // `consumed / per_sec`; what waits in the ring is output, worth `speed` each.
    let mut consumed: u64 = 0;
    let mut playing = false;
    let mut last_report = Instant::now();
    // File time of the first sample after the last seek; changes with a new speed.
    let base = std::cell::Cell::new(base);
    let heard = |consumed: u64, producer: &rtrb::Producer<f32>| {
        let queued = queued_samples(producer, capacity) * speed_now();
        base.get() + (consumed as f64 - queued).max(0.0) / per_sec
    };
    let report = |consumed: u64, producer: &rtrb::Producer<f32>, playing: &mut bool| {
        let pos = heard(consumed, producer);
        let first = !*playing && producer.slots() < capacity / 2;
        if first {
            *playing = true;
        }
        shared.update(|s| {
            s.position_secs = pos;
            if first {
                s.status = Status::Playing;
            }
        });
    };
    let push = |producer: &mut rtrb::Producer<f32>, sample: f32| -> bool {
        loop {
            if cancel.load(Ordering::SeqCst) {
                return false;
            }
            match producer.push(sample) {
                Ok(()) => return true,
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    };

    let n_ch = usize::from(channels.get());
    let keep_silent = (SILENCE_KEEP_S * f64::from(rate.get())) as u64;
    let mut frame: Vec<f32> = Vec::with_capacity(n_ch);
    let mut silent_frames: u64 = 0;
    let mut stretch: Option<Stretch> = None;
    let mut applied_speed = speed_now();
    while let Some(sample) = decoder.next() {
        frame.push(sample);
        if frame.len() < n_ch {
            continue;
        }
        let wanted = speed_now();
        if (wanted - applied_speed).abs() > 0.01 {
            // What is queued was made at the old speed: drop it and go on from
            // the spot being heard now, so the new speed starts right away.
            let pos = base.get()
                + (consumed as f64 - queued_samples(&producer, capacity) * applied_speed).max(0.0)
                    / per_sec;
            flush.store(true, Ordering::Release);
            let asked = Instant::now();
            while flush.load(Ordering::Acquire) && asked.elapsed() < FLUSH_WAIT {
                if cancel.load(Ordering::SeqCst) {
                    finished.store(true, Ordering::SeqCst);
                    return Ok(EpisodeEnd::Cancelled);
                }
                thread::sleep(Duration::from_millis(5));
            }
            // A file opened by its index is a stream: open it again at the spot.
            let moved = if known_duration.is_some() {
                open_decoder(episode, pos).map(|(d, _, _)| decoder = d)
            } else {
                decoder
                    .try_seek(Duration::from_secs_f64(pos))
                    .map_err(anyhow::Error::from)
            };
            match moved {
                Ok(()) => {
                    base.set(pos);
                    consumed = 0;
                    frame.clear();
                    stretch = None;
                    silent_frames = 0;
                    applied_speed = wanted;
                    continue;
                }
                // Not seekable: keep going; the new speed is heard after the buffer.
                Err(e) => log::warn!("seek for speed change: {e}"),
            }
            applied_speed = wanted;
        }
        consumed += n_ch as u64;
        let trim = !music && shared.trim_silence.load(Ordering::Relaxed);
        if trim && frame.iter().all(|x| x.abs() < SILENCE_LEVEL) {
            silent_frames += 1;
        } else {
            silent_frames = 0;
        }
        if silent_frames <= keep_silent {
            let speed = speed_now() as f32;
            if (speed - 1.0).abs() < 0.01 {
                stretch = None;
                for &x in &frame {
                    if !push(&mut producer, x) {
                        finished.store(true, Ordering::SeqCst);
                        return Ok(EpisodeEnd::Cancelled);
                    }
                }
            } else {
                let st = stretch.get_or_insert_with(|| Stretch::new(rate.get(), channels.get()));
                st.set_speed(speed);
                for &x in &frame {
                    st.push(x);
                }
                while let Some(y) = st.pop() {
                    if !push(&mut producer, y) {
                        finished.store(true, Ordering::SeqCst);
                        return Ok(EpisodeEnd::Cancelled);
                    }
                }
            }
        }
        frame.clear();
        if (!playing && producer.slots() < capacity / 2) || last_report.elapsed() >= POSITION_EVERY
        {
            report(consumed, &producer, &mut playing);
            last_report = Instant::now();
        }
    }
    finished.store(true, Ordering::SeqCst);
    // Short files may never fill half the ring.
    if !playing {
        playing = true;
        shared.update(|s| s.status = Status::Playing);
    }
    while !player.empty() {
        if cancel.load(Ordering::SeqCst) {
            return Ok(EpisodeEnd::Cancelled);
        }
        if last_report.elapsed() >= POSITION_EVERY {
            report(consumed, &producer, &mut playing);
            last_report = Instant::now();
        }
        thread::sleep(Duration::from_millis(50));
    }
    shared.update(|s| s.position_secs = heard(consumed, &producer));
    Ok(EpisodeEnd::Finished)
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
    /// Set by the decoder to throw away what is queued (a new speed must be
    /// heard at once, not after the buffer drains); cleared here when done.
    flush: Arc<AtomicBool>,
    /// Samples handed out, to keep channels in step after a flush.
    sent: u64,
    /// The current frame is silence (nothing was queued when it began).
    silent: bool,
    gain: Gain,
    smooth: Smoother,
    eq: Equalizer,
    tap: TapWriter,
}

impl Iterator for RingSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let g = self.smooth.next(self.gain.get());
        let n_ch = usize::from(self.channels.get());
        // Decide per frame, so an underrun or a flush never swaps the channels.
        if self.sent.is_multiple_of(n_ch as u64) {
            if self.flush.load(Ordering::Acquire) {
                let queued = self.consumer.slots();
                if let Ok(chunk) = self.consumer.read_chunk(queued) {
                    chunk.commit_all();
                }
                self.flush.store(false, Ordering::Release);
            }
            let whole = self.consumer.slots() >= n_ch;
            if !whole && self.finished.load(Ordering::SeqCst) {
                return None;
            }
            self.silent = !whole;
        }
        let s = if self.silent {
            0.0
        } else {
            self.consumer.pop().unwrap_or(0.0)
        };
        self.sent += 1;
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

    #[test]
    fn yt_hint_is_mp4() {
        assert_eq!(file_hint("yt:dQw4w9WgXcQ"), "mp4");
    }
    use std::num::NonZero;

    #[test]
    fn no_seek_reports_position_and_refuses_seeks() {
        let mut r = NoSeek::new(&b"hello"[..]);
        let mut buf = [0u8; 3];
        r.read_exact(&mut buf).unwrap();
        assert_eq!(r.stream_position().unwrap(), 3);
        assert!(r.seek(SeekFrom::Start(0)).is_err());
    }

    fn ring_source(
        consumer: rtrb::Consumer<f32>,
        finished: Arc<AtomicBool>,
        flush: Arc<AtomicBool>,
    ) -> RingSource {
        RingSource {
            consumer,
            channels: NonZero::new(2).unwrap(),
            rate: NonZero::new(44_100).unwrap(),
            finished,
            flush,
            sent: 0,
            silent: false,
            gain: Gain::new(1.0),
            smooth: Smoother::new(1.0, 88_200.0, 0.7),
            eq: Equalizer::new(EqControls::default(), 44_100, 2),
            tap: Tap::new().writer(44_100, 2),
        }
    }

    #[test]
    fn ring_source_fills_gaps_with_whole_silent_frames_and_ends_when_finished() {
        let (mut p, consumer) = rtrb::RingBuffer::new(8);
        let finished = Arc::new(AtomicBool::new(false));
        let mut src = ring_source(consumer, finished.clone(), Arc::new(AtomicBool::new(false)));
        p.push(0.5).unwrap();
        p.push(-0.5).unwrap();
        assert_eq!(src.next(), Some(0.5));
        assert_eq!(src.next(), Some(-0.5));
        // Half a frame queued: a silent frame instead, the left sample waits.
        p.push(0.25).unwrap();
        assert_eq!(src.next(), Some(0.0));
        p.push(-0.25).unwrap();
        assert_eq!(src.next(), Some(0.0));
        assert_eq!(src.next(), Some(0.25));
        assert_eq!(src.next(), Some(-0.25));
        finished.store(true, Ordering::SeqCst);
        assert_eq!(src.next(), None);
    }

    #[test]
    fn flush_drops_the_queue_at_a_frame_boundary() {
        let (mut p, consumer) = rtrb::RingBuffer::new(16);
        let flush = Arc::new(AtomicBool::new(false));
        let mut src = ring_source(consumer, Arc::new(AtomicBool::new(false)), flush.clone());
        for x in [0.1, -0.1, 0.2, -0.2] {
            p.push(x).unwrap();
        }
        assert_eq!(src.next(), Some(0.1));
        flush.store(true, Ordering::SeqCst);
        // The frame in progress ends as it was, then the rest is dropped.
        assert_eq!(src.next(), Some(-0.1));
        // At the frame boundary the queue goes; nothing new yet, so a silent frame.
        assert_eq!(src.next(), Some(0.0));
        assert!(!flush.load(Ordering::SeqCst));
        // The decoder pushes again only after the flag is cleared.
        p.push(0.3).unwrap();
        p.push(-0.3).unwrap();
        assert_eq!(src.next(), Some(0.0));
        assert_eq!(src.next(), Some(0.3));
        assert_eq!(src.next(), Some(-0.3));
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
            flush: Arc::new(AtomicBool::new(false)),
            sent: 0,
            silent: false,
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
    fn file_hints_from_names() {
        assert_eq!(file_hint("https://x/a.M4A?x=1.mp3"), "mp4");
        assert_eq!(file_hint("/Users/me/Music/b.m4b"), "mp4");
        assert_eq!(file_hint("https://x/feed/123"), "mp3");
        assert_eq!(file_hint("c.flac"), "flac");
    }

    #[test]
    fn codec_hints() {
        assert_eq!(codec_hint("MP3"), "mp3");
        assert_eq!(codec_hint("aac"), "aac");
        assert_eq!(codec_hint("OGG"), "ogg");
        assert_eq!(codec_hint("unknown"), "mp3");
    }
}

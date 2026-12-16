//! Spectrum for the display. Audio sources copy their output into a `Tap`;
//! a UI-rate thread turns the latest window of each tap into log-spaced bands.

use crate::dsp::fft;
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const N_BANDS: usize = 24;
const FFT_SIZE: usize = 2048;
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 16_000.0;
/// dB range mapped onto bar height 0..1.
const FLOOR_DB: f32 = -60.0;
/// Bars fall by this factor per frame (rise is instant), like a hardware meter.
const FALL: f32 = 0.82;
/// A tap that has not been written to for this long counts as silent.
const STALE: Duration = Duration::from_millis(200);
/// The audio side copies samples in batches to touch the lock rarely.
const BATCH: usize = 256;

struct TapBuf {
    samples: VecDeque<f32>,
    written: Instant,
}

/// Mono copy of what one source is playing, last `FFT_SIZE` samples.
#[derive(Clone)]
pub struct Tap {
    buf: Arc<Mutex<TapBuf>>,
    rate: Arc<AtomicU32>,
}

impl Default for Tap {
    fn default() -> Self {
        Self::new()
    }
}

impl Tap {
    pub fn new() -> Self {
        Self {
            buf: Arc::new(Mutex::new(TapBuf {
                samples: VecDeque::with_capacity(FFT_SIZE + BATCH),
                // An empty tap is silent anyway (too few samples), whatever this says.
                written: Instant::now(),
            })),
            rate: Arc::new(AtomicU32::new(48_000)),
        }
    }

    /// A writer for interleaved audio with this layout.
    pub fn writer(&self, rate: u32, channels: u16) -> TapWriter {
        self.rate.store(rate, Ordering::Relaxed);
        TapWriter {
            tap: self.clone(),
            pending: Vec::with_capacity(BATCH),
            channels: channels.max(1),
            channel: 0,
            acc: 0.0,
        }
    }

    /// Latest window and its sample rate, or `None` if silent or not filled yet.
    fn snapshot(&self, out: &mut Vec<f32>) -> Option<f32> {
        let buf = self.buf.lock().unwrap();
        if buf.written.elapsed() > STALE || buf.samples.len() < FFT_SIZE {
            return None;
        }
        out.clear();
        out.extend(buf.samples.iter().skip(buf.samples.len() - FFT_SIZE));
        Some(self.rate.load(Ordering::Relaxed) as f32)
    }
}

/// Lives inside an audio source; downmixes to mono and hands batches to the tap.
pub struct TapWriter {
    tap: Tap,
    pending: Vec<f32>,
    channels: u16,
    channel: u16,
    acc: f32,
}

impl TapWriter {
    pub fn push(&mut self, sample: f32) {
        self.acc += sample;
        self.channel += 1;
        if self.channel < self.channels {
            return;
        }
        self.pending.push(self.acc / self.channels as f32);
        self.acc = 0.0;
        self.channel = 0;
        if self.pending.len() >= BATCH {
            // Never block the audio callback: if the analyzer holds the lock, drop this batch.
            if let Ok(mut buf) = self.tap.buf.try_lock() {
                buf.samples.extend(self.pending.drain(..));
                let extra = buf.samples.len().saturating_sub(FFT_SIZE);
                buf.samples.drain(..extra);
                buf.written = Instant::now();
            } else {
                self.pending.clear();
            }
        }
    }
}

pub struct Analyzer {
    taps: Vec<Tap>,
    window: Vec<f32>,
    levels: [f32; N_BANDS],
    scratch: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Analyzer {
    pub fn new(taps: Vec<Tap>) -> Self {
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos())
            .collect();
        Self {
            taps,
            window,
            levels: [0.0; N_BANDS],
            scratch: Vec::with_capacity(FFT_SIZE),
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
        }
    }

    fn band_edges() -> [f32; N_BANDS + 1] {
        let mut edges = [0.0; N_BANDS + 1];
        let ratio = (HIGH_HZ / LOW_HZ).powf(1.0 / N_BANDS as f32);
        for (i, e) in edges.iter_mut().enumerate() {
            *e = LOW_HZ * ratio.powi(i as i32);
        }
        edges
    }

    /// One display frame: bar heights in 0..1.
    pub fn frame(&mut self) -> [f32; N_BANDS] {
        let mut target = [0.0f32; N_BANDS];
        let edges = Self::band_edges();
        for t in 0..self.taps.len() {
            let Some(rate) = self.taps[t].snapshot(&mut self.scratch) else {
                continue;
            };
            for i in 0..FFT_SIZE {
                self.re[i] = self.scratch[i] * self.window[i];
                self.im[i] = 0.0;
            }
            fft(&mut self.re, &mut self.im);
            let bin_hz = rate / FFT_SIZE as f32;
            // Full-scale sine through a Hann window peaks at N/4.
            let full_scale = FFT_SIZE as f32 / 4.0;
            for (b, level) in target.iter_mut().enumerate() {
                // A bin belongs to the band its centre frequency falls in; bands
                // narrower than a bin (the lowest ones) borrow their nearest bin.
                let lo = ((edges[b] / bin_hz).ceil() as usize).clamp(1, FFT_SIZE / 2 - 1);
                let hi = ((edges[b + 1] / bin_hz).ceil() as usize).clamp(lo + 1, FFT_SIZE / 2);
                let peak = (lo..hi)
                    .map(|k| self.re[k].hypot(self.im[k]))
                    .fold(0.0f32, f32::max);
                let db = 20.0 * (peak / full_scale).max(1e-9).log10();
                let h = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
                *level = level.max(h);
            }
        }
        for (l, t) in self.levels.iter_mut().zip(target) {
            *l = if t > *l { t } else { *l * FALL };
            if *l < 0.01 {
                *l = 0.0;
            }
        }
        self.levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_sine(tap: &Tap, freq: f32, rate: u32, channels: u16) {
        let mut w = tap.writer(rate, channels);
        for i in 0..FFT_SIZE * 2 {
            let s = 0.5 * (2.0 * PI * freq * i as f32 / rate as f32).sin();
            for _ in 0..channels {
                w.push(s);
            }
        }
    }

    fn band_of(freq: f32) -> usize {
        let edges = Analyzer::band_edges();
        (0..N_BANDS)
            .find(|&b| freq >= edges[b] && freq < edges[b + 1])
            .unwrap()
    }

    #[test]
    fn sine_lights_its_band() {
        let tap = Tap::new();
        feed_sine(&tap, 1000.0, 48_000, 2);
        let mut a = Analyzer::new(vec![tap]);
        let bars = a.frame();
        let top = bars
            .iter()
            .enumerate()
            .max_by(|x, y| x.1.total_cmp(y.1))
            .unwrap()
            .0;
        assert_eq!(top, band_of(1000.0));
        assert!(bars[top] > 0.8, "{bars:?}");
        assert!(bars[0] < 0.3, "far band stays low: {bars:?}");
    }

    #[test]
    fn silence_and_empty_taps_give_zero_and_bars_fall() {
        let mut a = Analyzer::new(vec![Tap::new()]);
        assert!(a.frame().iter().all(|&b| b == 0.0));

        let tap = Tap::new();
        feed_sine(&tap, 440.0, 44_100, 1);
        let mut a = Analyzer::new(vec![tap.clone()]);
        let lit = a.frame()[band_of(440.0)];
        tap.buf.lock().unwrap().written = Instant::now() - STALE * 2;
        let after = a.frame()[band_of(440.0)];
        assert!(
            after < lit && after > 0.0,
            "falls gradually: {lit} -> {after}"
        );
        for _ in 0..60 {
            a.frame();
        }
        assert!(a.frame().iter().all(|&b| b == 0.0));
    }

    #[test]
    fn bass_sines_light_the_lowest_bands() {
        for freq in [45.0, 60.0, 80.0] {
            let tap = Tap::new();
            feed_sine(&tap, freq, 44_100, 2);
            let mut a = Analyzer::new(vec![tap]);
            let bars = a.frame();
            assert!(bars[band_of(freq)] > 0.6, "{freq} Hz: {bars:?}");
        }
    }

    #[test]
    fn band_edges_span_the_range() {
        let e = Analyzer::band_edges();
        assert!((e[0] - LOW_HZ).abs() < 1e-3);
        assert!((e[N_BANDS] - HIGH_HZ).abs() < 1.0);
        assert!(e.windows(2).all(|w| w[1] > w[0]));
    }
}

//! 10-band graphic equalizer for the radio, with a preamp and presets.
//! The UI side changes `EqControls`; the audio callback owns an `Equalizer`
//! and picks up changes without blocking.

use crate::dsp::{Biquad, soft_limit};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub const BANDS_HZ: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
pub const MAX_DB: f32 = 12.0;
/// About one octave wide, matching the octave spacing of the bands.
const Q: f32 = 1.41;
/// How often (in samples) the callback checks for new settings.
const CHECK_EVERY: u32 = 512;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct EqSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands_db: [f32; 10],
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            preamp_db: 0.0,
            bands_db: [0.0; 10],
        }
    }
}

impl EqSettings {
    pub fn sanitized(mut self) -> Self {
        let clean = |v: f32| {
            if v.is_finite() {
                v.clamp(-MAX_DB, MAX_DB)
            } else {
                0.0
            }
        };
        self.preamp_db = clean(self.preamp_db);
        for b in &mut self.bands_db {
            *b = clean(*b);
        }
        self
    }
}

#[derive(Serialize, Clone, Copy, Debug)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub bands_db: [f32; 10],
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "flat",
        label: "Ровно",
        bands_db: [0.0; 10],
    },
    Preset {
        id: "bass",
        label: "Бас",
        bands_db: [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    Preset {
        id: "lofi",
        label: "Тёплый",
        bands_db: [2.0, 3.0, 2.0, 1.0, 0.0, -1.0, -2.0, -4.0, -6.0, -8.0],
    },
    Preset {
        id: "vocal",
        label: "Голос",
        bands_db: [-3.0, -2.0, -1.0, 0.0, 2.0, 3.0, 3.0, 2.0, 0.0, -1.0],
    },
    Preset {
        id: "bright",
        label: "Яркий",
        bands_db: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
    },
];

/// Shared settings plus a version counter the audio side polls.
#[derive(Clone, Default)]
pub struct EqControls {
    settings: Arc<Mutex<EqSettings>>,
    version: Arc<AtomicU32>,
}

impl EqControls {
    pub fn set(&self, settings: EqSettings) {
        *self.settings.lock().unwrap() = settings.sanitized();
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn get(&self) -> EqSettings {
        self.settings.lock().unwrap().clone()
    }
}

/// Per-stream filter bank, created for each station with its sample rate.
pub struct Equalizer {
    controls: EqControls,
    seen: u32,
    countdown: u32,
    rate: f32,
    channels: usize,
    channel: usize,
    /// One bank of ten filters per channel.
    filters: Vec<[Biquad; 10]>,
    preamp: f32,
    enabled: bool,
}

impl Equalizer {
    pub fn new(controls: EqControls, rate: u32, channels: u16) -> Self {
        let mut eq = Self {
            controls,
            seen: u32::MAX,
            countdown: 0,
            rate: rate as f32,
            channels: channels.max(1) as usize,
            channel: 0,
            filters: vec![[Biquad::identity(); 10]; channels.max(1) as usize],
            preamp: 1.0,
            enabled: false,
        };
        eq.refresh();
        eq
    }

    fn refresh(&mut self) {
        let version = self.controls.version.load(Ordering::Acquire);
        if version == self.seen {
            return;
        }
        // Never wait inside the audio callback: try again on the next check.
        let Ok(s) = self.controls.settings.try_lock() else {
            return;
        };
        self.seen = version;
        self.enabled = s.enabled;
        self.preamp = 10f32.powf(s.preamp_db / 20.0);
        for bank in &mut self.filters {
            for (f, (&hz, &db)) in bank.iter_mut().zip(BANDS_HZ.iter().zip(&s.bands_db)) {
                f.retune(Biquad::peaking(hz, Q, db, self.rate));
            }
        }
    }

    /// Takes interleaved samples one by one.
    pub fn process(&mut self, x: f32) -> f32 {
        if self.countdown == 0 {
            self.refresh();
            self.countdown = CHECK_EVERY;
        }
        self.countdown -= 1;
        let ch = self.channel;
        self.channel = (self.channel + 1) % self.channels;
        if !self.enabled {
            return x;
        }
        let mut y = x * self.preamp;
        for f in &mut self.filters[ch] {
            y = f.process(y);
        }
        soft_limit(y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn peak_after(eq: &mut Equalizer, freq: f32, rate: f32, secs: f32) -> f32 {
        let n = (rate * secs) as usize;
        let mut peak = 0.0f32;
        for i in 0..n {
            let x = 0.25 * (2.0 * PI * freq * i as f32 / rate).sin();
            // Mono: one sample per frame.
            let y = eq.process(x);
            if i > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn flat_eq_is_transparent() {
        let controls = EqControls::default();
        let mut eq = Equalizer::new(controls, 48_000, 1);
        for x in [0.0, 0.3, -0.5, 0.8] {
            assert_eq!(eq.process(x), x);
        }
    }

    #[test]
    fn band_boost_and_disable() {
        let controls = EqControls::default();
        let mut bands = [0.0; 10];
        bands[5] = 6.0; // 1 kHz
        controls.set(EqSettings {
            enabled: true,
            preamp_db: 0.0,
            bands_db: bands,
        });
        let mut eq = Equalizer::new(controls.clone(), 48_000, 1);
        let boosted = peak_after(&mut eq, 1000.0, 48_000.0, 0.4);
        assert!(
            (20.0 * (boosted / 0.25).log10() - 6.0).abs() < 0.5,
            "{boosted}"
        );

        controls.set(EqSettings {
            enabled: false,
            preamp_db: 0.0,
            bands_db: bands,
        });
        let plain = peak_after(&mut eq, 1000.0, 48_000.0, 0.2);
        assert!((plain - 0.25).abs() < 1e-3, "{plain}");
    }

    #[test]
    fn stereo_channels_are_filtered_separately() {
        let controls = EqControls::default();
        let mut bands = [0.0; 10];
        bands[0] = 12.0;
        controls.set(EqSettings {
            enabled: true,
            preamp_db: 0.0,
            bands_db: bands,
        });
        let mut eq = Equalizer::new(controls, 44_100, 2);
        // Left gets a DC-ish low tone, right stays silent: right must stay silent.
        let mut right_peak = 0.0f32;
        for i in 0..44_100 {
            let _left = eq.process(0.2 * (2.0 * PI * 31.0 * i as f32 / 44_100.0).sin());
            right_peak = right_peak.max(eq.process(0.0).abs());
        }
        assert_eq!(right_peak, 0.0);
    }

    #[test]
    fn preamp_and_limit() {
        let controls = EqControls::default();
        controls.set(EqSettings {
            enabled: true,
            preamp_db: 12.0,
            bands_db: [0.0; 10],
        });
        let mut eq = Equalizer::new(controls, 48_000, 1);
        let y = eq.process(0.9);
        assert!(y <= 1.0 && y > 0.9, "{y}");
    }

    #[test]
    fn sanitize_clamps_and_drops_nan() {
        let mut bands = [0.0; 10];
        bands[0] = 40.0;
        bands[1] = f32::NAN;
        let s = EqSettings {
            enabled: true,
            preamp_db: -99.0,
            bands_db: bands,
        }
        .sanitized();
        assert_eq!(s.bands_db[0], MAX_DB);
        assert_eq!(s.bands_db[1], 0.0);
        assert_eq!(s.preamp_db, -MAX_DB);
    }

    #[test]
    fn presets_are_within_range() {
        for p in PRESETS {
            assert!(p.bands_db.iter().all(|b| b.abs() <= MAX_DB), "{}", p.id);
        }
    }
}

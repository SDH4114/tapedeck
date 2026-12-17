//! Procedural ambient sounds mixed on top of the radio. Everything is synthesized
//! from noise, so there are no audio files and no licences to track.

use crate::analyzer::{Tap, TapWriter};
use crate::dsp::{Brown, Gain, OnePole, Pink, Rng, Smoother, Svf, Wander, soft_clip};
use rodio::{ChannelCount, SampleRate, Source};
use serde::Serialize;
use std::f32::consts::TAU;
use std::num::NonZero;
use std::time::Duration;

pub const SAMPLE_RATE: u32 = 48_000;
const SR: f32 = SAMPLE_RATE as f32;
/// Level changes glide over this time, so sliders never click.
const LEVEL_GLIDE_S: f32 = 0.15;
/// Master fades (sleep timer, on/off) are slower.
const MASTER_GLIDE_S: f32 = 0.6;

#[derive(Serialize, Clone, Copy, Debug)]
pub struct Sound {
    pub id: &'static str,
    pub label: &'static str,
}

pub const SOUNDS: &[Sound] = &[
    Sound {
        id: "rain",
        label: "Дождь",
    },
    Sound {
        id: "waves",
        label: "Волны",
    },
    Sound {
        id: "wind",
        label: "Ветер",
    },
    Sound {
        id: "fire",
        label: "Камин",
    },
    Sound {
        id: "white",
        label: "Белый шум",
    },
    Sound {
        id: "pink",
        label: "Розовый шум",
    },
    Sound {
        id: "brown",
        label: "Коричневый шум",
    },
];

/// Gains the app sets; the mix reads them on the audio thread.
#[derive(Clone)]
pub struct AmbientControls {
    levels: Vec<(&'static str, Gain)>,
    pub master: Gain,
}

impl Default for AmbientControls {
    fn default() -> Self {
        Self::new()
    }
}

impl AmbientControls {
    pub fn new() -> Self {
        Self {
            levels: SOUNDS.iter().map(|s| (s.id, Gain::new(0.0))).collect(),
            master: Gain::new(0.0),
        }
    }

    /// Slider position in [0, 1]; squared so the slider feels even to the ear.
    pub fn set_level(&self, id: &str, level: f32) {
        if let Some((_, g)) = self.levels.iter().find(|(sid, _)| *sid == id) {
            let l = level.clamp(0.0, 1.0);
            g.set(l * l);
        }
    }
}

/// One mono voice; stereo comes from two voices with different seeds.
trait Voice: Send {
    fn next(&mut self, rng: &mut Rng) -> f32;
}

fn voice(id: &str, rng: &mut Rng) -> Box<dyn Voice> {
    match id {
        "rain" => Box::new(Rain::new(rng)),
        "waves" => Box::new(Waves::new(rng)),
        "wind" => Box::new(Wind::new(rng)),
        "fire" => Box::new(Fire::new(rng)),
        "white" => Box::new(WhiteVoice),
        "pink" => Box::new(PinkVoice(Pink::default())),
        _ => Box::new(BrownVoice(Brown::default())),
    }
}

struct WhiteVoice;
impl Voice for WhiteVoice {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        rng.bipolar() * 0.23
    }
}

struct PinkVoice(Pink);
impl Voice for PinkVoice {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        self.0.next(rng.bipolar()) * 0.7
    }
}

struct BrownVoice(Brown);
impl Voice for BrownVoice {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        self.0.next(rng.bipolar()) * 0.67
    }
}

/// A continuous, dark rain wash. Discrete drop envelopes sounded like impacts;
/// slow modulation keeps the texture moving without percussive bursts.
struct Rain {
    wash_hp: OnePole,
    wash_lp: [OnePole; 2],
    swell: Wander,
}

impl Rain {
    fn new(rng: &mut Rng) -> Self {
        Self {
            wash_hp: OnePole::new(180.0, SR),
            wash_lp: [OnePole::new(1500.0, SR), OnePole::new(1800.0, SR)],
            swell: Wander::new(rng, SR, 5.0, 2.5),
        }
    }
}

impl Voice for Rain {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        let p = self.wash_hp.high(rng.bipolar());
        let w0 = self.wash_lp[0].low(p);
        let wash = self.wash_lp[1].low(w0);
        soft_clip(wash * (0.9 + 0.1 * self.swell.next(rng)) * 0.95)
    }
}

/// Low rumble that swells and recedes every 7–12 s, with foam at the crest.
struct Waves {
    brown: Brown,
    pink: Pink,
    body_lp: OnePole,
    foam_hp: OnePole,
    phase: f32,
    step: f32,
}

impl Waves {
    fn new(rng: &mut Rng) -> Self {
        Self {
            brown: Brown::default(),
            pink: Pink::default(),
            body_lp: OnePole::new(700.0, SR),
            foam_hp: OnePole::new(1500.0, SR),
            phase: rng.unit(),
            step: Self::random_step(rng),
        }
    }

    fn random_step(rng: &mut Rng) -> f32 {
        1.0 / ((7.0 + 5.0 * rng.unit()) * SR)
    }
}

impl Voice for Waves {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        self.phase += self.step;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            self.step = Self::random_step(rng);
        }
        let swell = (0.5 - 0.5 * (TAU * self.phase).cos()).powf(1.6);
        let white = rng.bipolar();
        let body = self.body_lp.low(self.brown.next(white)) * (0.25 + 0.75 * swell);
        let foam = self.foam_hp.high(self.pink.next(white)) * swell.powi(3) * 0.9;
        soft_clip((body + foam) * 1.3)
    }
}

/// Band-passed noise whose pitch and strength drift like gusts.
struct Wind {
    filter: Svf,
    pitch: Wander,
    gust: Wander,
}

impl Wind {
    fn new(rng: &mut Rng) -> Self {
        Self {
            filter: Svf::new(0.35, SR),
            pitch: Wander::new(rng, SR, 3.0, 1.2),
            gust: Wander::new(rng, SR, 4.0, 1.8),
        }
    }
}

impl Voice for Wind {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        let pitch = self.pitch.next(rng);
        let gust = self.gust.next(rng);
        let centre = 250.0 + 650.0 * pitch;
        let band = self.filter.band(rng.bipolar(), centre);
        soft_clip(band * (0.25 + 0.75 * gust) * 1.1)
    }
}

/// Warm low roar, flickering, with crackles and the odd pop.
struct Fire {
    brown: Brown,
    roar_lp: OnePole,
    flicker: Wander,
    crackle_hp: OnePole,
    crackle_env: f32,
    crackle_decay: f32,
    crackle_amp: f32,
}

impl Fire {
    fn new(rng: &mut Rng) -> Self {
        Self {
            brown: Brown::default(),
            roar_lp: OnePole::new(350.0, SR),
            flicker: Wander::new(rng, SR, 0.4, 0.15),
            crackle_hp: OnePole::new(2500.0, SR),
            crackle_env: 0.0,
            crackle_decay: 0.0,
            crackle_amp: 0.0,
        }
    }
}

impl Voice for Fire {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        let flicker = self.flicker.next(rng);
        let roar = self.roar_lp.low(self.brown.next(rng.bipolar())) * (0.5 + 0.5 * flicker) * 1.6;
        if rng.chance(9.0 / SR) {
            let pop = rng.chance(0.12);
            self.crackle_env = 1.0;
            self.crackle_amp = if pop { 0.9 } else { 0.2 + 0.5 * rng.unit() };
            let ms = if pop { 6.0 } else { 0.6 + 1.8 * rng.unit() };
            self.crackle_decay = (-1.0 / (ms * 0.001 * SR)).exp();
        }
        self.crackle_env *= self.crackle_decay;
        let crackle = self.crackle_hp.high(rng.bipolar()) * self.crackle_env * self.crackle_amp;
        soft_clip(roar + crackle) * 0.66
    }
}

struct Channel {
    gain: Gain,
    smooth: Smoother,
    voices: [Box<dyn Voice>; 2],
}

/// The always-running ambient source: sums every sound at its own level.
/// A sound at zero is skipped entirely, so idle sounds cost nothing.
pub struct AmbientMix {
    channels: Vec<Channel>,
    master: Gain,
    master_smooth: Smoother,
    rng: Rng,
    frame: [f32; 2],
    side: usize,
    tap: Option<TapWriter>,
    silent: bool,
}

impl AmbientMix {
    pub fn new(controls: &AmbientControls) -> Self {
        let mut rng = Rng::new(0x5eed_1234);
        let channels = controls
            .levels
            .iter()
            .map(|(id, gain)| Channel {
                gain: gain.clone(),
                smooth: Smoother::new(0.0, SR, LEVEL_GLIDE_S),
                voices: [voice(id, &mut rng), voice(id, &mut rng)],
            })
            .collect();
        Self {
            channels,
            master: controls.master.clone(),
            master_smooth: Smoother::new(0.0, SR, MASTER_GLIDE_S),
            rng,
            frame: [0.0; 2],
            side: 0,
            tap: None,
            silent: true,
        }
    }

    /// Also copy the output to `tap` for the spectrum (silence is not copied).
    pub fn with_tap(mut self, tap: &Tap) -> Self {
        self.tap = Some(tap.writer(SAMPLE_RATE, 2));
        self
    }

    fn render_frame(&mut self) -> [f32; 2] {
        let master = self.master_smooth.next(self.master.get());
        let mut out = [0.0f32; 2];
        self.silent = master < 1e-5 && self.master.get() == 0.0;
        if self.silent {
            return out;
        }
        for ch in &mut self.channels {
            let target = ch.gain.get();
            let g = ch.smooth.next(target);
            if g < 1e-5 && target == 0.0 {
                continue;
            }
            for (o, v) in out.iter_mut().zip(ch.voices.iter_mut()) {
                *o += v.next(&mut self.rng) * g;
            }
        }
        // Several sounds at full level would add up past 1.0.
        out.map(|x| soft_clip(x * master * 0.8))
    }
}

impl Iterator for AmbientMix {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.side == 0 {
            self.frame = self.render_frame();
            if !self.silent
                && let Some(tap) = &mut self.tap
            {
                tap.push(self.frame[0]);
                tap.push(self.frame[1]);
            }
        }
        let s = self.frame[self.side];
        self.side = (self.side + 1) % 2;
        Some(s)
    }
}

impl Source for AmbientMix {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        NonZero::new(2).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        NonZero::new(SAMPLE_RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChimeKind {
    /// Focus is over: a falling pair of notes.
    BreakStarts,
    /// Back to work: a rising pair.
    FocusStarts,
}

/// A short soft bell, played once on top of everything.
pub struct Chime {
    notes: [(f32, f32); 2],
    t: u32,
    len: u32,
}

impl Chime {
    pub fn new(kind: ChimeKind) -> Self {
        let (a, b) = (659.25, 987.77); // E5, B5
        let notes = match kind {
            ChimeKind::BreakStarts => [(0.0, b), (0.28, a)],
            ChimeKind::FocusStarts => [(0.0, a), (0.28, b)],
        };
        Self {
            notes,
            t: 0,
            len: (2.2 * SR) as u32,
        }
    }
}

impl Iterator for Chime {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.t >= self.len {
            return None;
        }
        let time = self.t as f32 / SR;
        self.t += 1;
        let mut s = 0.0;
        for (start, f) in self.notes {
            let t = time - start;
            if t >= 0.0 {
                let env = (-t * 3.0).exp() * (t * 400.0).min(1.0);
                s += env * ((TAU * f * t).sin() + 0.3 * (TAU * 2.76 * f * t).sin());
            }
        }
        Some(s * 0.18)
    }
}

impl Source for Chime {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        NonZero::new(1).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        NonZero::new(SAMPLE_RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f32(self.len as f32 / SR))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms_and_peak(samples: &[f32]) -> (f32, f32) {
        let rms = (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt();
        let peak = samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        (rms, peak)
    }

    /// Renders `secs` of one sound alone at full level.
    fn render(id: &str, secs: f32) -> Vec<f32> {
        let controls = AmbientControls::new();
        controls.master.set(1.0);
        controls.set_level(id, 1.0);
        AmbientMix::new(&controls)
            .take((secs * SR) as usize * 2)
            .collect()
    }

    #[test]
    fn every_sound_is_audible_bounded_and_finite() {
        for s in SOUNDS {
            // Skip the first second: gains glide in from zero.
            let samples = render(s.id, 12.0);
            let tail = &samples[(SR as usize) * 2..];
            assert!(tail.iter().all(|x| x.is_finite()), "{}", s.id);
            let (rms, peak) = rms_and_peak(tail);
            assert!(peak < 1.0, "{} peak {peak}", s.id);
            assert!((0.04..0.35).contains(&rms), "{} rms {rms}", s.id);
        }
    }

    #[test]
    fn white_noise_is_centered_and_has_a_flat_spectrum() {
        let samples = render("white", 3.0);
        let samples = &samples[SAMPLE_RATE as usize * 2..];
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        assert!(mean.abs() < 0.002, "DC offset: {mean}");
        let mut bands = [0.0f64; 4];
        for block in samples.chunks_exact(8192) {
            let mut re: Vec<_> = block.iter().step_by(2).copied().collect();
            let mut im = vec![0.0; re.len()];
            crate::dsp::fft(&mut re, &mut im);
            for k in 1..2048 {
                bands[k / 512] += f64::from(re[k] * re[k] + im[k] * im[k]);
            }
        }
        let average = bands.iter().sum::<f64>() / 4.0;
        for band in bands {
            assert!((0.9..1.1).contains(&(band / average)), "{bands:?}");
        }
    }

    #[test]
    fn rain_has_no_isolated_loud_bursts() {
        for seed in [7, 42, 2026] {
            let mut rng = Rng::new(seed);
            let mut rain = Rain::new(&mut rng);
            for _ in 0..SAMPLE_RATE {
                rain.next(&mut rng);
            }
            let mut levels: Vec<f32> = (0..1000)
                .map(|_| {
                    let samples: Vec<_> = (0..960).map(|_| rain.next(&mut rng)).collect();
                    rms_and_peak(&samples).0
                })
                .collect();
            levels.sort_by(f32::total_cmp);
            let ratio = levels[levels.len() - 1] / levels[levels.len() / 2];
            assert!(ratio < 1.3, "seed {seed}: loudest 20 ms / median = {ratio}");
        }
    }

    #[test]
    fn rain_is_soft_little_energy_above_4khz() {
        let mut rng = Rng::new(7);
        let mut rain = Rain::new(&mut rng);
        let n = 4096;
        let (mut high, mut total) = (0.0f64, 0.0f64);
        for block in 0..40 {
            let mut re: Vec<f32> = (0..n).map(|_| rain.next(&mut rng)).collect();
            if block < 4 {
                continue; // filters settle
            }
            let mut im = vec![0.0; n];
            crate::dsp::fft(&mut re, &mut im);
            for k in 1..n / 2 {
                let p = f64::from(re[k] * re[k] + im[k] * im[k]);
                total += p;
                if k as f32 * SR / n as f32 > 4000.0 {
                    high += p;
                }
            }
        }
        let share = high / total;
        assert!(share < 0.05, "energy above 4 kHz: {:.1}%", share * 100.0);
    }

    #[test]
    fn silent_when_master_or_levels_are_zero() {
        let controls = AmbientControls::new();
        controls.master.set(1.0);
        assert!(AmbientMix::new(&controls).take(48_000).all(|x| x == 0.0));

        let controls = AmbientControls::new();
        controls.set_level("rain", 1.0);
        assert!(AmbientMix::new(&controls).take(48_000).all(|x| x == 0.0));
    }

    #[test]
    fn level_changes_glide_without_jumps() {
        let controls = AmbientControls::new();
        controls.master.set(1.0);
        controls.set_level("brown", 1.0);
        let mut mix = AmbientMix::new(&controls);
        let first: Vec<f32> = mix.by_ref().take(20).collect();
        assert!(
            first.iter().all(|x| x.abs() < 0.01),
            "starts quietly: {first:?}"
        );
    }

    #[test]
    fn unknown_sound_id_is_ignored() {
        let controls = AmbientControls::new();
        controls.set_level("nope", 1.0);
        assert!(controls.levels.iter().all(|(_, g)| g.get() == 0.0));
    }

    #[test]
    fn chime_is_short_bounded_and_ends() {
        let samples: Vec<f32> = Chime::new(ChimeKind::BreakStarts).collect();
        assert_eq!(samples.len(), (2.2 * SR) as usize);
        let (_, peak) = rms_and_peak(&samples);
        assert!(peak > 0.05 && peak < 0.6, "{peak}");
    }
}

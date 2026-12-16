//! Small DSP building blocks for the procedural ambient sounds and smooth fades.
//! No allocation, no locks: everything here runs inside the audio callback.

use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// xorshift32: fast, deterministic, good enough for noise.
#[derive(Clone)]
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Uniform in [-1, 1).
    pub fn bipolar(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }

    /// True with probability `p`.
    pub fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

/// A gain shared between the UI side and the audio callback.
#[derive(Clone)]
pub struct Gain(Arc<AtomicU32>);

impl Gain {
    pub fn new(v: f32) -> Self {
        Self(Arc::new(AtomicU32::new(v.to_bits())))
    }

    pub fn set(&self, v: f32) {
        self.0.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// One-pole glide towards a target: removes clicks when a gain jumps.
pub struct Smoother {
    pub value: f32,
    coeff: f32,
}

impl Smoother {
    /// `steps_per_second` is how often `next` is called; `seconds` is the time constant.
    pub fn new(initial: f32, steps_per_second: f32, seconds: f32) -> Self {
        Self {
            value: initial,
            coeff: (-1.0 / (seconds * steps_per_second)).exp(),
        }
    }

    pub fn next(&mut self, target: f32) -> f32 {
        self.value = target + (self.value - target) * self.coeff;
        self.value
    }
}

/// One-pole low-pass; `high` gives the matching high-pass.
pub struct OnePole {
    a: f32,
    state: f32,
}

impl OnePole {
    pub fn new(cutoff_hz: f32, sample_rate: f32) -> Self {
        Self {
            a: 1.0 - (-2.0 * PI * cutoff_hz / sample_rate).exp(),
            state: 0.0,
        }
    }

    pub fn low(&mut self, x: f32) -> f32 {
        self.state += self.a * (x - self.state);
        self.state
    }

    pub fn high(&mut self, x: f32) -> f32 {
        x - self.low(x)
    }
}

/// Chamberlin state-variable filter, used as a band-pass with a moving centre.
pub struct Svf {
    low: f32,
    band: f32,
    damping: f32,
    sample_rate: f32,
}

impl Svf {
    pub fn new(damping: f32, sample_rate: f32) -> Self {
        Self {
            low: 0.0,
            band: 0.0,
            damping,
            sample_rate,
        }
    }

    pub fn band(&mut self, x: f32, centre_hz: f32) -> f32 {
        let f = 2.0 * (PI * centre_hz / self.sample_rate).sin();
        self.low += f * self.band;
        let high = x - self.low - self.damping * self.band;
        self.band += f * high;
        self.band
    }
}

/// Pink noise (Paul Kellet's refined filter), roughly within [-1, 1].
#[derive(Default)]
pub struct Pink {
    b: [f32; 7],
}

impl Pink {
    pub fn next(&mut self, white: f32) -> f32 {
        let b = &mut self.b;
        b[0] = 0.99886 * b[0] + white * 0.0555179;
        b[1] = 0.99332 * b[1] + white * 0.0750759;
        b[2] = 0.96900 * b[2] + white * 0.153852;
        b[3] = 0.86650 * b[3] + white * 0.3104856;
        b[4] = 0.55000 * b[4] + white * 0.5329522;
        b[5] = -0.7616 * b[5] - white * 0.0168980;
        let out = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + white * 0.5362;
        b[6] = white * 0.115926;
        out * 0.11
    }
}

/// Brown (red) noise: leaky integral of white noise, roughly within [-1, 1].
#[derive(Default)]
pub struct Brown {
    state: f32,
}

impl Brown {
    pub fn next(&mut self, white: f32) -> f32 {
        self.state = (self.state + 0.02 * white) / 1.02;
        self.state * 3.5
    }
}

/// A slow random value in [0, 1]: picks a new target now and then and glides to it.
pub struct Wander {
    smooth: Smoother,
    target: f32,
    left: u32,
    interval: u32,
}

impl Wander {
    pub fn new(rng: &mut Rng, sample_rate: f32, interval_s: f32, glide_s: f32) -> Self {
        let start = rng.unit();
        Self {
            smooth: Smoother::new(start, sample_rate, glide_s),
            target: start,
            left: 0,
            interval: (interval_s * sample_rate) as u32,
        }
    }

    pub fn next(&mut self, rng: &mut Rng) -> f32 {
        if self.left == 0 {
            self.target = rng.unit();
            self.left = (self.interval / 2 + rng.next_u32() % self.interval.max(1)).max(1);
        }
        self.left -= 1;
        self.smooth.next(self.target)
    }
}

/// Soft clip that keeps output inside (-1, 1) without hard edges.
pub fn soft_clip(x: f32) -> f32 {
    x.tanh()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_ranges() {
        let mut r = Rng::new(7);
        for _ in 0..10_000 {
            let u = r.unit();
            assert!((0.0..1.0).contains(&u));
            let b = r.bipolar();
            assert!((-1.0..1.0).contains(&b));
        }
    }

    #[test]
    fn rng_zero_seed_is_not_stuck() {
        let mut r = Rng::new(0);
        assert_ne!(r.next_u32(), r.next_u32());
    }

    #[test]
    fn gain_clamps_and_shares() {
        let g = Gain::new(0.5);
        let other = g.clone();
        other.set(2.0);
        assert_eq!(g.get(), 1.0);
        other.set(-1.0);
        assert_eq!(g.get(), 0.0);
    }

    #[test]
    fn smoother_reaches_target_after_a_few_time_constants() {
        let mut s = Smoother::new(0.0, 1000.0, 0.1);
        let mut v = 0.0;
        for _ in 0..500 {
            v = s.next(1.0);
        }
        assert!(v > 0.99, "{v}");
        let first = Smoother::new(0.0, 1000.0, 0.1).next(1.0);
        assert!(first < 0.02, "no jump on the first step: {first}");
    }

    #[test]
    fn one_pole_passes_dc_on_low_and_blocks_it_on_high() {
        let mut lp = OnePole::new(100.0, 48_000.0);
        let mut hp = OnePole::new(100.0, 48_000.0);
        let (mut l, mut h) = (0.0, 1.0);
        for _ in 0..48_000 {
            l = lp.low(1.0);
            h = hp.high(1.0);
        }
        assert!((l - 1.0).abs() < 1e-3);
        assert!(h.abs() < 1e-3);
    }

    #[test]
    fn noises_stay_bounded() {
        let mut r = Rng::new(42);
        let (mut p, mut b) = (Pink::default(), Brown::default());
        for _ in 0..200_000 {
            let w = r.bipolar();
            assert!(p.next(w).abs() < 1.5);
            assert!(b.next(w).abs() < 1.5);
        }
    }

    #[test]
    fn wander_with_zero_interval_does_not_panic() {
        let mut r = Rng::new(9);
        let mut w = Wander::new(&mut r, 1000.0, 0.0, 0.1);
        for _ in 0..100 {
            w.next(&mut r);
        }
    }

    #[test]
    fn wander_stays_in_unit_range() {
        let mut r = Rng::new(3);
        let mut w = Wander::new(&mut r, 1000.0, 0.5, 0.2);
        for _ in 0..20_000 {
            let v = w.next(&mut r);
            assert!((0.0..=1.0).contains(&v));
        }
    }
}

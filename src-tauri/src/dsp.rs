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

/// A shared number without the 0..1 range of `Gain` (playback speed).
#[derive(Clone)]
pub struct SharedF32(Arc<AtomicU32>);

impl SharedF32 {
    pub fn new(v: f32) -> Self {
        Self(Arc::new(AtomicU32::new(v.to_bits())))
    }

    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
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

/// Leaves the signal untouched below 0.9 and bends peaks above it under 1.0,
/// so EQ boosts don't hard-clip while normal levels stay bit-exact.
pub fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.9;
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        x.signum() * (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh())
    }
}

/// RBJ cookbook peaking filter (one band of a graphic equalizer).
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    pub fn peaking(freq: f32, q: f32, gain_db: f32, sample_rate: f32) -> Self {
        // Above ~0.45 of the sample rate the formula breaks down: pass through.
        if gain_db == 0.0 || freq >= sample_rate * 0.45 {
            return Self::identity();
        }
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha / a) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// New coefficients, same state: no click when a slider moves.
    pub fn retune(&mut self, other: Biquad) {
        let (z1, z2) = (self.z1, self.z2);
        *self = other;
        self.z1 = z1;
        self.z2 = z2;
    }

    /// Transposed direct form II.
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// In-place iterative radix-2 FFT. `re.len()` must be a power of two.
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let next = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = next;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_limit_is_transparent_below_knee_and_bounded_above() {
        assert_eq!(soft_limit(0.5), 0.5);
        assert_eq!(soft_limit(-0.9), -0.9);
        assert!(soft_limit(3.0) <= 1.0 && soft_limit(3.0) > 0.95);
        assert!(soft_limit(-3.0) >= -1.0);
        assert!(soft_limit(0.95) > 0.9 && soft_limit(0.95) < 0.95);
    }

    /// Steady-state gain of a filter for a sine at `freq`.
    fn gain_at(mut f: Biquad, freq: f32, sr: f32) -> f32 {
        let n = (sr * 0.5) as usize;
        let mut peak = 0.0f32;
        for i in 0..n {
            let y = f.process((2.0 * PI * freq * i as f32 / sr).sin());
            if i > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn peaking_boosts_its_band_and_leaves_far_bands() {
        let sr = 48_000.0;
        let f = Biquad::peaking(1000.0, 1.41, 12.0, sr);
        let at_centre = 20.0 * gain_at(f, 1000.0, sr).log10();
        let far = 20.0 * gain_at(f, 60.0, sr).log10();
        assert!((at_centre - 12.0).abs() < 0.5, "{at_centre} dB");
        assert!(far.abs() < 0.5, "{far} dB");
        let cut = Biquad::peaking(1000.0, 1.41, -12.0, sr);
        let at_cut = 20.0 * gain_at(cut, 1000.0, sr).log10();
        assert!((at_cut + 12.0).abs() < 0.5, "{at_cut} dB");
    }

    #[test]
    fn peaking_zero_gain_or_too_high_is_identity() {
        let mut f = Biquad::peaking(1000.0, 1.41, 0.0, 48_000.0);
        assert_eq!(f.process(0.3), 0.3);
        let mut g = Biquad::peaking(16_000.0, 1.41, 6.0, 22_050.0);
        assert_eq!(g.process(0.3), 0.3);
    }

    #[test]
    fn fft_finds_a_sine_bin() {
        let n = 1024;
        let mut re: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 64.0 * i as f32 / n as f32).sin())
            .collect();
        let mut im = vec![0.0; n];
        fft(&mut re, &mut im);
        let mags: Vec<f32> = (0..n / 2).map(|k| re[k].hypot(im[k])).collect();
        let peak = mags
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert_eq!(peak, 64);
        assert!((mags[64] - n as f32 / 2.0).abs() < 1.0);
        assert!(mags[10] < 1e-2);
    }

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

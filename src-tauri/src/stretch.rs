//! Playback speed without the chipmunk effect: WSOLA time stretching.
//!
//! The input is cut into overlapping windowed frames that are laid down at a
//! fixed output hop. Faster speeds take frames from further apart in the input.
//! Each frame may move a little (± a few milliseconds) so that it lines up with
//! the waveform of the previous one; that alignment is what keeps the pitch and
//! avoids the phasey sound of plain overlap-add. Good for speech, which is what
//! podcasts and audiobooks are.

pub const MIN_SPEED: f32 = 0.5;
pub const MAX_SPEED: f32 = 3.0;
/// Frame length; 40 ms works well for voices.
const FRAME_S: f32 = 0.040;
/// How far a frame may shift to line up with the previous one.
const SEEK_S: f32 = 0.010;

pub struct Stretch {
    channels: usize,
    frame: usize,
    hop: usize,
    seek: usize,
    window: Vec<f32>,
    speed: f32,
    /// Input per channel, starting at absolute frame `in_off`.
    input: Vec<Vec<f32>>,
    in_off: usize,
    /// Ideal start of the next analysis frame, in absolute input frames.
    ideal: f64,
    /// Where the previous frame was really taken from.
    prev: Option<usize>,
    /// Overlap-add accumulator per channel, `frame` long.
    acc: Vec<Vec<f32>>,
    /// Interleaved output ready to be read.
    out: std::collections::VecDeque<f32>,
    /// Pending interleaved input sample count within the current frame.
    partial: Vec<f32>,
}

impl Stretch {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        let channels = usize::from(channels.max(1));
        let frame = ((sample_rate as f32 * FRAME_S) as usize).max(64) & !1;
        let hop = frame / 2;
        // Periodic Hann: two of them at half a frame apart sum to exactly one.
        let window = (0..frame)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / frame as f32).cos())
            .collect();
        Self {
            channels,
            frame,
            hop,
            seek: (sample_rate as f32 * SEEK_S) as usize,
            window,
            speed: 1.0,
            input: vec![Vec::new(); channels],
            in_off: 0,
            ideal: 0.0,
            prev: None,
            acc: vec![vec![0.0; frame]; channels],
            out: Default::default(),
            partial: Vec::with_capacity(channels),
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(MIN_SPEED, MAX_SPEED);
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Adds one interleaved sample.
    pub fn push(&mut self, sample: f32) {
        self.partial.push(sample);
        if self.partial.len() == self.channels {
            for (ch, s) in self.partial.drain(..).enumerate() {
                self.input[ch].push(s);
            }
            self.process();
        }
    }

    /// Next interleaved output sample, if one is ready.
    pub fn pop(&mut self) -> Option<f32> {
        self.out.pop_front()
    }

    fn in_end(&self) -> usize {
        self.in_off + self.input[0].len()
    }

    fn mono(&self, abs: usize) -> f32 {
        let i = abs - self.in_off;
        self.input.iter().map(|c| c[i]).sum::<f32>()
    }

    /// Lays down frames while there is enough input for the next one.
    fn process(&mut self) {
        loop {
            let ideal = self.ideal.round() as usize;
            if ideal + self.seek + self.frame > self.in_end() {
                break;
            }
            let start = match self.prev {
                None => ideal,
                Some(prev) => self.best_start(ideal, prev + self.hop),
            };
            for ch in 0..self.channels {
                let src = &self.input[ch][start - self.in_off..start - self.in_off + self.frame];
                for (a, (x, w)) in self.acc[ch].iter_mut().zip(src.iter().zip(&self.window)) {
                    *a += x * w;
                }
            }
            for i in 0..self.hop {
                for ch in 0..self.channels {
                    self.out.push_back(self.acc[ch][i]);
                }
            }
            for acc in &mut self.acc {
                acc.copy_within(self.hop.., 0);
                acc[self.frame - self.hop..].fill(0.0);
            }
            self.prev = Some(start);
            self.ideal += self.hop as f64 * f64::from(self.speed);
            // Keep only what the next frame or its alignment can still use.
            let keep_from = (self.ideal as usize)
                .saturating_sub(self.seek)
                .min(start + self.hop)
                .max(self.in_off);
            let drop = keep_from - self.in_off;
            if drop > 0 {
                for c in &mut self.input {
                    c.drain(..drop);
                }
                self.in_off = keep_from;
            }
        }
    }

    /// The start near `ideal` whose first half-frame best matches the natural
    /// continuation of the previous frame (cross-correlation on the mono mix).
    fn best_start(&self, ideal: usize, natural: usize) -> usize {
        let lo = ideal.saturating_sub(self.seek).max(self.in_off);
        let hi = ideal + self.seek;
        if natural + self.hop > self.in_end() || lo >= hi {
            return ideal.max(self.in_off);
        }
        let template: Vec<f32> = (0..self.hop)
            .step_by(2)
            .map(|i| self.mono(natural + i))
            .collect();
        let mut best = (f32::MIN, ideal.max(self.in_off));
        let mut cand = lo;
        while cand <= hi {
            let score: f32 = template
                .iter()
                .enumerate()
                .map(|(j, t)| t * self.mono(cand + j * 2))
                .sum();
            if score > best.0 {
                best = (score, cand);
            }
            cand += 2;
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    fn sine(secs: f32, freq: f32) -> Vec<f32> {
        let n = (secs * SR as f32) as usize;
        (0..n)
            .flat_map(|i| {
                let v = (std::f32::consts::TAU * freq * i as f32 / SR as f32).sin() * 0.5;
                [v, v]
            })
            .collect()
    }

    fn run(speed: f32, input: &[f32]) -> Vec<f32> {
        let mut s = Stretch::new(SR, 2);
        s.set_speed(speed);
        let mut out = Vec::new();
        for &x in input {
            s.push(x);
            while let Some(y) = s.pop() {
                out.push(y);
            }
        }
        out
    }

    /// Frequency from upward zero crossings of the left channel, skipping the fade-in.
    fn frequency(stereo: &[f32]) -> f32 {
        let left: Vec<f32> = stereo
            .iter()
            .step_by(2)
            .copied()
            .skip(SR as usize / 10)
            .collect();
        let ups = left
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        ups as f32 / (left.len() as f32 / SR as f32)
    }

    #[test]
    fn faster_and_slower_keep_the_pitch() {
        let input = sine(4.0, 220.0);
        for speed in [0.75, 1.5, 2.0, 3.0] {
            let out = run(speed, &input);
            let expected = input.len() as f32 / speed;
            let ratio = out.len() as f32 / expected;
            assert!(
                (0.95..1.02).contains(&ratio),
                "speed {speed}: length ratio {ratio}"
            );
            let f = frequency(&out);
            assert!((f - 220.0).abs() < 220.0 * 0.03, "speed {speed}: {f} Hz");
        }
    }

    #[test]
    fn output_is_bounded_and_smooth() {
        let out = run(1.5, &sine(2.0, 300.0));
        let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak <= 0.55, "peak {peak}");
        // Aligned frames: no jump between neighbours much bigger than the sine's own slope.
        let max_step = out
            .iter()
            .step_by(2)
            .collect::<Vec<_>>()
            .windows(2)
            .skip(SR as usize / 10)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        let slope = 0.5 * std::f32::consts::TAU * 300.0 / SR as f32;
        assert!(max_step < slope * 2.0, "step {max_step} vs slope {slope}");
    }

    #[test]
    fn speed_is_clamped() {
        let mut s = Stretch::new(SR, 1);
        s.set_speed(10.0);
        assert_eq!(s.speed(), MAX_SPEED);
        s.set_speed(0.1);
        assert_eq!(s.speed(), MIN_SPEED);
    }
}

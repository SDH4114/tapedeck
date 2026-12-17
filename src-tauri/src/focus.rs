//! Pomodoro and sleep timers. Pure state machines: time comes in as `Instant`,
//! so tests drive them without sleeping.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Radio level during a break, relative to the user's volume.
pub const BREAK_RADIO_GAIN: f32 = 0.15;
/// The sleep timer fades everything out over its last stretch.
pub const SLEEP_FADE: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct PomodoroConfig {
    pub focus_min: u32,
    pub short_break_min: u32,
    pub long_break_min: u32,
    pub long_break_every: u32,
}

impl Default for PomodoroConfig {
    fn default() -> Self {
        Self {
            focus_min: 25,
            short_break_min: 5,
            long_break_min: 15,
            long_break_every: 4,
        }
    }
}

impl PomodoroConfig {
    /// Keeps values usable whatever the UI or an old settings file sends.
    pub fn sanitized(self) -> Self {
        Self {
            focus_min: self.focus_min.clamp(1, 180),
            short_break_min: self.short_break_min.clamp(1, 60),
            long_break_min: self.long_break_min.clamp(1, 90),
            long_break_every: self.long_break_every.clamp(1, 12),
        }
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Focus,
    ShortBreak,
    LongBreak,
}

impl Phase {
    pub fn is_break(self) -> bool {
        matches!(self, Phase::ShortBreak | Phase::LongBreak)
    }
}

pub struct Pomodoro {
    config: PomodoroConfig,
    phase: Phase,
    /// Set while running.
    ends_at: Option<Instant>,
    /// Set while paused.
    paused_left: Option<Duration>,
    /// Focus sessions finished since the last long break.
    done: u32,
}

impl Pomodoro {
    pub fn new(config: PomodoroConfig) -> Self {
        Self {
            config: config.sanitized(),
            phase: Phase::Idle,
            ends_at: None,
            paused_left: None,
            done: 0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn done(&self) -> u32 {
        self.done
    }

    pub fn config(&self) -> PomodoroConfig {
        self.config
    }

    /// New durations apply from the next phase on.
    pub fn set_config(&mut self, config: PomodoroConfig) {
        self.config = config.sanitized();
    }

    pub fn running(&self) -> bool {
        self.ends_at.is_some()
    }

    fn length(&self, phase: Phase) -> Duration {
        let min = match phase {
            Phase::Idle => 0,
            Phase::Focus => self.config.focus_min,
            Phase::ShortBreak => self.config.short_break_min,
            Phase::LongBreak => self.config.long_break_min,
        };
        Duration::from_secs(u64::from(min) * 60)
    }

    fn enter(&mut self, phase: Phase, now: Instant) {
        self.phase = phase;
        self.paused_left = None;
        self.ends_at = (phase != Phase::Idle).then(|| now + self.length(phase));
    }

    fn next_phase(&mut self) -> Phase {
        match self.phase {
            Phase::Focus => {
                self.done += 1;
                if self.done >= self.config.long_break_every {
                    Phase::LongBreak
                } else {
                    Phase::ShortBreak
                }
            }
            Phase::LongBreak => {
                self.done = 0;
                Phase::Focus
            }
            Phase::Idle | Phase::ShortBreak => Phase::Focus,
        }
    }

    /// Start from idle, pause while running, resume while paused.
    pub fn toggle(&mut self, now: Instant) {
        if let Some(end) = self.ends_at {
            self.paused_left = Some(end.saturating_duration_since(now));
            self.ends_at = None;
        } else if let Some(left) = self.paused_left.take() {
            self.ends_at = Some(now + left);
        } else {
            self.enter(Phase::Focus, now);
        }
    }

    /// Ends the current phase early, as if its time ran out. Returns the new phase.
    pub fn skip(&mut self, now: Instant) -> Phase {
        let next = self.next_phase();
        self.enter(next, now);
        next
    }

    pub fn reset(&mut self) {
        self.phase = Phase::Idle;
        self.ends_at = None;
        self.paused_left = None;
        self.done = 0;
    }

    /// Advances when the running phase is over. Returns the phase just entered.
    pub fn tick(&mut self, now: Instant) -> Option<Phase> {
        let end = self.ends_at?;
        (now >= end).then(|| self.skip(now))
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        match (self.ends_at, self.paused_left) {
            (Some(end), _) => end.saturating_duration_since(now),
            (None, Some(left)) => left,
            // Idle shows what Start would give: a full focus session.
            (None, None) if self.phase == Phase::Idle => self.length(Phase::Focus),
            (None, None) => self.length(self.phase),
        }
    }
}

#[derive(Default)]
pub struct SleepTimer {
    ends_at: Option<Instant>,
}

impl SleepTimer {
    /// `minutes == 0` cancels the timer.
    pub fn set(&mut self, minutes: u32, now: Instant) {
        self.ends_at = (minutes > 0).then(|| now + Duration::from_secs(u64::from(minutes) * 60));
    }

    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.ends_at.map(|end| end.saturating_duration_since(now))
    }

    /// 1.0 until the fade window, then down to 0.0 linearly.
    pub fn gain(&self, now: Instant) -> f32 {
        match self.remaining(now) {
            Some(left) if left < SLEEP_FADE => left.as_secs_f32() / SLEEP_FADE.as_secs_f32(),
            _ => 1.0,
        }
    }

    /// True once, when the time is up; the timer is then cleared.
    pub fn tick(&mut self, now: Instant) -> bool {
        match self.ends_at {
            Some(end) if now >= end => {
                self.ends_at = None;
                true
            }
            _ => false,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct FocusState {
    pub phase: Phase,
    pub running: bool,
    pub remaining_secs: u64,
    pub done: u32,
    pub config: PomodoroConfig,
    pub sleep_remaining_secs: Option<u64>,
    /// Pause at the end of the current chapter (set by the app, not the timer).
    pub sleep_chapter: bool,
}

/// Whole seconds, rounded up, so a fresh 25:00 timer does not show 24:59.
fn ceil_secs(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

pub fn snapshot(p: &Pomodoro, s: &SleepTimer, now: Instant) -> FocusState {
    FocusState {
        phase: p.phase(),
        running: p.running(),
        remaining_secs: ceil_secs(p.remaining(now)),
        done: p.done(),
        config: p.config(),
        sleep_remaining_secs: s.remaining(now).map(ceil_secs),
        sleep_chapter: false,
    }
}

/// "24:13" style, hours only when needed.
pub fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn cfg() -> PomodoroConfig {
        PomodoroConfig {
            focus_min: 25,
            short_break_min: 5,
            long_break_min: 15,
            long_break_every: 2,
        }
    }

    #[test]
    fn starts_idle_and_toggle_starts_focus() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(cfg());
        assert_eq!(p.phase(), Phase::Idle);
        assert!(p.tick(t0 + 100 * MIN).is_none());
        p.toggle(t0);
        assert_eq!(p.phase(), Phase::Focus);
        assert!(p.running());
        assert_eq!(p.remaining(t0), 25 * MIN);
    }

    #[test]
    fn full_cycle_with_long_break() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(cfg());
        p.toggle(t0);
        let mut t = t0;
        let mut phases = Vec::new();
        for _ in 0..5 {
            t += p.remaining(t);
            phases.push(p.tick(t).unwrap());
        }
        assert_eq!(
            phases,
            vec![
                Phase::ShortBreak,
                Phase::Focus,
                Phase::LongBreak,
                Phase::Focus,
                Phase::ShortBreak
            ]
        );
    }

    #[test]
    fn idle_shows_the_next_focus_length() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(cfg());
        assert_eq!(p.remaining(t0), 25 * MIN);
        p.toggle(t0);
        p.reset();
        assert_eq!(p.remaining(t0), 25 * MIN);
        p.set_config(PomodoroConfig {
            focus_min: 50,
            ..cfg()
        });
        assert_eq!(p.remaining(t0), 50 * MIN);
    }

    #[test]
    fn tick_before_end_does_nothing() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(cfg());
        p.toggle(t0);
        assert!(p.tick(t0 + 24 * MIN).is_none());
        assert_eq!(p.phase(), Phase::Focus);
    }

    #[test]
    fn pause_freezes_remaining_and_resume_continues() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(cfg());
        p.toggle(t0);
        p.toggle(t0 + 10 * MIN);
        assert!(!p.running());
        assert_eq!(p.remaining(t0 + 60 * MIN), 15 * MIN);
        assert!(p.tick(t0 + 60 * MIN).is_none(), "paused timer never fires");
        p.toggle(t0 + 60 * MIN);
        assert_eq!(p.remaining(t0 + 60 * MIN), 15 * MIN);
        assert_eq!(p.tick(t0 + 75 * MIN), Some(Phase::ShortBreak));
    }

    #[test]
    fn skip_and_reset() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(cfg());
        p.toggle(t0);
        assert_eq!(p.skip(t0), Phase::ShortBreak);
        assert_eq!(p.done(), 1);
        assert_eq!(p.remaining(t0), 5 * MIN);
        p.reset();
        assert_eq!(p.phase(), Phase::Idle);
        assert_eq!(p.done(), 0);
        assert!(!p.running());
    }

    #[test]
    fn config_is_sanitized_and_applies_to_next_phase() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(PomodoroConfig {
            focus_min: 0,
            short_break_min: 999,
            long_break_min: 15,
            long_break_every: 0,
        });
        assert_eq!(p.config().focus_min, 1);
        assert_eq!(p.config().short_break_min, 60);
        assert_eq!(p.config().long_break_every, 1);
        p.toggle(t0);
        p.set_config(cfg());
        assert_eq!(p.remaining(t0), MIN, "running phase keeps its length");
    }

    #[test]
    fn sleep_timer_fades_then_fires_once() {
        let t0 = Instant::now();
        let mut s = SleepTimer::default();
        assert_eq!(s.gain(t0), 1.0);
        s.set(1, t0);
        assert_eq!(s.gain(t0 + Duration::from_secs(10)), 1.0);
        let g = s.gain(t0 + Duration::from_secs(45));
        assert!((g - 0.5).abs() < 1e-3, "{g}");
        assert!(!s.tick(t0 + Duration::from_secs(59)));
        assert!(s.tick(t0 + MIN));
        assert!(!s.tick(t0 + 2 * MIN));
        assert_eq!(s.remaining(t0), None);
        assert_eq!(s.gain(t0 + 2 * MIN), 1.0);
    }

    #[test]
    fn sleep_timer_zero_cancels() {
        let t0 = Instant::now();
        let mut s = SleepTimer::default();
        s.set(30, t0);
        s.set(0, t0);
        assert_eq!(s.remaining(t0), None);
    }

    #[test]
    fn snapshot_rounds_up_and_clock_formats() {
        let t0 = Instant::now();
        let mut p = Pomodoro::new(cfg());
        p.toggle(t0);
        let snap = snapshot(&p, &SleepTimer::default(), t0 + Duration::from_millis(300));
        assert_eq!(snap.remaining_secs, 25 * 60);
        assert_eq!(clock(25 * 60), "25:00");
        assert_eq!(clock(59), "00:59");
        assert_eq!(clock(3600 + 61), "1:01:01");
    }
}

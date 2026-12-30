//! Decides how many connections to run, from measured throughput alone.
use std::time::{Duration, Instant};

const GOOD_GAIN: f64 = 1.10;
const KEEP_GAIN: f64 = 1.03;
/// Twice the connections and nearly twice the speed: nothing is shared yet, so each connection
/// has a limit of its own and all of them can be opened at once.
const CLEAR_GAIN: f64 = 1.6;
/// The same, comparing one connection among many with the first while it was alone.
const UNDISTURBED: f64 = 0.75;
/// Bytes per second. A line this fast has room for many more connections.
const FAST: f64 = 30e6;
/// Data per connection that makes a short reading trustworthy.
const SAMPLE: u64 = 100_000;

/// So few connections are never too many. Trying fewer would only cost speed.
const FEW: usize = 8;
/// A server may still count a connection that has just been closed.
const FORGIVE_EVERY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// Doubling until extra connections stop helping.
    Ramp,
    /// Settled; try a nearby level now and then.
    Hold { until: Instant },
    /// Running a trial level; `base` is what we return to if it does not help.
    Trial { base: usize, base_rate: f64 },
}

pub struct Controller {
    target: usize,
    max: usize,
    /// Upper limit learned from the server refusing connections.
    ceiling: usize,
    fixed: bool,
    phase: Phase,
    previous: Option<(usize, f64)>,
    level_since: Instant,
    window: Option<(Instant, u64)>,
    hold_for: Duration,
    try_up: bool,
    blocked_until: Option<Instant>,
    /// How long to wait before testing a learned limit again.
    retest: Duration,
    /// The most connections that worked at once, and when a refusal below that was last ignored.
    proven: usize,
    forgiven: Option<Instant>,
    /// Total speed at which more connections stopped helping.
    line: Option<f64>,
    /// Climb as soon as a short reading is clear. Holds the shortest time to measure.
    quick: Option<Duration>,
    /// When the first connection began to deliver, and the bytes by then.
    first: Option<(Instant, u64)>,
    /// Speed of the first connection while it was the only one.
    alone: Option<f64>,
    /// The file's length and the seconds from which twice the connections are worth opening.
    crowd: Option<(u64, f64)>,
    /// Take a larger first step on a fast line.
    pub big_step: bool,
}

impl Controller {
    pub fn new(now: Instant, start: usize, max: usize, fixed: bool) -> Self {
        let max = max.max(1);
        Self {
            target: start.clamp(1, max),
            max,
            ceiling: max,
            fixed,
            phase: Phase::Ramp,
            previous: None,
            level_since: now,
            window: None,
            hold_for: Duration::from_secs(8),
            try_up: true,
            blocked_until: None,
            retest: Duration::from_secs(5),
            proven: 0,
            forgiven: None,
            line: None,
            quick: None,
            first: None,
            alone: None,
            crowd: None,
            big_step: false,
        }
    }

    /// Allows short readings. `distance` is the time to the server and back: replies start
    /// slowly and need several round trips to reach their speed.
    pub fn climb_quickly(&mut self, distance: Duration) {
        self.quick = Some((distance * 4).clamp(Duration::from_millis(45), Duration::from_millis(500)));
    }

    /// Allows twice the connections where each has a limit of its own, if the rest of the `len`
    /// bytes would still take `secs` seconds.
    pub fn crowd(&mut self, len: u64, secs: f64) {
        self.crowd = Some((len, secs));
    }

    fn widen(&mut self, bytes: u64, each: f64) {
        if let Some((len, secs)) = self.crowd
            && self.ceiling == self.max
            && len.saturating_sub(bytes) as f64 > each * self.max as f64 * secs
        {
            self.crowd = None;
            self.max *= 2;
            self.ceiling = self.max;
        }
    }

    pub fn target(&self) -> usize {
        self.target
    }

    pub fn ceiling(&self) -> usize {
        self.ceiling
    }

    /// The speed of the line, once more connections have brought no gain. Unknown if the
    /// search ended for another reason, such as a refusal.
    pub fn line_rate(&self) -> Option<f64> {
        self.line
    }

    /// The level worth remembering, given what was `known` before. Short downloads end
    /// during the ramp; the last level measured there counts, but only to raise the figure.
    pub fn best(&self, known: Option<usize>) -> Option<usize> {
        match self.phase {
            Phase::Ramp => self.previous.map(|(n, _)| n.max(known.unwrap_or(0))),
            Phase::Trial { base, .. } => Some(base),
            Phase::Hold { .. } => Some(self.target),
        }
    }

    fn set(&mut self, now: Instant, n: usize) {
        self.target = n.clamp(1, self.ceiling);
        self.level_since = now;
        self.window = None;
    }

    fn hold(&mut self, now: Instant) {
        self.phase = Phase::Hold { until: now + self.hold_for };
        self.window = None;
    }

    /// The server refused a connection while `healthy` others were working.
    pub fn limit_hit(&mut self, now: Instant, healthy: usize, wait: Duration) {
        if healthy < self.proven && self.forgiven.is_none_or(|t| now - t > FORGIVE_EVERY) {
            self.forgiven = Some(now);
            self.ceiling = self.ceiling.min(self.proven);
            self.target = self.target.min(self.ceiling);
            self.blocked_until = Some(now + wait.max(self.retest));
            return;
        }
        self.proven = healthy;
        self.ceiling = healthy.clamp(1, self.max).min(self.ceiling);
        self.blocked_until = Some(now + wait.max(self.retest));
        self.retest = (self.retest * 2).min(Duration::from_secs(120));
        self.target = self.target.min(self.ceiling);
        self.line = None;
        self.hold(now);
    }

    /// `n` more ways to reach the file have opened, so what was learned may no longer hold.
    /// Adds connections to try them with.
    pub fn new_routes(&mut self, now: Instant, n: usize) {
        if self.fixed {
            return;
        }
        self.ceiling = self.max;
        self.blocked_until = None;
        self.previous = None;
        self.phase = Phase::Ramp;
        self.line = None;
        self.set(now, self.target + n.min(8));
    }

    /// The server cannot serve ranges, so only one connection is useful.
    pub fn force_single(&mut self) {
        self.ceiling = 1;
        self.max = 1;
        self.target = 1;
        self.fixed = true;
    }

    /// Call a few times a second with total bytes received and live connections.
    pub fn tick(&mut self, now: Instant, bytes: u64, connected: usize) {
        self.proven = self.proven.max(connected);
        if self.blocked_until.is_some_and(|t| now >= t) {
            // Let the ceiling creep back up in case the refusal was temporary.
            self.ceiling = (self.ceiling + self.ceiling.div_ceil(4)).min(self.max);
            self.blocked_until = (self.ceiling < self.max).then(|| now + self.retest);
        }
        if self.fixed {
            return;
        }
        match (self.first, connected) {
            (None, 1) => self.first = Some((now, bytes)),
            (Some((t, b)), 1) if now - t >= self.quick.unwrap_or(Duration::MAX) && bytes - b >= SAMPLE => {
                self.alone = Some((bytes - b) as f64 / (now - t).as_secs_f64());
            }
            _ => {}
        }
        if let Phase::Hold { until } = self.phase
            && now < until
        {
            return;
        }

        // Wait for connections to open and leave slow start before measuring.
        let at_level = now - self.level_since;
        // The ramp hurries, because short downloads end before a careful one pays off.
        // Any overshoot is corrected by the downward trials later.
        let ramp = matches!(self.phase, Phase::Ramp);
        let quick = self.quick.filter(|_| ramp);
        let settle = if quick.is_some() { Duration::ZERO } else { Duration::from_millis(if ramp { 300 } else { 1000 }) };
        // A surplus connection first finishes its piece. Until then the speed is that of the old
        // level, and fewer connections would seem to be just as good.
        let leaving = matches!(self.phase, Phase::Trial { base, .. } if self.target < base) && connected > self.target;
        let ready = connected * 10 >= self.target * 8 && at_level >= settle && !leaving;
        if self.window.is_none() {
            if leaving && at_level < Duration::from_secs(30) {
                return;
            }
            if ready || at_level >= Duration::from_secs(3) {
                self.window = Some((now, bytes));
            }
            return;
        }
        let (t0, b0) = self.window.unwrap();
        let length = Duration::from_millis(if ramp { 500 } else { 2000 });
        let rate = (bytes - b0) as f64 / (now - t0).as_secs_f64().max(0.001);
        if now - t0 < length {
            let enough = quick.is_some_and(|q| now - t0 >= q && bytes - b0 >= SAMPLE * connected as u64);
            let undisturbed = self.alone.is_some_and(|a| rate / connected as f64 >= a * UNDISTURBED);
            if enough && undisturbed && self.target == self.ceiling {
                // A download that began with all its connections.
                self.widen(bytes, rate / connected as f64);
            }
            if enough && self.target < self.ceiling {
                let next = match self.previous {
                    // Nothing to compare with yet, and one more step costs little.
                    None if !undisturbed => self.target * if self.big_step && rate > FAST { 4 } else { 2 },
                    Some((_, before)) if !undisturbed && rate < before * CLEAR_GAIN => return,
                    _ => self.ceiling,
                };
                self.previous = Some((self.target, rate));
                let next = if next == self.ceiling {
                    self.widen(bytes, rate / connected.max(1) as f64);
                    self.ceiling
                } else {
                    next
                };
                self.set(now, next);
            }
            return;
        }

        match self.phase {
            Phase::Ramp => {
                let gain = match self.previous {
                    Some((_, before)) if before > 0.0 => rate / before,
                    _ => f64::INFINITY,
                };
                if self.target == self.ceiling && gain.is_finite() && gain >= CLEAR_GAIN {
                    self.widen(bytes, rate / connected.max(1) as f64);
                }
                if gain >= GOOD_GAIN && self.target < self.ceiling {
                    self.previous = Some((self.target, rate));
                    let next = self.target * 2;
                    self.set(now, next);
                } else {
                    self.line = (gain < GOOD_GAIN).then_some(rate);
                    self.try_up = false;
                    if gain < KEEP_GAIN && let Some((n, _)) = self.previous {
                        self.set(now, n);
                    }
                    self.hold(now);
                }
            }
            Phase::Hold { .. } => {
                let n = self.target;
                let up = (n + n.div_ceil(4)).min(self.ceiling);
                let down = if n <= FEW { n } else { n - n / 5 };
                let next = if self.try_up { up } else { down };
                self.try_up = !self.try_up;
                if next == n {
                    self.hold(now);
                } else {
                    self.phase = Phase::Trial { base: n, base_rate: rate };
                    self.set(now, next);
                }
            }
            Phase::Trial { base, base_rate } => {
                let gain = rate / base_rate.max(1.0);
                let keep = if self.target > base { gain > 1.05 } else { gain > 0.99 };
                let up = self.target > base;
                self.line = if up && keep { None } else { Some(if keep { rate } else { base_rate }) };
                if keep {
                    // Keep going the same way soon, while conditions are changing.
                    self.try_up = self.target > base;
                    self.hold_for = Duration::from_secs(4);
                } else {
                    self.set(now, base);
                    self.hold_for = (self.hold_for * 2).min(Duration::from_secs(60));
                }
                self.hold(now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the controller against a simulated server and returns the final level.
    fn simulate(start: usize, secs: u64, rate: impl Fn(usize) -> f64) -> usize {
        let t0 = Instant::now();
        let mut c = Controller::new(t0, start, 128, false);
        let mut bytes = 0.0;
        for i in 1..secs * 4 {
            bytes += rate(c.target()) / 4.0;
            c.tick(t0 + Duration::from_millis(250 * i), bytes as u64, c.target());
        }
        c.best(None).unwrap()
    }

    #[test]
    fn climbs_when_each_connection_is_capped() {
        assert_eq!(simulate(8, 15, |n| n as f64 * 1e6), 128);
    }

    /// Levels over time with short readings. `rate` gets the connections and the seconds passed.
    fn quick(distance: u64, latency: u64, rate: impl Fn(usize, f64) -> f64) -> Vec<(u64, usize)> {
        let t0 = Instant::now();
        let mut c = Controller::new(t0, 16, 128, false);
        c.climb_quickly(Duration::from_millis(distance));
        let (mut bytes, mut connected, mut levels) = (0.0, 1, vec![(0, 16)]);
        for ms in (0..4000).step_by(25) {
            bytes += rate(connected, ms as f64 / 1000.0) / 40.0;
            c.tick(t0 + Duration::from_millis(ms), bytes as u64, connected);
            if c.target() != levels.last().unwrap().1 {
                levels.push((ms, c.target()));
            }
            // New connections deliver some time after they are asked for.
            if ms >= levels.last().unwrap().0 + latency {
                connected = c.target();
            }
        }
        levels
    }

    #[test]
    fn a_limit_per_connection_is_recognised_at_once() {
        let l = quick(1, 0, |n, _| n as f64 * 2.5e6);
        assert!(l.last().unwrap().1 == 128 && l.last().unwrap().0 <= 250, "{l:?}");
        // The first connection was alone long enough to serve as the measure.
        let l = quick(1, 100, |n, _| n as f64 * 2.5e6);
        assert_eq!(l.iter().map(|x| x.1).collect::<Vec<_>>(), [16, 128], "{l:?}");
    }

    #[test]
    fn a_long_download_from_a_limiting_site_gets_twice_the_connections() {
        let run = |len: u64, rate: fn(usize) -> f64| {
            let t0 = Instant::now();
            let mut c = Controller::new(t0, 16, 128, false);
            c.climb_quickly(Duration::from_millis(1));
            c.crowd(len, 0.5);
            let mut bytes = 0.0;
            for i in 0..80 {
                bytes += rate(c.target()) / 40.0;
                c.tick(t0 + Duration::from_millis(25 * i), bytes as u64, c.target());
            }
            c.target()
        };
        assert_eq!(run(1_000_000_000, |n| n as f64 * 2.5e6), 256);
        // Begun with 128 at once, and all but the first deliver later.
        let t0 = Instant::now();
        let mut c = Controller::new(t0, 128, 128, false);
        c.climb_quickly(Duration::from_millis(1));
        c.crowd(3_000_000_000, 0.5);
        let (mut bytes, mut most) = (0.0, 0);
        for i in 0..40 {
            let connected = if i < 5 { 1 } else { c.target() };
            bytes += connected as f64 * 2.5e6 / 40.0;
            c.tick(t0 + Duration::from_millis(25 * i), bytes as u64, connected);
            most = most.max(c.target());
        }
        assert_eq!(most, 256);
        // Without short readings.
        let mut c = Controller::new(t0, 32, 128, false);
        c.crowd(9_000_000_000, 0.5);
        for i in 1..60 {
            c.tick(t0 + Duration::from_millis(100 * i), i * 250_000 * c.target() as u64, c.target());
        }
        assert_eq!(c.ceiling(), 256);
        assert_eq!(run(100_000_000, |n| n as f64 * 2.5e6), 128, "nearly done");
        assert!(run(1_000_000_000, |_| 1e8) <= 32, "the line is the limit");
    }

    #[test]
    fn short_readings_do_not_flood_a_full_line() {
        for speed in [2e6, 12.5e6, 125e6] {
            let l = quick(1, 0, |_, _| speed);
            assert!(l.iter().all(|x| x.1 <= 32) && l.last().unwrap().1 <= 32, "{l:?}");
        }
        // Far away: every connection doubles its speed per round trip until the line is full.
        let l = quick(80, 160, |n, t| (n as f64 * 180e3 * 2f64.powf(t / 0.08)).min(12.5e6));
        assert!(l.iter().all(|x| x.1 <= 32), "{l:?}");
    }

    #[test]
    fn stays_low_when_the_line_is_already_full() {
        assert!(simulate(8, 60, |_| 1e8) <= 8);
    }

    #[test]
    fn stops_near_the_knee() {
        let n = simulate(8, 60, |n| (n as f64 * 1e6).min(30e6));
        assert!((26..=64).contains(&n), "settled at {n}");
    }

    #[test]
    fn knows_a_full_line_from_other_limits() {
        let run = |max, rate: fn(usize) -> f64| {
            let t0 = Instant::now();
            let (mut c, mut bytes) = (Controller::new(t0, 16, max, false), 0.0);
            for i in 1..80 {
                bytes += rate(c.target()) / 10.0;
                c.tick(t0 + Duration::from_millis(100 * i), bytes as u64, c.target());
            }
            c.line_rate()
        };
        assert!(run(128, |_| 1e8).is_some_and(|r| (r / 1e8 - 1.0).abs() < 0.1));
        assert_eq!(run(32, |n| n as f64 * 1e6), None, "our own maximum is not the line's");
        let mut c = Controller::new(Instant::now(), 32, 128, false);
        c.line = Some(1.0);
        c.limit_hit(Instant::now(), 6, Duration::ZERO);
        assert_eq!(c.line_rate(), None);
    }

    #[test]
    fn short_downloads_still_teach_something() {
        let t0 = Instant::now();
        let mut c = Controller::new(t0, 16, 128, false);
        assert_eq!(c.best(None), None);
        for i in 1..=20 {
            c.tick(t0 + Duration::from_millis(100 * i), i * c.target() as u64 * 100_000, c.target());
        }
        assert_eq!(c.best(None), Some(32));
        assert_eq!(c.best(Some(64)), Some(64));
    }

    #[test]
    fn fewer_connections_are_judged_once_the_others_have_left() {
        let t0 = Instant::now();
        let mut c = Controller::new(t0, 16, 128, false);
        c.limit_hit(t0, 10, Duration::from_secs(1000));
        let (mut bytes, mut connected, mut below) = (0, 10, 0);
        for i in 1..1200u64 {
            // Each has a limit of its own and takes 6 s to finish its piece.
            bytes += connected as u64 * 250_000;
            c.tick(t0 + Duration::from_millis(100 * i), bytes, connected);
            if c.target() >= connected || i % 60 == 0 {
                connected = c.target();
            }
            assert!(c.target() >= 8, "{i}");
            below += usize::from(connected < 10);
        }
        assert!(below < 200, "{below}");
    }

    #[test]
    fn one_refusal_does_not_disprove_what_worked() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut c = Controller::new(t, 16, 128, false);
        c.tick(at(0), 0, 6);
        c.limit_hit(at(0), 6, Duration::ZERO);
        assert_eq!(c.target(), 6);
        c.limit_hit(at(20), 5, Duration::ZERO);
        assert_eq!((c.target(), c.ceiling()), (6, 6));
        c.limit_hit(at(21), 5, Duration::ZERO);
        assert_eq!((c.target(), c.ceiling()), (5, 5), "refused again: the server has become stricter");
    }

    #[test]
    fn respects_refusals_then_recovers() {
        let t = Instant::now();
        let mut c = Controller::new(t, 32, 128, false);
        c.limit_hit(t, 6, Duration::ZERO);
        assert_eq!((c.target(), c.ceiling()), (6, 6));
        c.tick(t + Duration::from_secs(31), 0, 6);
        assert_eq!(c.ceiling(), 8);
    }
}

//! Whether this computer's clock runs at the right speed.
//!
//! Loski sends Discord 50 packets of music a second, timed by the clock it
//! can see. In Docker on Windows or a Mac that clock belongs to a virtual
//! machine, and it can be a few percent fast or slow: Discord then gets the
//! music too quickly or too slowly, and stretches it to fit, so it sounds
//! rushed one moment and dragging the next. The time of day gives it away:
//! it's set right from outside every little while, and drifts apart from
//! the clock that only counts.

use std::{
    collections::VecDeque,
    sync::atomic::{AtomicI32, Ordering::Relaxed},
    time::{Duration, Instant, SystemTime},
};

pub const SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// The two clocks are compared over ten minutes.
const SAMPLES: usize = 61;
/// Off by less than this doesn't matter: Discord makes up for it unheard.
const FINE: f64 = 0.01;

/// How far off the clock runs, in thousandths: 40 is 4% fast.
static OFF_BY: AtomicI32 = AtomicI32::new(0);

/// How far off the clock runs: 0.04 is 4% fast. `None` when it's fine.
pub fn off_by() -> Option<f64> {
    match OFF_BY.load(Relaxed) {
        0 => None,
        thousandths => Some(f64::from(thousandths) / 1000.0),
    }
}

/// "4.1% fast".
pub fn in_words(off: f64) -> String {
    let way = if off > 0.0 { "fast" } else { "slow" };
    format!("{:.1}% {way}", off.abs() * 100.0)
}

/// Watches the counting clock against the time of day.
pub struct Watch {
    started: Instant,
    /// Seconds by the counting clock, and by the time of day.
    samples: VecDeque<(f64, f64)>,
}

impl Watch {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            samples: VecDeque::new(),
        }
    }

    /// Takes a sample; call it every `SAMPLE_EVERY`. Returns how far off the
    /// clock runs, once that's been watched for long enough.
    pub fn sample(&mut self) -> Option<f64> {
        let day = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        self.samples
            .push_back((self.started.elapsed().as_secs_f64(), day));
        while self.samples.len() > SAMPLES {
            self.samples.pop_front();
        }
        let off = self
            .is_sure()
            .then(|| judge(self.samples.make_contiguous()))
            .flatten();
        OFF_BY.store(off.map_or(0, |o| (o * 1000.0).round() as i32), Relaxed);
        off
    }
}

impl Watch {
    /// Watched for long enough to tell.
    pub fn is_sure(&self) -> bool {
        self.samples.len() >= SAMPLES
    }
}

/// How far off the counting clock runs over `samples`. Both halves have to
/// agree: someone setting the time, or the computer waking from sleep,
/// moves the time of day once, in one of them.
fn judge(samples: &[(f64, f64)]) -> Option<f64> {
    let off = |part: &[(f64, f64)]| -> Option<f64> {
        let (first, last) = (part.first()?, part.last()?);
        let (counted, day) = (last.0 - first.0, last.1 - first.1);
        (counted > 0.0 && day > 0.0).then(|| counted / day - 1.0)
    };
    let half = samples.len() / 2;
    let (early, late) = (off(samples.get(..=half)?)?, off(samples.get(half..)?)?);
    let agree = early.signum() == late.signum() && early.abs() > FINE && late.abs() > FINE;
    agree.then(|| off(samples)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten minutes of samples from a clock running `off` fast, whose time of
    /// day is set right every 32 seconds, the way WSL does it.
    fn samples(off: f64) -> Vec<(f64, f64)> {
        (0..=60)
            .map(|i| {
                let counted = f64::from(i) * 10.0;
                let real = counted / (1.0 + off);
                let since_set = real % 32.0;
                (counted, real + since_set * off)
            })
            .collect()
    }

    #[test]
    fn notices_a_clock_that_runs_fast_or_slow() {
        let fast = judge(&samples(0.041)).unwrap();
        assert!((fast - 0.041).abs() < 0.004, "{fast}");
        let slow = judge(&samples(-0.03)).unwrap();
        assert!((slow + 0.03).abs() < 0.004, "{slow}");
        assert_eq!(judge(&samples(0.0)), None);
        assert_eq!(judge(&samples(0.004)), None);
        assert_eq!(in_words(0.0412), "4.1% fast");
        assert_eq!(in_words(-0.03), "3.0% slow");
    }

    #[test]
    fn setting_the_time_once_isnt_a_bad_clock() {
        let mut set = samples(0.0);
        for sample in &mut set[40..] {
            sample.1 += 3600.0;
        }
        assert_eq!(judge(&set), None);
        let mut back = samples(0.0);
        for sample in &mut back[10..] {
            sample.1 -= 60.0;
        }
        assert_eq!(judge(&back), None);
        assert_eq!(judge(&[]), None);
    }
}

//! Whether Loski is alive, for Docker's health check and the launchers.
//!
//! A task beats every few seconds and writes `loski-health` in the temp
//! folder: when it last beat, when Discord's gateway last said something,
//! and who's listening. `loski health` reads that file back: Docker runs it
//! every 30 seconds, and `loski update` asks it whether anyone's in the call.
//!
//! A watchdog thread, outside the async runtime, ends Loski when the beats
//! stop for 90 seconds: the runtime is stuck, and Docker's restart policy
//! brings Loski back. It counts its own ticks rather than reading the clock,
//! so a computer waking from sleep doesn't look like a freeze.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const BEAT_EVERY: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_secs(10);
/// Ticks in a row without a beat before Loski counts as stuck (90 s).
const STUCK_TICKS: u32 = 9;
/// `loski health` calls Loski stuck after this long without a beat.
const STALE_SECS: u64 = 60;
/// Discord's gateway answers a heartbeat every 41 seconds or so; this long
/// without a word means Loski is cut off from Discord.
const GATEWAY_QUIET_SECS: u64 = 180;

static BEATS: AtomicU64 = AtomicU64::new(0);
/// Unix seconds of the gateway's last event; 0 before the first one.
static GATEWAY: AtomicU64 = AtomicU64::new(0);
static LISTENERS: AtomicU32 = AtomicU32::new(0);
static PLAYING: AtomicBool = AtomicBool::new(false);

fn file() -> PathBuf {
    std::env::temp_dir().join("loski-health")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Discord's gateway sent something.
pub fn gateway_heard() {
    GATEWAY.store(now(), Relaxed);
}

/// How many people are in Loski's call, and whether music is playing.
pub fn set_room(listeners: usize, playing: bool) {
    LISTENERS.store(listeners.min(u32::MAX as usize) as u32, Relaxed);
    PLAYING.store(playing, Relaxed);
}

/// Starts the beat and the watchdog. Call it from inside the runtime.
pub fn start() {
    tokio::spawn(async {
        let mut every = tokio::time::interval(BEAT_EVERY);
        loop {
            every.tick().await;
            BEATS.fetch_add(1, Relaxed);
            let report = Report {
                beat: now(),
                gateway: GATEWAY.load(Relaxed),
                listeners: LISTENERS.load(Relaxed),
                playing: PLAYING.load(Relaxed),
            };
            if let Err(e) = report.save() {
                tracing::debug!("couldn't write the health file: {e}");
            }
        }
    });
    let spawned = std::thread::Builder::new()
        .name("watchdog".into())
        .spawn(watchdog);
    if let Err(e) = spawned {
        tracing::warn!("couldn't start the watchdog: {e}");
    }
}

fn watchdog() {
    let mut last = BEATS.load(Relaxed);
    let mut quiet = 0;
    loop {
        std::thread::sleep(TICK);
        let beats = BEATS.load(Relaxed);
        if beats != last {
            last = beats;
            quiet = 0;
            continue;
        }
        quiet += 1;
        if quiet >= STUCK_TICKS {
            tracing::error!("Loski has been stuck for 90 seconds; restarting");
            // Give the log file's writer a moment to catch up.
            std::thread::sleep(Duration::from_millis(500));
            std::process::exit(70);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Report {
    beat: u64,
    gateway: u64,
    listeners: u32,
    playing: bool,
}

impl Report {
    fn save(&self) -> std::io::Result<()> {
        let text = format!(
            "beat={}\ngateway={}\nlisteners={}\nplaying={}\n",
            self.beat, self.gateway, self.listeners, self.playing as u8
        );
        // Written whole and swapped in, so a reader never sees half of it.
        let path = file();
        let partial = path.with_extension("tmp");
        std::fs::write(&partial, text)?;
        std::fs::rename(partial, path)
    }

    fn parse(text: &str) -> Option<Report> {
        let mut report = Report {
            beat: 0,
            gateway: 0,
            listeners: 0,
            playing: false,
        };
        for line in text.lines() {
            let (key, value) = line.split_once('=')?;
            match key {
                "beat" => report.beat = value.parse().ok()?,
                "gateway" => report.gateway = value.parse().ok()?,
                "listeners" => report.listeners = value.parse().ok()?,
                "playing" => report.playing = value == "1",
                _ => {}
            }
        }
        (report.beat > 0).then_some(report)
    }

    /// What's wrong, if anything, at `now`.
    fn problem(&self, now: u64) -> Option<String> {
        let since_beat = now.saturating_sub(self.beat);
        if since_beat > STALE_SECS {
            return Some(format!("stuck: no sign of life for {since_beat} s"));
        }
        // Before the first gateway event Loski is still starting, or
        // waiting on its setup page.
        let since_gateway = now.saturating_sub(self.gateway);
        if self.gateway > 0 && since_gateway > GATEWAY_QUIET_SECS {
            return Some(format!("cut off from Discord for {since_gateway} s"));
        }
        None
    }
}

/// `loski health`: prints how Loski is doing and exits 0 when it's fine.
/// `loski health listeners` prints only how many people are in the call
/// (for `loski update`), or nothing when that isn't known.
pub fn command(what: Option<&str>) -> i32 {
    let report = std::fs::read_to_string(file())
        .ok()
        .and_then(|text| Report::parse(&text));
    let Some(report) = report else {
        if what != Some("listeners") {
            println!("not running (no health file yet)");
        }
        return 1;
    };
    if what == Some("listeners") {
        println!("{}", report.listeners);
        return 0;
    }
    match report.problem(now()) {
        Some(problem) => {
            println!("{problem}");
            1
        }
        None => {
            let playing = if report.playing { ", playing" } else { "" };
            println!("healthy: {} in the call{playing}", report.listeners);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(beat: u64, gateway: u64) -> Report {
        Report {
            beat,
            gateway,
            listeners: 2,
            playing: true,
        }
    }

    #[test]
    fn round_trip() {
        let r = report(1_000, 990);
        let text = format!(
            "beat={}\ngateway={}\nlisteners={}\nplaying={}\n",
            r.beat, r.gateway, r.listeners, r.playing as u8
        );
        assert_eq!(Report::parse(&text), Some(r));
        assert_eq!(Report::parse(""), None);
        assert_eq!(Report::parse("beat=x"), None);
    }

    #[test]
    fn problems() {
        assert_eq!(report(1_000, 990).problem(1_030), None);
        assert!(
            report(1_000, 990)
                .problem(1_100)
                .unwrap()
                .starts_with("stuck")
        );
        assert!(
            report(1_000, 700)
                .problem(1_005)
                .unwrap()
                .starts_with("cut off")
        );
        // Still starting: the gateway hasn't said anything yet.
        assert_eq!(report(1_000, 0).problem(1_005), None);
    }
}

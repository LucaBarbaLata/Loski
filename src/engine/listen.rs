//! What you actually listened to, for /history and /stats. A song is filed
//! when it ends or something else starts, with the time it really played.

use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};

use super::{Engine, Inner, Status};
use crate::{spotify::auth::now_unix, store::HistoryEntry, taste, track::TrackInfo};

/// Spotify counts a play after 30 seconds, and so does Loski.
const COUNTS_AFTER: Duration = Duration::from_secs(30);

/// Who's in the call with the music, for the history.
#[derive(Debug, Clone)]
pub struct Audience {
    /// Everyone but you (Discord user ids).
    pub friends: Vec<u64>,
    pub you: bool,
    /// The server the call is in.
    pub guild: Option<u64>,
}

impl Default for Audience {
    fn default() -> Self {
        Self {
            friends: Vec::new(),
            you: true,
            guild: None,
        }
    }
}

/// A song that counted as played, kept until Loski leaves voice for the
/// goodbye recap.
#[derive(Debug, Clone)]
pub struct Played {
    pub track: Arc<TrackInfo>,
    pub started_at: i64,
    pub listened_ms: u64,
    /// Friends in the call while it played (Discord user ids).
    pub with: Vec<u64>,
}

pub(super) struct Listen {
    track: Arc<TrackInfo>,
    started_at: i64,
    pub(super) heard: Duration,
    last: Instant,
    /// Everyone who was in the call while it played.
    with: BTreeSet<u64>,
    /// You were there for some of it.
    you: bool,
    guild: Option<u64>,
    /// Someone skipped it early on.
    skipped: bool,
}

/// Whether `heard` of a song counts as having played it.
fn counts(heard: Duration, duration_ms: u32) -> bool {
    // A very short song counts once half of it has played.
    let needed = COUNTS_AFTER.min(Duration::from_millis(duration_ms as u64 / 2));
    !heard.is_zero() && heard >= needed
}

/// Time played, counted each tick and saved about once a minute.
#[derive(Default)]
pub(super) struct PlayedClock {
    last: Option<Instant>,
    /// The Unix hour the time below belongs to.
    hour: i64,
    ms: u64,
    saved: Option<Instant>,
}

/// How often the time played is saved.
const SAVE_PLAYED_EVERY: Duration = Duration::from_secs(60);

impl Engine {
    /// Who's in the call, so the history knows who you listened with.
    pub fn set_audience(&self, audience: Audience) {
        let mut g = self.inner.lock();
        // Time so far belongs to whoever was there before.
        g.tick_listen();
        g.audience = audience;
        g.tick_listen();
    }

    /// Whether anyone's in the call to hear the music, for the history.
    pub fn set_alone(&self, alone: bool) {
        let mut g = self.inner.lock();
        if g.alone != alone {
            // Time so far counts as it was.
            g.tick_listen();
            g.alone = alone;
        }
    }

    /// What played since the last call (or since Loski started).
    pub fn take_played(&self) -> Vec<Played> {
        std::mem::take(&mut self.inner.lock().played)
    }
}

impl Inner {
    /// Starts timing `track`, filing whatever was playing before it.
    pub(super) fn begin_listen(&mut self, track: &Arc<TrackInfo>) {
        self.end_listen();
        self.listen = Some(Listen {
            track: track.clone(),
            started_at: now_unix(),
            heard: Duration::ZERO,
            last: Instant::now(),
            with: BTreeSet::new(),
            you: false,
            guild: None,
            skipped: false,
        });
    }

    /// The song playing is about to be skipped by someone. In its first half
    /// that says something about the song; radios go by it (see `taste.rs`).
    pub(super) fn count_skip(&mut self) {
        let early = self
            .current_track()
            .is_some_and(|t| self.clock.position() < t.duration_ms / 2);
        if early
            && !self.alone
            && let Some(listen) = &mut self.listen
        {
            listen.skipped = true;
        }
    }

    /// Adds the time since the last call, if the music was playing to
    /// someone.
    pub(super) fn tick_listen(&mut self) {
        let playing = self.status == Status::Playing && !self.alone;
        if let Some(listen) = &mut self.listen {
            let now = Instant::now();
            if playing {
                listen.heard += now - listen.last;
                listen.with.extend(&self.audience.friends);
                listen.you |= self.audience.you;
                listen.guild = self.audience.guild.or(listen.guild);
            }
            listen.last = now;
        }
    }

    /// Files the current song in the history if it played long enough.
    pub(super) fn end_listen(&mut self) {
        self.tick_listen();
        let Some(listen) = self.listen.take() else {
            return;
        };
        let through = listen.heard >= Duration::from_millis(listen.track.duration_ms as u64 / 2);
        if listen.skipped || (through && !listen.heard.is_zero()) {
            let (store, id, skipped) = (self.store.clone(), listen.track.base62(), listen.skipped);
            tokio::task::spawn_blocking(move || {
                store.update_skips(|skips| {
                    if skipped {
                        taste::skipped(skips, &id, now_unix());
                        return true;
                    }
                    taste::heard_through(skips, &id)
                });
            });
        }
        if !counts(listen.heard, listen.track.duration_ms) {
            return;
        }
        let track = &listen.track;
        let with: Vec<u64> = listen.with.into_iter().collect();
        self.played.push(Played {
            track: track.clone(),
            started_at: listen.started_at,
            listened_ms: listen.heard.as_millis() as u64,
            with: with.clone(),
        });
        let entry = HistoryEntry {
            played_at: listen.started_at,
            uri: track.spotify_uri(),
            title: track.title.clone(),
            artists: track.artists_joined(),
            artist_list: track.artists.clone(),
            cover: track.cover_thumb_url.clone(),
            listened_ms: Some(listen.heard.as_millis() as u64),
            with,
            requested_by: track.requested_by,
            without_you: !listen.you,
            guild: listen.guild,
        };
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.append_history(&entry));
    }

    /// Counts the time since the last tick if the music was playing, and
    /// saves it now and then.
    pub(super) fn tick_played(&mut self) {
        let now = Instant::now();
        let playing = self.status == Status::Playing;
        let clock = &mut self.played_clock;
        if let Some(last) = clock.last.replace(now)
            && playing
        {
            // A stall in between isn't playing time.
            clock.ms += (now - last).min(Duration::from_secs(5)).as_millis() as u64;
        }
        let hour = crate::spotify::auth::now_unix() / 3600;
        if clock.hour == 0 {
            clock.hour = hour;
        }
        let due = hour != clock.hour
            || clock
                .saved
                .is_none_or(|at| at.elapsed() >= SAVE_PLAYED_EVERY);
        if clock.ms > 0 && due {
            let (store, hour, ms) = (self.store.clone(), clock.hour, clock.ms);
            tokio::task::spawn_blocking(move || store.add_played(hour, ms));
            clock.ms = 0;
            clock.saved = Some(now);
        }
        clock.hour = hour;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_count_after_thirty_seconds() {
        let secs = Duration::from_secs;
        assert!(!counts(secs(29), 200_000));
        assert!(counts(secs(30), 200_000));
        // A 20 second song counts after 10 seconds.
        assert!(!counts(secs(9), 20_000));
        assert!(counts(secs(10), 20_000));
        assert!(!counts(Duration::ZERO, 0));
    }
}

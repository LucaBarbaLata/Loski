//! The two players ("decks") songs play on, and the clock that says how
//! far along the song is.

use std::{sync::Arc, time::Instant};

use librespot_core::{Session, SpotifyUri};
use librespot_playback::player::Player;

use crate::track::TrackInfo;

/// What the engine asks of a deck's player: librespot's `Player` when
/// Loski runs, a fake that records every call in the tests.
pub(super) trait DeckPlayer: Send + Sync {
    fn load(&self, uri: SpotifyUri, play: bool, position_ms: u32);
    fn preload(&self, uri: SpotifyUri);
    fn play(&self);
    fn pause(&self);
    fn stop(&self);
    fn seek(&self, position_ms: u32);
    fn set_session(&self, session: Session);
}

impl DeckPlayer for Player {
    fn load(&self, uri: SpotifyUri, play: bool, position_ms: u32) {
        Player::load(self, uri, play, position_ms);
    }

    fn preload(&self, uri: SpotifyUri) {
        Player::preload(self, uri);
    }

    fn play(&self) {
        Player::play(self);
    }

    fn pause(&self) {
        Player::pause(self);
    }

    fn stop(&self) {
        Player::stop(self);
    }

    fn seek(&self, position_ms: u32) {
        Player::seek(self, position_ms);
    }

    fn set_session(&self, session: Session) {
        Player::set_session(self, session);
    }
}

pub(super) struct Deck {
    pub(super) player: Arc<dyn DeckPlayer>,
    /// Request id of our latest load; events from older loads are ignored.
    pub(super) request: Option<u64>,
    /// A load was sent but librespot hasn't assigned it an id yet.
    pub(super) pending: bool,
}

impl Deck {
    pub(super) fn load(&mut self, track: &TrackInfo, play: bool, position_ms: u32) {
        self.pending = true;
        self.request = None;
        self.player.load(track.uri(), play, position_ms);
    }

    pub(super) fn is_current(&self, request: u64) -> bool {
        !self.pending && self.request == Some(request)
    }
}

/// Song position, in the song's own time (a nightcore minute is 48 seconds).
pub(super) struct Clock {
    base_ms: u32,
    since: Option<Instant>,
    rate: f64,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            base_ms: 0,
            since: None,
            rate: 1.0,
        }
    }
}

impl Clock {
    pub(super) fn position(&self) -> u32 {
        let elapsed = self
            .since
            .map_or(0.0, |s| s.elapsed().as_millis() as f64 * self.rate);
        self.base_ms + elapsed as u32
    }

    pub(super) fn set_rate(&mut self, rate: f64) {
        let position = self.position();
        self.rate = rate;
        if self.since.is_some() {
            self.run_from(position);
        } else {
            self.hold_at(position);
        }
    }

    pub(super) fn run_from(&mut self, ms: u32) {
        self.base_ms = ms;
        self.since = Some(Instant::now());
    }

    pub(super) fn hold_at(&mut self, ms: u32) {
        self.base_ms = ms;
        self.since = None;
    }

    pub(super) fn resume(&mut self) {
        if self.since.is_none() {
            self.since = Some(Instant::now());
        }
    }

    /// Silence at the start of the song was skipped: the song is further along.
    pub(super) fn skip(&mut self, ms: u32) {
        self.base_ms += ms;
    }
}

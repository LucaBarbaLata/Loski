//! Follow mode: playing what your own Spotify plays, at the same place in
//! the song.

use std::sync::Arc;

use super::{Engine, Inner, Mode, Notice, Status};
use crate::track::TrackInfo;

/// Follow mode re-syncs when it drifts further than this from your Spotify.
const FOLLOW_MAX_DRIFT_MS: i64 = 3_000;
/// Rough delay between Spotify reporting a position and us playing it.
const FOLLOW_LATENCY_MS: u32 = 250;

pub struct FollowTarget {
    pub track: Arc<TrackInfo>,
    pub playing: bool,
    pub progress_ms: u32,
}

impl Engine {
    pub fn is_following(&self) -> bool {
        matches!(self.inner.lock().mode, Mode::Follow { .. })
    }

    pub fn set_following(&self, on: bool) {
        let mut g = self.inner.lock();
        match (on, &g.mode) {
            (true, Mode::Queue | Mode::Connect { .. }) => {
                g.leave_connect(true);
                g.drop_speed_filter();
                g.stop_decks();
                g.status = Status::Idle;
                g.clock.hold_at(0);
                g.mode = Mode::Follow {
                    track: None,
                    last_playing: None,
                };
                g.notify(Notice::Changed);
            }
            (false, Mode::Follow { .. }) => {
                g.leave_special_mode();
                match g.queue.next_index(true) {
                    Some(index) => g.play_index(index),
                    None => g.notify(Notice::Changed),
                }
            }
            _ => {}
        }
    }

    /// Applies what your Spotify is doing right now (follow mode only).
    pub fn follow_sync(&self, target: Option<FollowTarget>) {
        let mut g = self.inner.lock();
        let Mode::Follow {
            track,
            last_playing,
        } = &g.mode
        else {
            return;
        };
        let current_id = track.as_ref().map(|t| t.id);
        let last_playing = *last_playing;

        let Some(target) = target else {
            if last_playing != Some(false) {
                g.set_follow_last_playing(Some(false));
                g.pause();
            }
            return;
        };

        if current_id != Some(target.track.id) {
            if current_id.is_some() && g.sleep.take_after_song() {
                g.stop_decks();
                g.status = Status::Idle;
                g.notify(Notice::SleepReached);
                return;
            }
            let position = if target.playing {
                target.progress_ms + FOLLOW_LATENCY_MS
            } else {
                target.progress_ms
            };
            g.stop_decks();
            g.mode = Mode::Follow {
                track: Some(target.track.clone()),
                last_playing: Some(target.playing),
            };
            let active = g.active;
            g.start_track(active, target.track, target.playing, position, false);
            return;
        }

        if last_playing != Some(target.playing) {
            g.set_follow_last_playing(Some(target.playing));
            if target.playing {
                if !g.resume() && g.status == Status::Idle {
                    // Our copy already ended; pick it back up where you are.
                    let active = g.active;
                    g.start_track(
                        active,
                        target.track,
                        true,
                        target.progress_ms + FOLLOW_LATENCY_MS,
                        false,
                    );
                    return;
                }
            } else {
                g.pause();
            }
        }

        if target.playing && g.status == Status::Playing {
            let drift = g.clock.position() as i64 - target.progress_ms as i64;
            if drift.abs() > FOLLOW_MAX_DRIFT_MS {
                g.seek(target.progress_ms + FOLLOW_LATENCY_MS);
            }
        }
    }
}

impl Inner {
    fn set_follow_last_playing(&mut self, value: Option<bool>) {
        if let Mode::Follow { last_playing, .. } = &mut self.mode {
            *last_playing = value;
        }
    }
}

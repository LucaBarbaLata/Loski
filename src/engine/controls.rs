//! What the buttons and commands ask for: songs in and out of the queue,
//! moving between them, and the volume.

use std::{collections::HashSet, sync::Arc};

use librespot_core::SpotifyId;

use super::{
    Engine, Enqueued, Mode, Notice, Status,
    queue::{self, Repeat},
    volume_gain,
};
use crate::track::TrackInfo;

/// "Previous" restarts the song instead once it's been playing this long.
const RESTART_THRESHOLD_MS: u32 = 3_000;

impl Engine {
    pub fn enqueue(&self, tracks: Vec<TrackInfo>, play_next: bool) -> Enqueued {
        let mut g = self.inner.lock();
        let left_mode = g.leave_special_mode();
        let tracks = tracks.into_iter().map(Arc::new).collect();
        // Nobody asked for what 24/7 plays by itself, so it makes way.
        if !play_next {
            g.queue.drop_filler();
        }
        let position = g.queue.add(tracks, play_next);
        let takes_over =
            !play_next && position == 1 && g.queue.current().is_some_and(|t| t.is_filler());
        let started = g.status == Status::Idle || takes_over;
        if started {
            if let Some(index) = g.queue.next_index(true) {
                g.play_index(index);
            }
        } else {
            // The song after the current one may have changed.
            g.drop_pending_fade();
            g.notify(Notice::Changed);
        }
        Enqueued {
            position,
            started,
            left_mode,
        }
    }

    /// Plays these songs right away; the rest of the queue follows them.
    pub fn play_now(&self, tracks: Vec<TrackInfo>) -> Enqueued {
        let mut g = self.inner.lock();
        let left_mode = g.leave_special_mode();
        let tracks = tracks.into_iter().map(Arc::new).collect();
        let position = g.queue.add(tracks, true);
        if let Some(index) = g.queue.index_of(position) {
            g.play_index(index);
        }
        Enqueued {
            position,
            started: true,
            left_mode,
        }
    }

    /// Replaces everything after the current song, or starts playing these
    /// if nothing is playing. Used for radio.
    pub fn replace_upcoming(&self, tracks: Vec<TrackInfo>) -> Enqueued {
        let mut g = self.inner.lock();
        let left_mode = g.leave_special_mode();
        g.drop_pending_fade();
        g.queue.clear_upcoming();
        let tracks = tracks.into_iter().map(Arc::new).collect();
        let position = g.queue.add(tracks, false);
        let started = g.status == Status::Idle;
        if started {
            if let Some(index) = g.queue.next_index(true) {
                g.play_index(index);
            }
        } else {
            g.notify(Notice::Changed);
        }
        Enqueued {
            position,
            started,
            left_mode,
        }
    }

    /// 24/7 keeps the music going with songs nobody asked for: they make way
    /// for the first ones somebody does.
    pub fn keep_going(&self, mut tracks: Vec<TrackInfo>) -> Enqueued {
        let from: Arc<str> = Arc::from(crate::track::KEEPING_GOING);
        for track in &mut tracks {
            track.from = Some(from.clone());
        }
        self.replace_upcoming(tracks)
    }

    /// Starts the finished queue again from the top.
    pub fn replay(&self) -> bool {
        let mut g = self.inner.lock();
        if !matches!(g.mode, Mode::Queue) || g.status != Status::Idle || g.queue.is_empty() {
            return false;
        }
        g.play_index(0);
        true
    }

    /// Returns the new paused state, or None if nothing is playing.
    pub fn toggle_pause(&self) -> Option<bool> {
        let mut g = self.inner.lock();
        match g.status {
            Status::Playing | Status::Loading => g.pause().then_some(true),
            Status::Paused => g.resume().then_some(false),
            Status::Idle => None,
        }
    }

    pub fn pause(&self) -> bool {
        self.inner.lock().pause()
    }

    pub fn resume(&self) -> bool {
        self.inner.lock().resume()
    }

    /// Skips `count` songs and returns the one that was playing.
    pub fn skip(&self, count: usize) -> Option<Arc<TrackInfo>> {
        let mut g = self.inner.lock();
        if let Some(spirc) = g.connect_spirc() {
            let current = g.current_track();
            g.count_skip();
            let _ = spirc.next();
            return current;
        }
        if !matches!(g.mode, Mode::Queue) || g.status == Status::Idle {
            return None;
        }
        let skipped = g.queue.current().cloned()?;
        g.count_skip();
        let target = if count <= 1 {
            g.queue.next_index(true)
        } else {
            g.queue.index_of(count)
        };
        match target {
            Some(index) => g.play_index(index),
            None => {
                g.stop_decks();
                g.finish_queue();
            }
        }
        Some(skipped)
    }

    /// The song at 1-based upcoming `position`.
    pub fn track_at(&self, position: usize) -> Option<Arc<TrackInfo>> {
        let g = self.inner.lock();
        g.queue
            .index_of(position)
            .and_then(|i| g.queue.get(i).cloned())
    }

    pub fn skip_to(&self, position: usize) -> Option<Arc<TrackInfo>> {
        let mut g = self.inner.lock();
        if !matches!(g.mode, Mode::Queue) {
            return None;
        }
        let index = g.queue.index_of(position)?;
        let track = g.queue.get(index).cloned();
        g.play_index(index);
        track
    }

    /// Restarts the song, or goes back one if it only just started.
    pub fn previous(&self) -> bool {
        let mut g = self.inner.lock();
        if let Some(spirc) = g.connect_spirc() {
            return spirc.prev().is_ok();
        }
        if !matches!(g.mode, Mode::Queue) {
            return false;
        }
        if g.status != Status::Idle && g.clock.position() > RESTART_THRESHOLD_MS {
            return g.seek(0);
        }
        let target = match g.status {
            Status::Idle => g.queue.current_index(),
            _ => g.queue.previous_index().or(g.queue.current_index()),
        };
        match target {
            Some(index) => {
                g.play_index(index);
                true
            }
            None => false,
        }
    }

    pub fn seek(&self, position_ms: u32) -> bool {
        self.inner.lock().seek(position_ms)
    }

    pub fn remove(&self, position: usize) -> Option<Arc<TrackInfo>> {
        let mut g = self.inner.lock();
        g.drop_pending_fade();
        let removed = g.queue.remove(position);
        g.notify(Notice::Changed);
        removed
    }

    /// Removes 1-based upcoming positions `from` to `to`, both included.
    pub fn remove_range(&self, from: usize, to: usize) -> usize {
        let mut g = self.inner.lock();
        g.drop_pending_fade();
        let removed = g.queue.remove_range(from, to);
        g.notify(Notice::Changed);
        removed
    }

    /// Drops upcoming songs that are already playing or earlier in the queue.
    pub fn dedupe(&self) -> usize {
        let mut g = self.inner.lock();
        g.drop_pending_fade();
        let removed = g.queue.dedupe();
        g.notify(Notice::Changed);
        removed
    }

    pub fn move_track(&self, from: usize, to: usize) -> Option<Arc<TrackInfo>> {
        let mut g = self.inner.lock();
        g.drop_pending_fade();
        let moved = g.queue.move_track(from, to);
        g.notify(Notice::Changed);
        moved
    }

    pub fn clear(&self) -> usize {
        let mut g = self.inner.lock();
        g.drop_pending_fade();
        let removed = g.queue.clear_upcoming();
        g.notify(Notice::Changed);
        removed
    }

    pub fn shuffle(&self) -> usize {
        let recent = self.just_heard();
        let mut g = self.inner.lock();
        g.drop_pending_fade();
        let count = g.queue.shuffle_upcoming(&recent);
        g.notify(Notice::Changed);
        count
    }

    /// Shuffles songs before they go in the queue, the way `shuffle` does.
    pub fn shuffle_tracks(&self, tracks: &mut [TrackInfo]) {
        queue::smart_shuffle(tracks, &self.just_heard(), None);
    }

    /// What played in the last hour, which a shuffle leaves for later.
    fn just_heard(&self) -> HashSet<SpotifyId> {
        let store = self.inner.lock().store.clone();
        // More songs than fit in an hour, short ones included.
        crate::taste::just_heard(&store.recent_history(100), crate::spotify::auth::now_unix())
    }

    /// Remembers what's coming up, for the Undo button of the change about to happen.
    pub fn save_undo(&self) -> u64 {
        self.inner.lock().queue.save_undo()
    }

    /// Puts back what was coming up before a change; returns how many songs that is.
    pub fn undo(&self, id: u64) -> Result<usize, &'static str> {
        let mut g = self.inner.lock();
        if !matches!(g.mode, Mode::Queue) {
            return Err("The queue isn't in charge right now, so there's nothing to undo.");
        }
        g.drop_pending_fade();
        let count = g.queue.undo(id)?;
        match g.queue.next_index(true) {
            Some(index) if g.status == Status::Idle => g.play_index(index),
            _ => g.notify(Notice::Changed),
        }
        Ok(count)
    }

    pub fn set_repeat(&self, repeat: Repeat) {
        let mut g = self.inner.lock();
        g.queue.repeat = repeat;
        g.drop_pending_fade();
        g.notify(Notice::Changed);
    }

    pub fn cycle_repeat(&self) -> Repeat {
        let next = self.inner.lock().queue.repeat.cycle();
        self.set_repeat(next);
        next
    }

    pub fn volume(&self) -> u8 {
        self.inner.lock().settings.volume
    }

    pub fn set_volume(&self, volume: u8) -> u8 {
        let mut g = self.inner.lock();
        g.settings.volume = volume.min(100);
        g.mixer.set_volume(volume_gain(g.settings.volume));
        g.save_settings();
        g.notify(Notice::Changed);
        g.settings.volume
    }
}

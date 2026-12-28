//! Playing songs, one after another: starting and pausing them, going on
//! when one ends, and getting past ones that won't play.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use librespot_playback::player::PlayerEvent;

use super::{Inner, Mode, Notice, Status, outro, sound};
use crate::{store::Crossfade, track::TrackInfo};

/// Give up after this many unplayable songs in a row.
const MAX_CONSECUTIVE_FAILURES: u32 = 10;
/// A song this close to its end that has gone quiet is over.
const OUTRO_WINDOW_MS: u32 = 20_000;
/// How long it has to stay quiet first.
const QUIET_OUTRO_MS: u32 = 1_500;

impl Inner {
    pub(super) fn ensure_output_playing(&mut self) {
        if let Some(out) = &self.output
            && !self.output_playing
        {
            let _ = out.play();
            self.output_playing = true;
        }
    }

    pub(super) fn pause_output(&mut self) {
        if let Some(out) = &self.output
            && self.output_playing
        {
            let _ = out.pause();
            self.output_playing = false;
        }
    }

    pub(super) fn stop_decks(&mut self) {
        self.end_listen();
        self.fade = None;
        for (deck, pipe) in self.decks.iter().zip(&self.mixer.pipes) {
            deck.player.stop();
            pipe.flush();
        }
        self.mixer.solo(self.active);
    }

    /// Loads a song on a deck and tells everyone it started. With `trim`,
    /// silence it opens with is skipped.
    pub(super) fn start_track(
        &mut self,
        deck: usize,
        track: Arc<TrackInfo>,
        play: bool,
        position_ms: u32,
        trim: bool,
    ) {
        self.begin_listen(&track);
        if trim {
            self.mixer.pipes[deck].trim_leading_silence();
        }
        if play {
            self.pending_pause = None;
            self.mixer.fade_to(1.0, Duration::ZERO);
        }
        self.decks[deck].load(&track, play, position_ms);
        self.status = if play {
            Status::Loading
        } else {
            Status::Paused
        };
        self.clock.hold_at(position_ms);
        if play {
            self.ensure_output_playing();
        }
        self.notify(Notice::TrackStarted(track));
    }

    /// Cuts to queue entry `index` straight away.
    pub(super) fn play_index(&mut self, index: usize) {
        let Some(track) = self.queue.get(index).cloned() else {
            return;
        };
        self.cancel_fade();
        self.mixer.pipes[self.active].flush();
        self.queue.set_current(index);
        let active = self.active;
        self.start_track(active, track, true, 0, true);
    }

    pub(super) fn finish_queue(&mut self) {
        self.end_listen();
        self.status = Status::Idle;
        self.clock.hold_at(0);
        self.queue.finish();
        self.failures = 0;
        self.notify(Notice::QueueEnded);
    }

    pub(super) fn pause(&mut self) -> bool {
        if !matches!(self.status, Status::Playing | Status::Loading) {
            return false;
        }
        self.cancel_fade();
        let position = self.clock.position();
        self.status = Status::Paused;
        self.clock.hold_at(position);
        // Fade out first; `on_tick` pauses the player once it's silent.
        self.mixer.fade_to(0.0, sound::SOFT_FADE);
        self.pending_pause = Some(Instant::now());
        self.notify(Notice::Changed);
        true
    }

    /// The fade-out of a soft pause is done: actually pause.
    fn apply_pending_pause(&mut self) {
        if self
            .pending_pause
            .is_none_or(|at| at.elapsed() < sound::SOFT_FADE + Duration::from_millis(20))
        {
            return;
        }
        self.pending_pause = None;
        if let Some(spirc) = self.connect_spirc() {
            // Through Spotify, so the app shows it paused too.
            let _ = spirc.pause();
        } else {
            self.decks[self.active].player.pause();
        }
    }

    pub(super) fn resume(&mut self) -> bool {
        if self.status != Status::Paused {
            return false;
        }
        self.mixer.fade_to(1.0, sound::SOFT_FADE);
        if self.pending_pause.take().is_some() {
            // Still fading out; the player never actually paused.
            self.status = Status::Playing;
            self.clock.resume();
            self.notify(Notice::Changed);
            return true;
        }
        self.ensure_output_playing();
        if let Some(spirc) = self.connect_spirc() {
            let _ = spirc.play();
            self.status = Status::Playing;
            self.clock.resume();
            self.notify(Notice::Changed);
            return true;
        }
        self.decks[self.active].player.play();
        self.status = Status::Playing;
        self.clock.resume();
        self.notify(Notice::Changed);
        true
    }

    pub(super) fn seek(&mut self, position_ms: u32) -> bool {
        let Some(track) = self.current_track() else {
            return false;
        };
        if self.status == Status::Idle {
            return false;
        }
        let position_ms = position_ms.min(track.duration_ms.saturating_sub(1_000));
        if let Some(spirc) = self.connect_spirc() {
            // The Seeked event that follows flushes the old audio.
            let _ = spirc.set_position_ms(position_ms);
        } else {
            self.cancel_fade();
            self.decks[self.active].player.seek(position_ms);
            self.mixer.pipes[self.active].flush();
        }
        if self.status == Status::Paused {
            self.clock.hold_at(position_ms);
        } else {
            self.clock.run_from(position_ms);
        }
        self.notify(Notice::Changed);
        true
    }

    /// Moves on after the active song ended or couldn't play.
    fn advance(&mut self, manual: bool) {
        if !manual && self.sleep.take_after_song() {
            self.stop_decks();
            self.status = Status::Idle;
            self.clock.hold_at(0);
            self.notify(Notice::SleepReached);
            return;
        }
        match self.mode {
            // The Spotify app moves its own player on.
            Mode::Connect { .. } => {}
            Mode::Follow { .. } => {
                // Your Spotify decides what's next; the poller will load it.
                self.status = Status::Idle;
                self.notify(Notice::Changed);
            }
            Mode::Queue => match self.queue.next_index(manual) {
                Some(index) => {
                    let Some(track) = self.queue.get(index).cloned() else {
                        return;
                    };
                    // Songs from one album keep their gaps, silence included.
                    let trim = !self
                        .queue
                        .current()
                        .is_some_and(|c| sound::same_album(c, &track));
                    self.queue.set_current(index);
                    let active = self.active;
                    // No flush: the last bit of the previous song is still
                    // in the pipe, and this keeps albums gapless.
                    self.start_track(active, track, true, 0, trim);
                }
                None => self.finish_queue(),
            },
        }
    }

    pub(super) fn on_player_event(&mut self, deck: usize, event: PlayerEvent) {
        if let PlayerEvent::PlayRequestIdChanged { play_request_id } = event {
            let d = &mut self.decks[deck];
            if d.pending {
                d.pending = false;
                d.request = Some(play_request_id);
            }
            return;
        }
        let Some(request) = event.get_play_request_id() else {
            return;
        };
        if !self.decks[deck].is_current(request) {
            return;
        }

        match event {
            PlayerEvent::Playing { position_ms, .. } => {
                if let Some(fade) = self.fade
                    && deck == fade.to
                    && !fade.switched
                {
                    self.switch_to_fade_target(fade, position_ms);
                    return;
                }
                if deck != self.active || self.status == Status::Paused {
                    return;
                }
                self.status = Status::Playing;
                self.failures = 0;
                let lag = self.mixer.pipes[deck].buffered_ms();
                self.clock.run_from(position_ms.saturating_sub(lag));
                self.ensure_output_playing();
                self.notify(Notice::Changed);
            }
            PlayerEvent::Paused { .. } => {
                if deck == self.active && self.status == Status::Paused {
                    // librespot has stopped writing, so the output can stop
                    // reading without stalling it.
                    self.pause_output();
                }
            }
            PlayerEvent::Seeked { position_ms, .. }
            | PlayerEvent::PositionCorrection { position_ms, .. } => {
                if deck == self.active && self.status == Status::Playing {
                    self.clock.run_from(position_ms);
                }
            }
            PlayerEvent::TimeToPreloadNextTrack { .. } => {
                if deck == self.active
                    && matches!(self.mode, Mode::Queue)
                    && self.fade.is_none()
                    && let Some(next) = self
                        .queue
                        .next_index(false)
                        .and_then(|i| self.queue.get(i))
                        .cloned()
                    && !self.will_crossfade_into(&next)
                {
                    self.decks[deck].player.preload(next.uri());
                }
            }
            PlayerEvent::EndOfTrack { .. } => {
                // During a crossfade the incoming deck takes over on its own.
                if deck == self.active && self.fade.is_none() {
                    self.advance(false);
                }
            }
            PlayerEvent::Unavailable { .. } => self.on_unavailable(deck),
            _ => {}
        }
    }

    /// A song that has gone quiet in its last seconds is over: move on (or
    /// start the crossfade) instead of playing the silence.
    fn end_quiet_outro(&mut self) {
        if !matches!(self.mode, Mode::Queue) || self.fade.is_some() {
            return;
        }
        let Some(current) = self.queue.current().cloned() else {
            return;
        };
        let position = self.clock.position();
        if position < 30_000
            || position + OUTRO_WINDOW_MS < current.duration_ms
            || self.mixer.pipes[self.active].quiet_ms() < QUIET_OUTRO_MS
        {
            return;
        }
        tracing::debug!("skipping the quiet end of {}", current.title);
        // There's nothing left to blend for long, unless you picked how long.
        let length_ms = match self.settings.crossfade() {
            Crossfade::Auto => outro::SHORT_MS,
            _ => self.blend_out_of(&current).length_ms,
        };
        match self.crossfade_target() {
            Some((next, _)) => self.begin_fade(next, length_ms),
            None => {
                self.decks[self.active].player.stop();
                self.mixer.pipes[self.active].flush();
                self.advance(false);
            }
        }
    }

    fn on_unavailable(&mut self, deck: usize) {
        if let Some(fade) = self.fade
            && deck == fade.to
            && !fade.switched
        {
            self.cancel_fade();
            if let Some(track) = self.queue.remove_index(fade.index) {
                self.notify(Notice::Unavailable(track));
            }
            return;
        }
        if deck != self.active {
            return;
        }
        if let Some(track) = self.current_track() {
            self.notify(Notice::Unavailable(track));
        }
        self.failures += 1;
        if self.failures >= MAX_CONSECUTIVE_FAILURES {
            self.stop_decks();
            self.finish_queue();
            return;
        }
        self.mixer.pipes[deck].flush();
        self.advance(true);
    }

    pub(super) fn on_tick(&mut self) {
        self.tick_played();
        self.tick_listen();
        self.apply_pending_pause();
        self.tick_sleep();
        if self.status == Status::Playing {
            let trimmed = self.mixer.pipes[self.active].take_trimmed_ms();
            self.clock.skip(trimmed);
            self.end_quiet_outro();
        }

        if self.mixer.take_fade_finished()
            && let Some(fade) = self.fade.take()
        {
            self.decks[fade.from].player.stop();
            self.mixer.pipes[fade.from].flush();
            if !fade.switched {
                self.switch_to_fade_target(fade, fade.length_ms);
                self.fade = None;
            }
        }

        self.tick_crossfade();

        if self.status == Status::Idle && self.output_playing && self.mixer.is_silent() {
            self.pause_output();
        }
    }
}

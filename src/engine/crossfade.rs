//! One song blending into the next: when it starts, and the switch from
//! one deck to the other.

use std::{sync::Arc, time::Duration};

use super::{
    Engine, Inner, Mode, Notice, Status,
    outro::{self, Blend},
};
use crate::{store::Crossfade, track::TrackInfo};

/// A crossfade starts this early, while the next song loads…
const LOAD_LEAD_MS: u32 = 1_000;
/// …or this early, when it's ready to go.
const READIED_LEAD_MS: u32 = 400;
/// The automatic crossfade gets the next song ready this long before.
const READY_BEFORE_MS: u32 = 10_000;

#[derive(Clone, Copy)]
pub(super) struct Fade {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) index: usize,
    /// The incoming song has started and is now the current one.
    pub(super) switched: bool,
    pub(super) length_ms: u32,
}

impl Engine {
    pub fn crossfade(&self) -> Crossfade {
        self.inner.lock().settings.crossfade()
    }

    pub fn set_crossfade(&self, crossfade: Crossfade) {
        let mut g = self.inner.lock();
        g.settings.set_crossfade(crossfade);
        g.drop_pending_fade();
        g.save_settings();
        g.notify(Notice::Changed);
    }
}

impl Inner {
    /// Ends any crossfade immediately, keeping only the active deck.
    pub(super) fn cancel_fade(&mut self) {
        if self.fade.take().is_some() {
            let other = 1 - self.active;
            self.decks[other].player.stop();
            self.mixer.pipes[other].flush();
        }
        self.mixer.solo(self.active);
    }

    /// A crossfade that hasn't reached the next song yet is aimed at a song
    /// that may no longer be next; drop it and let the tick start a new one.
    pub(super) fn drop_pending_fade(&mut self) {
        if self.fade.is_some_and(|f| !f.switched) {
            self.cancel_fade();
        }
    }

    /// The song a crossfade would go to when this one ends.
    pub(super) fn crossfade_target(&self) -> Option<(usize, Arc<TrackInfo>)> {
        let index = self
            .queue
            .next_index(false)
            .filter(|&next| Some(next) != self.queue.current_index())?;
        let next = self.queue.get(index)?;
        self.will_crossfade_into(next)
            .then(|| (index, next.clone()))
    }

    /// When and how `current` blends into the next song.
    pub(super) fn blend_out_of(&self, current: &TrackInfo) -> Blend {
        match self.settings.crossfade() {
            Crossfade::Off => Blend::at_the_end(0),
            Crossfade::Secs(secs) => Blend::at_the_end(secs as u32 * 1000),
            Crossfade::Auto => self
                .scout
                .as_ref()
                .and_then(|scout| scout.blend(current))
                .unwrap_or(Blend::UNREAD),
        }
    }

    /// Starts the crossfade once the song is near enough its end.
    pub(super) fn tick_crossfade(&mut self) {
        if !matches!(self.mode, Mode::Queue)
            || self.status != Status::Playing
            || self.fade.is_some()
        {
            return;
        }
        let (Some(current), Some((index, next))) =
            (self.queue.current().cloned(), self.crossfade_target())
        else {
            return;
        };
        let position = self.clock.position();
        let remaining = current.duration_ms.saturating_sub(position);
        let auto = self.settings.crossfade() == Crossfade::Auto;
        if auto && remaining <= outro::READ_WHEN_LEFT_MS {
            let session = &self.session;
            self.scout
                .get_or_insert_with(|| outro::Scout::new(session))
                .read(&current);
        }
        let blend = self.blend_out_of(&current);
        // Start early, to cover the next song's load time. The automatic
        // crossfade has it ready by then, so it can be more exact.
        let lead_ms = if auto { READIED_LEAD_MS } else { LOAD_LEAD_MS };
        if auto
            && remaining <= blend.before_end_ms + READY_BEFORE_MS
            && self.readied != Some(next.id)
        {
            self.readied = Some(next.id);
            self.decks[1 - self.active].player.preload(next.uri());
        }
        if current.duration_ms > blend.before_end_ms * 2
            && position > 1_000
            && remaining <= blend.before_end_ms + lead_ms
        {
            self.begin_fade(index, blend.length_ms);
        }
    }

    pub(super) fn begin_fade(&mut self, index: usize, length_ms: u32) {
        let Some(track) = self.queue.get(index).cloned() else {
            return;
        };
        let to = 1 - self.active;
        self.mixer.pipes[to].flush();
        // The blend waits for the incoming song's first sound.
        self.mixer.pipes[to].trim_leading_silence();
        self.decks[to].load(&track, true, 0);
        self.readied = None;
        self.mixer
            .start_fade(self.active, to, Duration::from_millis(length_ms as u64));
        self.fade = Some(Fade {
            from: self.active,
            to,
            index,
            switched: false,
            length_ms,
        });
    }

    /// The incoming song of a crossfade becomes the current one.
    pub(super) fn switch_to_fade_target(&mut self, fade: Fade, position_ms: u32) {
        if let Some(track) = self.queue.get(fade.index).cloned() {
            self.begin_listen(&track);
        }
        self.fade = Some(Fade {
            switched: true,
            ..fade
        });
        self.active = fade.to;
        self.queue.set_current(fade.index);
        self.status = Status::Playing;
        self.clock.run_from(position_ms);
        self.failures = 0;
        if let Some(track) = self.queue.get(fade.index).cloned() {
            self.notify(Notice::TrackStarted(track));
        }
    }
}

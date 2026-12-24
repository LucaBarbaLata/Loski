//! How a song ends, for the automatic crossfade. A spare player reads the
//! last seconds of the song that's playing, as fast as it can decode them
//! and without a sound reaching the call. How loud they are says when the
//! music is over and how it gets there: a song that stops dead gets a short
//! blend into the next one, a song that fades out a long one, starting as
//! it begins to fade.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use librespot_core::{Session, SpotifyId};
use librespot_playback::{
    audio_backend::{Sink, SinkError, SinkResult},
    convert::Converter,
    decoder::AudioPacket,
    mixer::NoOpVolume,
    player::{Player, PlayerEvent},
};
use parking_lot::Mutex;

use super::{deck::DeckPlayer, player_config};
use crate::{
    audio::{CHANNELS, SAMPLE_RATE},
    track::TrackInfo,
};

/// The end is read once this much of the song is left: by then it has been
/// downloaded, and there's time to spare.
pub(super) const READ_WHEN_LEFT_MS: u32 = 50_000;
/// How much of the end is read.
const READ_MS: u32 = 25_000;
/// The loudness is taken every tenth of a second.
const WINDOW_MS: u32 = 100;
const WINDOW_FRAMES: usize = (SAMPLE_RATE * WINDOW_MS / 1000) as usize;
/// The blend out of a song that stops dead.
pub(super) const SHORT_MS: u32 = 1_500;
/// The longest blend, for a slow fade-out.
const LONG_MS: u32 = 8_000;
/// The blend out of a song whose end couldn't be read.
const UNREAD_MS: u32 = 4_000;
/// The music has started to go once it's this far below its usual level…
const GOING_DB: f32 = 5.0;
/// …and is gone at this far below.
const GONE_DB: f32 = 35.0;
/// Quieter than this is silence, however quiet the song.
const SILENCE_DB: f32 = -60.0;
/// A read that takes longer than this has hung.
const GIVE_UP_AFTER: Duration = Duration::from_secs(15);

/// When the next song comes in, and over how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Blend {
    /// The blend starts this long before the song's end…
    pub before_end_ms: u32,
    /// …and takes this long.
    pub length_ms: u32,
}

impl Blend {
    /// A blend of `ms` that finishes as the song does.
    pub(super) fn at_the_end(ms: u32) -> Self {
        Self {
            before_end_ms: ms,
            length_ms: ms,
        }
    }

    pub(super) const UNREAD: Self = Self {
        before_end_ms: UNREAD_MS,
        length_ms: UNREAD_MS,
    };
}

/// The loudness of the end of a song, as it's being read.
#[derive(Default)]
struct Ending {
    /// The mean square of each tenth of a second.
    windows: Vec<f32>,
    sum: f32,
    frames: usize,
    done: bool,
    blend: Option<Blend>,
}

impl Ending {
    fn push(&mut self, samples: &[f32]) {
        for frame in samples.as_chunks::<CHANNELS>().0 {
            self.sum += frame.iter().map(|s| s * s).sum::<f32>() / CHANNELS as f32;
            self.frames += 1;
            if self.frames == WINDOW_FRAMES {
                self.windows.push(self.sum / WINDOW_FRAMES as f32);
                self.sum = 0.0;
                self.frames = 0;
            }
        }
    }

    fn finish(&mut self) {
        self.done = true;
        self.blend = plan(&self.windows);
    }
}

struct LevelSink(Arc<Mutex<Ending>>);

impl Sink for LevelSink {
    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        let samples = packet
            .samples()
            .map_err(|e| SinkError::OnWrite(e.to_string()))?;
        self.0.lock().push(&converter.f64_to_f32(samples));
        Ok(())
    }
}

/// The spare player, and what it read last.
pub(super) struct Scout {
    player: Arc<dyn DeckPlayer>,
    ending: Arc<Mutex<Ending>>,
    song: Option<SpotifyId>,
    since: Instant,
}

impl Scout {
    pub(super) fn new(session: &Session) -> Self {
        let ending: Arc<Mutex<Ending>> = Arc::default();
        let sink = ending.clone();
        let player = Player::new(
            player_config(false),
            session.clone(),
            Box::new(NoOpVolume),
            move || Box::new(LevelSink(sink)),
        );
        let mut events = player.get_player_event_channel();
        let heard = ending.clone();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if matches!(
                    event,
                    PlayerEvent::EndOfTrack { .. } | PlayerEvent::Unavailable { .. }
                ) {
                    heard.lock().finish();
                }
            }
        });
        Self {
            player,
            ending,
            song: None,
            since: Instant::now(),
        }
    }

    pub(super) fn set_session(&self, session: Session) {
        self.player.set_session(session);
    }

    /// Reads the end of `track`, unless that's done or on its way.
    pub(super) fn read(&mut self, track: &TrackInfo) {
        if self.song == Some(track.id) {
            return;
        }
        let busy = self.song.is_some() && !self.ending.lock().done;
        if busy && self.since.elapsed() < GIVE_UP_AFTER {
            // Two songs' audio must not end up in one reading.
            return;
        }
        *self.ending.lock() = Ending::default();
        self.song = Some(track.id);
        self.since = Instant::now();
        self.player
            .load(track.uri(), true, track.duration_ms.saturating_sub(READ_MS));
    }

    /// The blend out of `track`, once its end has been read.
    pub(super) fn blend(&self, track: &TrackInfo) -> Option<Blend> {
        if self.song != Some(track.id) {
            return None;
        }
        self.ending.lock().blend
    }

    #[cfg(test)]
    pub(super) fn pretend(player: Arc<dyn DeckPlayer>) -> Self {
        Self {
            player,
            ending: Arc::default(),
            song: None,
            since: Instant::now(),
        }
    }

    /// The song read last ends with these levels (0 to 1), a tenth of a
    /// second each.
    #[cfg(test)]
    pub(super) fn pretend_read(&self, levels: &[f32]) {
        let mut ending = self.ending.lock();
        ending.windows = levels.iter().map(|l| l * l).collect();
        ending.finish();
    }
}

fn db(mean_square: f32) -> f32 {
    10.0 * (mean_square + 1e-12).log10()
}

/// The blend that suits an ending; `windows` run up to the song's very end.
fn plan(windows: &[f32]) -> Option<Blend> {
    // Too little to go by, a few seconds at most.
    if windows.len() < 50 {
        return None;
    }
    // Half a second at a time, so the gap between two beats isn't a dip.
    let smooth: Vec<f32> = (0..windows.len())
        .map(|i| {
            let around = &windows[i.saturating_sub(2)..(i + 3).min(windows.len())];
            db(around.iter().sum::<f32>() / around.len() as f32)
        })
        .collect();
    let mut sorted = smooth.clone();
    sorted.sort_by(f32::total_cmp);
    let usual = sorted[sorted.len() * 4 / 5];
    if usual < SILENCE_DB {
        return None;
    }
    let last = |levels: &mut dyn Iterator<Item = bool>| -> usize {
        levels
            .enumerate()
            .filter(|(_, loud)| *loud)
            .last()
            .map_or(0, |(i, _)| i + 1)
    };
    let gone = (usual - GONE_DB).max(SILENCE_DB);
    let over = last(&mut windows.iter().map(|w| db(*w) > gone));
    let going = last(&mut smooth.iter().map(|l| *l > usual - GOING_DB)).min(over);
    let length_ms = ((over - going) as u32 * WINDOW_MS).clamp(SHORT_MS, LONG_MS);
    let after_ms = (windows.len() - over) as u32 * WINDOW_MS;
    Some(Blend {
        before_end_ms: after_ms + length_ms,
        length_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 25 seconds of steady music (with a beat), then changed by `shape`,
    /// which gets how many seconds are left.
    fn ending(shape: impl Fn(f32) -> f32) -> Vec<f32> {
        (0..250)
            .map(|i| {
                let beat = if i % 5 == 0 { 0.5 } else { 0.3 };
                let level = beat * shape((250 - i) as f32 / 10.0);
                level * level
            })
            .collect()
    }

    #[test]
    fn a_song_that_stops_dead_gets_a_short_blend() {
        let blend = plan(&ending(|_| 1.0)).unwrap();
        assert_eq!(blend, Blend::at_the_end(SHORT_MS));
    }

    #[test]
    fn silence_after_the_song_isnt_played_out() {
        let blend = plan(&ending(|left| if left > 4.0 { 1.0 } else { 0.0 })).unwrap();
        assert_eq!(blend.length_ms, SHORT_MS);
        assert_eq!(blend.before_end_ms, 4_000 + SHORT_MS);
    }

    #[test]
    fn a_fade_out_gets_a_long_blend_as_it_begins() {
        let blend = plan(&ending(|left| (left / 10.0).min(1.0))).unwrap();
        assert!((4_500..=7_000).contains(&blend.length_ms), "{blend:?}");
        assert!(blend.before_end_ms < 7_500, "{blend:?}");
        // However slow the fade, the blend has an end.
        let slow = plan(&ending(|left| (left / 20.0).min(1.0).powi(2))).unwrap();
        assert_eq!(slow.length_ms, LONG_MS);
        let ringing = plan(&ending(|left| {
            if left > 3.0 {
                1.0
            } else {
                (left / 3.0).powi(2)
            }
        }))
        .unwrap();
        assert!(
            ringing.length_ms > SHORT_MS && ringing.length_ms < blend.length_ms,
            "{ringing:?}"
        );
    }

    #[test]
    fn nothing_to_go_by_means_no_plan() {
        assert_eq!(plan(&[]), None);
        assert_eq!(plan(&[0.1; 20]), None);
        assert_eq!(plan(&[0.0; 250]), None);
    }

    #[test]
    fn levels_are_taken_every_tenth_of_a_second() {
        let mut ending = Ending::default();
        // In odd-sized pieces, the way packets come.
        let second = vec![0.5; SAMPLE_RATE as usize * CHANNELS];
        for piece in second.chunks(1_234) {
            ending.push(piece);
        }
        assert_eq!(ending.windows.len(), 10);
        assert!(ending.windows.iter().all(|w| (w - 0.25).abs() < 1e-3));
    }
}

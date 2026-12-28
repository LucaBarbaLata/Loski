//! Playback engine: the queue, two librespot players ("decks") and the
//! rules for moving between songs (gapless, crossfade, follow mode).
//!
//! Everything here is synchronous and guarded by one mutex. librespot and
//! songbird calls only post messages to their own threads, so nothing blocks.

mod connect;
mod controls;
mod crossfade;
mod deck;
mod follow;
mod listen;
mod outro;
mod playing;
pub mod queue;
mod sound;
#[cfg(test)]
mod tests;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use librespot_core::{Session, SpotifyId};
use librespot_playback::{
    config::{Bitrate, NormalisationType, PlayerConfig},
    player::PlayerEvent,
};
use parking_lot::Mutex;
use songbird::tracks::TrackHandle;
use tokio::sync::mpsc;

use crate::{
    audio::{CONNECT_DECK, Mixer, PIPE_CAPACITY_MS},
    dsp::Filter,
    store::{Crossfade, Settings, Store},
    track::TrackInfo,
};
use crossfade::Fade;
use deck::{Clock, Deck};
pub use follow::FollowTarget;
use listen::PlayedClock;
pub use listen::{Audience, Played};
use queue::Queue;
pub use queue::Repeat;
pub use sound::SleepState;

const TICK: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Loading,
    Playing,
    Paused,
}

/// Things the Discord side wants to react to.
#[derive(Debug)]
pub enum Notice {
    TrackStarted(Arc<TrackInfo>),
    Changed,
    QueueEnded,
    Unavailable(Arc<TrackInfo>),
    /// You picked Loski as a device in the Spotify app.
    ConnectStarted,
    /// Playback moved off Loski in the Spotify app.
    ConnectEnded,
    /// The sleep timer is up: time to leave.
    SleepReached,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub track: Option<Arc<TrackInfo>>,
    pub status: Status,
    pub position_ms: u32,
    /// The next few songs, in play order.
    pub up_next: Vec<Arc<TrackInfo>>,
    pub upcoming: usize,
    pub upcoming_ms: u64,
    pub volume: u8,
    pub repeat: Repeat,
    pub crossfade: Crossfade,
    pub following: bool,
    /// The Spotify app is in control (Spotify Connect).
    pub connect: bool,
    pub filter: Filter,
    pub sleep: Option<SleepState>,
}

pub struct QueueView {
    pub current: Option<Arc<TrackInfo>>,
    pub status: Status,
    pub upcoming: Vec<Arc<TrackInfo>>,
    pub repeat: Repeat,
    pub following: bool,
    pub connect: bool,
    /// Upcoming songs that are already playing or earlier in the queue.
    pub duplicates: usize,
}

/// How playback is doing, for /status.
pub struct Health {
    pub status: Status,
    pub mode: &'static str,
    /// Audio decoded and waiting to be sent to Discord.
    pub buffered_ms: u32,
    pub buffer_capacity_ms: u32,
    /// Loski shows up as a device in the Spotify app.
    pub connect_ready: bool,
}

pub struct Enqueued {
    /// Upcoming position of the first added song (1 = next).
    pub position: usize,
    pub started: bool,
    /// Follow mode or Spotify Connect, if adding songs switched it off.
    pub left_mode: Option<&'static str>,
}

enum Mode {
    Queue,
    Follow {
        track: Option<Arc<TrackInfo>>,
        /// Last play state seen on your Spotify, so a pause from Discord sticks
        /// until you change something there.
        last_playing: Option<bool>,
    },
    /// The Spotify app drives a separate player (see `connect.rs`).
    Connect {
        track: Option<Arc<TrackInfo>>,
    },
}

struct Inner {
    decks: [Deck; 2],
    active: usize,
    mixer: Arc<Mixer>,
    output: Option<TrackHandle>,
    output_playing: bool,
    queue: Queue,
    mode: Mode,
    status: Status,
    clock: Clock,
    fade: Option<Fade>,
    failures: u32,
    settings: Settings,
    store: Arc<Store>,
    notices: mpsc::UnboundedSender<Notice>,
    connect: Option<connect::ConnectHandle>,
    /// Soft pause: the output is fading; the players pause once it's silent.
    pending_pause: Option<Instant>,
    sleep: sound::Sleep,
    /// Kept so the decks can be rebuilt (normalisation switch).
    session: Session,
    normalise: bool,
    deck_events: mpsc::UnboundedSender<(usize, PlayerEvent)>,
    /// The song being timed for the history.
    listen: Option<listen::Listen>,
    /// Songs played since Loski last left voice.
    played: Vec<Played>,
    /// What the Spotify app has coming up, while it's in control.
    connect_up_next: Vec<Arc<TrackInfo>>,
    /// Who's in the call right now, for the history.
    audience: Audience,
    /// Nobody's in the call: what plays now doesn't count as listened to.
    alone: bool,
    /// How long Loski has played, anyone listening or not, on its way to
    /// the store.
    played_clock: PlayedClock,
    /// Reads how songs end, for the automatic crossfade; made when that's on.
    scout: Option<outro::Scout>,
    /// The song the idle deck has ready for the automatic crossfade.
    readied: Option<SpotifyId>,
}

pub struct Engine {
    inner: Mutex<Inner>,
    mixer: Arc<Mixer>,
}

pub fn volume_gain(volume: u8) -> f32 {
    // Squared so the slider feels even to the ear instead of all happening at the top.
    let v = volume.min(100) as f32 / 100.0;
    v * v
}

pub(crate) fn player_config(normalise: bool) -> PlayerConfig {
    PlayerConfig {
        bitrate: Bitrate::Bitrate320,
        gapless: true,
        normalisation: normalise,
        normalisation_type: NormalisationType::Track,
        // We hand songbird floats, so there's nothing to dither.
        ditherer: None,
        ..PlayerConfig::default()
    }
}

impl Engine {
    pub fn new(
        session: Session,
        normalise: bool,
        store: Arc<Store>,
        notices: mpsc::UnboundedSender<Notice>,
    ) -> Arc<Self> {
        let mixer = Mixer::new();
        let settings = store.load_settings();
        let normalise = settings.normalise.unwrap_or(normalise);
        mixer.set_volume(volume_gain(settings.volume));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let decks = [0usize, 1].map(|deck| sound::new_deck(&session, normalise, &mixer, deck, &tx));

        let engine = Arc::new(Self {
            inner: Mutex::new(Inner {
                decks,
                active: 0,
                mixer: mixer.clone(),
                output: None,
                output_playing: false,
                queue: Queue::default(),
                mode: Mode::Queue,
                status: Status::Idle,
                clock: Clock::default(),
                fade: None,
                failures: 0,
                settings,
                store,
                notices,
                connect: None,
                pending_pause: None,
                sleep: sound::Sleep::default(),
                session,
                normalise,
                deck_events: tx,
                listen: None,
                played: Vec::new(),
                connect_up_next: Vec::new(),
                audience: Audience::default(),
                alone: false,
                played_clock: PlayedClock::default(),
                scout: None,
                readied: None,
            }),
            mixer,
        });

        let weak = Arc::downgrade(&engine);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    Some((deck, event)) = rx.recv() => {
                        let Some(engine) = weak.upgrade() else { break };
                        engine.inner.lock().on_player_event(deck, event);
                    }
                    _ = tick.tick() => {
                        let Some(engine) = weak.upgrade() else { break };
                        engine.inner.lock().on_tick();
                    }
                }
            }
        });

        engine
    }

    /// Loski says something in the call (talking back): heard over the
    /// music, while it's paused, or with nothing playing.
    /// How long it takes, the music's fade before it included.
    pub fn say(&self, mono: &[f32], rate: u32) -> Duration {
        let mut g = self.inner.lock();
        let took = g.mixer.say(mono, rate);
        g.ensure_output_playing();
        took
    }

    pub fn mixer(&self) -> Arc<Mixer> {
        self.mixer.clone()
    }

    pub fn set_session(&self, session: Session) {
        let mut g = self.inner.lock();
        for deck in &g.decks {
            deck.player.set_session(session.clone());
        }
        if let Some(scout) = &g.scout {
            scout.set_session(session.clone());
        }
        g.session = session;
    }

    pub fn output(&self) -> Option<TrackHandle> {
        self.inner.lock().output.clone()
    }

    pub fn attach_output(&self, handle: TrackHandle) {
        let mut g = self.inner.lock();
        // Volume is applied (smoothly) in the mixer instead.
        let _ = handle.set_volume(1.0);
        if matches!(g.status, Status::Playing | Status::Loading) {
            let _ = handle.play();
            g.output_playing = true;
        } else {
            let _ = handle.pause();
            g.output_playing = false;
        }
        g.output = Some(handle);
    }

    /// Stops everything and forgets the queue (we left voice).
    pub fn detach_output(&self) {
        let mut g = self.inner.lock();
        g.leave_connect(true);
        g.stop_decks();
        g.reset_sound();
        g.queue.clear();
        g.mode = Mode::Queue;
        g.status = Status::Idle;
        g.clock.hold_at(0);
        if let Some(out) = g.output.take() {
            let _ = out.stop();
        }
        g.output_playing = false;
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = self.inner.lock();
        let following = matches!(g.mode, Mode::Follow { .. });
        let connect = matches!(g.mode, Mode::Connect { .. });
        let track = g.current_track();
        let up_next = match (following || connect, g.queue.repeat, &track) {
            _ if connect => g.connect_up_next.iter().take(3).cloned().collect(),
            (true, _, _) => Vec::new(),
            (false, Repeat::Track, Some(current)) if g.status != Status::Idle => {
                vec![current.clone()]
            }
            _ => g.queue.upcoming().iter().take(3).cloned().collect(),
        };
        let position_ms = match &track {
            Some(t) if g.status != Status::Idle => g.clock.position().min(t.duration_ms),
            _ => 0,
        };
        Snapshot {
            track,
            status: g.status,
            position_ms,
            up_next,
            upcoming: if following || connect {
                0
            } else {
                g.queue.upcoming().len()
            },
            upcoming_ms: if following || connect {
                0
            } else {
                g.queue.upcoming_duration_ms()
            },
            volume: g.settings.volume,
            repeat: g.queue.repeat,
            crossfade: g.settings.crossfade(),
            following,
            connect,
            filter: g.mixer.filter(),
            sleep: g.sleep.state(),
        }
    }

    pub fn queue_view(&self) -> QueueView {
        let g = self.inner.lock();
        QueueView {
            current: g.current_track(),
            status: g.status,
            upcoming: g.queue.upcoming().to_vec(),
            repeat: g.queue.repeat,
            following: matches!(g.mode, Mode::Follow { .. }),
            connect: matches!(g.mode, Mode::Connect { .. }),
            duplicates: g.queue.duplicates(),
        }
    }

    /// Every song in the queue, played ones included, in order.
    pub fn queue_tracks(&self) -> Vec<Arc<TrackInfo>> {
        self.inner.lock().queue.items().to_vec()
    }

    pub fn health(&self) -> Health {
        let g = self.inner.lock();
        let (mode, pipe) = match g.mode {
            Mode::Queue => ("Discord queue", g.active),
            Mode::Follow { .. } => ("Following your Spotify", g.active),
            Mode::Connect { .. } => ("Spotify Connect", CONNECT_DECK),
        };
        Health {
            status: g.status,
            mode,
            buffered_ms: g.mixer.pipes[pipe].buffered_ms(),
            buffer_capacity_ms: PIPE_CAPACITY_MS,
            connect_ready: g.connect.is_some(),
        }
    }

    /// The song playing (or last played, once the queue ended).
    pub fn current_track(&self) -> Option<Arc<TrackInfo>> {
        self.inner.lock().current_track()
    }

    /// The song before the one playing.
    pub fn previous_track(&self) -> Option<Arc<TrackInfo>> {
        let g = self.inner.lock();
        if !matches!(g.mode, Mode::Queue) {
            return None;
        }
        g.queue.get(g.queue.previous_index()?).cloned()
    }

    pub fn position_ms(&self) -> Option<u32> {
        let g = self.inner.lock();
        (g.status != Status::Idle).then(|| g.clock.position())
    }
}

impl Inner {
    fn notify(&self, notice: Notice) {
        let _ = self.notices.send(notice);
    }

    fn current_track(&self) -> Option<Arc<TrackInfo>> {
        match &self.mode {
            Mode::Queue => self.queue.current().cloned(),
            Mode::Follow { track, .. } | Mode::Connect { track } => track.clone(),
        }
    }

    /// Returns true if we were following.
    /// Back to the Discord queue from follow mode or Spotify Connect.
    /// Returns the name of the mode that was switched off.
    fn leave_special_mode(&mut self) -> Option<&'static str> {
        match self.mode {
            Mode::Queue => None,
            Mode::Connect { .. } => {
                self.leave_connect(true);
                Some("Spotify Connect")
            }
            Mode::Follow { .. } => {
                self.stop_decks();
                self.mode = Mode::Queue;
                self.status = Status::Idle;
                self.clock.hold_at(0);
                Some("Follow mode")
            }
        }
    }

    fn save_settings(&self) {
        let store = self.store.clone();
        let settings = self.settings;
        tokio::task::spawn_blocking(move || store.save_settings(&settings));
    }
}

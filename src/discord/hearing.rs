//! Voice commands (beta): "Loski, skip" in the call. With voice commands on
//! (you turn them on in /voice) I stop deafening myself in calls, but I only
//! listen to people who said yes in /voice. Short bits of what they say are
//! turned into text on this computer, acted on if they start with my name,
//! and forgotten. While this is a beta, what was said to me goes in the log,
//! so the words I listen for can be tuned; other talk is only counted. With
//! talking back on, I answer out loud too (see `talk.rs`).

mod act;
mod answer;
mod call;
mod card;
mod choices;
mod model;
mod understand;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use tokio::sync::{Notify, mpsc};
use twilight_interactions::command::{CommandModel, CreateCommand};

use crate::{speech::Recognizer, spotify::auth::now_unix, talk::Talker};
pub use act::pick_again;
pub use answer::keep_talking;
use call::{Check, SOUNDS_WAITING, Sounds, Stream, Utterance, cut};
pub use call::{add_events, call_config, set_deaf};
#[cfg(test)]
pub use card::{VoiceView, voice_card};
pub use choices::{change, set_names, voice_cmd};
pub use model::{keep_ready, wake};
pub use understand::run;

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "voice",
    desc = "Voice commands (beta): say \"Loski, skip\" in the call"
)]
pub struct VoiceCmd;

/// What I can hear: the model, who said yes, and each person's speech as
/// it comes in.
pub struct Ears {
    /// Voice commands are on.
    on: AtomicBool,
    /// The speech model, while it's in memory (see `keep_ready`).
    recognizer: Mutex<Option<Arc<Recognizer>>>,
    /// Held while the model loads, so it's only loaded once.
    loading: tokio::sync::Mutex<()>,
    /// Who's in the call, or who said yes, changed.
    changed: Notify,
    /// People who said yes in /voice (Discord user ids).
    people: Mutex<HashSet<u64>>,
    /// Each voice stream in the call (Discord numbers them), and whose it is.
    streams: Mutex<HashMap<u32, Stream>>,
    /// What comes in, on its way to be cut into commands.
    sounds: std_mpsc::SyncSender<Sounds>,
    /// Voice commands are being turned on: the model is on its way.
    pub busy: AtomicBool,
    /// What came through from the call lately, for the log during the beta.
    check: Mutex<Check>,
    /// What I heard lately, newest first, for "Last heard" on /voice.
    notes: Mutex<VecDeque<Note>>,
    /// Talking back: the voice I answer in, when it's on.
    talker: Mutex<Option<Arc<Talker>>>,
    /// A voice for talking back is on its way: the MB it downloads.
    getting_voice: Mutex<Option<u32>>,
    /// The graphics-card voice is up (checked every so often).
    server_up: AtomicBool,
    /// The artists you play most, for the speech model, and when they were
    /// counted.
    artists: Mutex<Option<(Instant, Vec<String>)>>,
    /// How long the model took for the last few bits of speech (ms), newest
    /// first: how quick it is on this computer.
    speed: Mutex<VecDeque<u64>>,
}

/// Something I heard, kept in memory for "Last heard" on /voice.
#[derive(Clone)]
pub struct Note {
    /// When (Unix seconds).
    pub at: i64,
    pub user: u64,
    pub who: String,
    pub text: String,
    /// What came of it: "skipped.", "not for me"…
    pub outcome: String,
    pub took_ms: u64,
    /// Said to me (my name first). Other talk is only kept a short while,
    /// and only shown to whoever said it.
    pub for_me: bool,
}

/// How many notes are kept.
const NOTES_KEPT: usize = 20;
/// How long talk that wasn't for me is kept, for its speaker to check.
const TALK_KEPT_SECS: i64 = 120;
/// How many notes the card shows.
const NOTES_SHOWN: usize = 5;
/// How many of the model's times go into how quick it is here.
const SPEED_KEPT: usize = 20;

impl Ears {
    pub fn new(people: &[u64]) -> (Self, mpsc::Receiver<Utterance>) {
        let (heard, receiver) = mpsc::channel(8);
        let (sounds, incoming) = std_mpsc::sync_channel(SOUNDS_WAITING);
        let cutting = std::thread::Builder::new()
            .name("ears".into())
            .spawn(move || cut(incoming, heard));
        if let Err(e) = cutting {
            tracing::warn!("Voice commands can't hear anything: {e}");
        }
        (
            Self {
                on: AtomicBool::new(false),
                recognizer: Mutex::new(None),
                loading: tokio::sync::Mutex::new(()),
                changed: Notify::new(),
                people: Mutex::new(people.iter().copied().collect()),
                streams: Mutex::new(HashMap::new()),
                sounds,
                busy: AtomicBool::new(false),
                check: Mutex::new(Check::default()),
                notes: Mutex::new(VecDeque::new()),
                talker: Mutex::new(None),
                getting_voice: Mutex::new(None),
                server_up: AtomicBool::new(false),
                artists: Mutex::new(None),
                speed: Mutex::new(VecDeque::new()),
            },
            receiver,
        )
    }

    /// Voice commands are on. The model may be out of memory, until there's
    /// someone to listen to.
    pub fn listening(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    fn turn(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
        if !on {
            *self.recognizer.lock() = None;
        }
        self.look_again();
    }

    /// Has `keep_ready` look at who's in the call now.
    pub fn look_again(&self) {
        self.changed.notify_one();
    }

    fn recognizer(&self) -> Option<Arc<Recognizer>> {
        self.recognizer.lock().clone()
    }

    fn talker(&self) -> Option<Arc<Talker>> {
        self.talker.lock().clone()
    }

    /// Listening with `recognizer` from now on; `tried` is how long its
    /// first try took.
    fn use_recognizer(&self, recognizer: Recognizer, tried: Duration) {
        *self.recognizer.lock() = Some(Arc::new(recognizer));
        self.speed.lock().clear();
        self.timed(tried);
    }

    /// How long the model took for a bit of speech.
    fn timed(&self, took: Duration) {
        let mut speed = self.speed.lock();
        speed.push_front(took.as_millis() as u64);
        speed.truncate(SPEED_KEPT);
    }

    /// How long understanding a command usually takes here: the middle of
    /// the last few times.
    fn typical_ms(&self) -> Option<u64> {
        let mut times: Vec<u64> = self.speed.lock().iter().copied().collect();
        times.sort_unstable();
        times.get(times.len() / 2).copied()
    }

    fn set_people(&self, people: &[u64]) {
        *self.people.lock() = people.iter().copied().collect();
        // Anything half-heard from someone who just said no goes.
        let _ = self.sounds.try_send(Sounds::Forget);
        self.look_again();
    }

    fn note(&self, note: Note) {
        let mut notes = self.notes.lock();
        notes.push_front(note);
        let now = now_unix();
        notes.retain(|n| n.for_me || now - n.at <= TALK_KEPT_SECS);
        notes.truncate(NOTES_KEPT);
    }

    /// What `viewer` may see of what I heard lately: what was said to me
    /// (everyone's, for the owner), and their own other talk, briefly.
    pub fn last_heard(&self, viewer: u64, owner: bool) -> Vec<Note> {
        let now = now_unix();
        self.notes
            .lock()
            .iter()
            .filter(|n| {
                if n.for_me {
                    owner || n.user == viewer
                } else {
                    n.user == viewer && now - n.at <= TALK_KEPT_SECS
                }
            })
            .take(NOTES_SHOWN)
            .cloned()
            .collect()
    }
}

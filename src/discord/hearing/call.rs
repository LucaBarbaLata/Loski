//! What the call sends: whose voice is whose, and each person's speech cut
//! into bits by Silero on a thread of its own.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc as std_mpsc},
    time::{Duration, Instant},
};

use songbird::{
    Call, CoreEvent, Event, EventContext, EventHandler,
    driver::{Channels, DecodeConfig, DecodeMode, SampleRate},
    events::context_data::VoiceTick,
};
use tokio::sync::mpsc;

use super::Ears;
use crate::speech::{Detector, Segmenter};

/// Counts of what songbird handed over since the last report.
#[derive(Default)]
pub(super) struct Check {
    since: Option<Instant>,
    /// A report went out since the call was set up.
    reported: bool,
    ticks: u32,
    /// 20 ms frames of someone's voice.
    frames: u32,
    /// Of those, frames songbird could turn into sound.
    decoded: u32,
    /// Of those, frames from a voice Discord hasn't said is whose.
    unplaced: u32,
}

/// How often the beta's report goes in the log.
const CHECK_EVERY: Duration = Duration::from_secs(15);

/// A finished bit of speech from someone who said yes.
pub struct Utterance {
    pub(super) user: u64,
    pub(super) audio: Vec<i16>,
}

/// What the call sends for the people I listen to, for the thread that cuts
/// it up (see `cut`).
pub(super) enum Sounds {
    /// 20 ms of each voice: whose it is, and what they said, or nothing.
    Tick(Vec<(u64, Option<Vec<i16>>)>),
    /// Drop what's half-heard.
    Forget,
}

/// Ticks that may wait to be cut up: a second's worth.
pub(super) const SOUNDS_WAITING: usize = 50;

/// Cuts each person's voice into bits of speech, on a thread of its own:
/// Silero takes a few milliseconds a look, too long for the call's events.
pub(super) fn cut(sounds: std_mpsc::Receiver<Sounds>, heard: mpsc::Sender<Utterance>) {
    let mut voices: HashMap<u64, Segmenter> = HashMap::new();
    let mut silero = None;
    for sounds in sounds {
        let Sounds::Tick(tick) = sounds else {
            voices.clear();
            continue;
        };
        let silero = silero.get_or_insert_with(|| {
            Detector::new()
                .inspect_err(|e| tracing::warn!("Voice commands: {e:#}; going by loudness instead"))
                .ok()
        });
        for (user, pcm) in tick {
            let voice = voices.entry(user).or_default();
            match pcm {
                Some(pcm) => voice.hear(&pcm, |samples| match silero {
                    Some(silero) => silero.speech(samples),
                    None => 1.0,
                }),
                None => voice.silence(),
            }
            if let Some(audio) = voice.finished() {
                // Full means people are talking over each other: let it go.
                let _ = heard.try_send(Utterance { user, audio });
            }
        }
    }
}

/// One voice in the call, and whose it is.
#[derive(Default)]
pub(super) struct Stream {
    user: Option<u64>,
    /// Their voice has come through at least once (said in the log).
    came_through: bool,
}

impl Ears {
    /// One 20 ms tick of the call: each person's audio, or their silence.
    fn tick(&self, tick: &VoiceTick) {
        self.count(tick);
        if !self.listening() {
            return;
        }
        let people = self.people.lock().clone();
        let mut sounds = Vec::new();
        {
            let mut streams = self.streams.lock();
            for (ssrc, data) in &tick.speaking {
                let Some(stream) = streams.get_mut(ssrc) else {
                    continue;
                };
                // Never keep anything from someone who didn't say yes.
                if let Some(user) = stream.user.filter(|user| people.contains(user)) {
                    if !stream.came_through && data.decoded_voice.is_some() {
                        stream.came_through = true;
                        tracing::info!("Voice (beta): I can hear {user}");
                    }
                    sounds.push((user, data.decoded_voice.clone()));
                }
            }
            for ssrc in &tick.silent {
                let user = streams.get(ssrc).and_then(|stream| stream.user);
                if let Some(user) = user.filter(|user| people.contains(user)) {
                    sounds.push((user, None));
                }
            }
        }
        if !sounds.is_empty() {
            // Full means this computer can't keep up: better a gap than
            // answering ever later.
            let _ = self.sounds.try_send(Sounds::Tick(sounds));
        }
    }

    fn who_is(&self, ssrc: u32, user: u64) {
        let mut streams = self.streams.lock();
        let stream = streams.entry(ssrc).or_default();
        if stream.user != Some(user) {
            tracing::info!("Voice (beta): voice {ssrc} is {user}");
        }
        stream.user = Some(user);
    }

    /// Beta: says in the log what the call hands over, once after joining
    /// and again whenever there are voices it can't tell whose they are, to
    /// see where a command gets lost.
    pub(super) fn count(&self, tick: &VoiceTick) {
        let placed: HashSet<u32> = self
            .streams
            .lock()
            .iter()
            .filter(|(_, s)| s.user.is_some())
            .map(|(ssrc, _)| *ssrc)
            .collect();
        let mut check = self.check.lock();
        let now = Instant::now();
        let since = *check.since.get_or_insert(now);
        check.ticks += 1;
        for (ssrc, data) in &tick.speaking {
            check.frames += 1;
            check.decoded += u32::from(data.decoded_voice.is_some());
            check.unplaced += u32::from(!placed.contains(ssrc));
        }
        if now - since < CHECK_EVERY {
            return;
        }
        if !check.reported || check.unplaced > 0 {
            tracing::info!(
                "Voice (beta) check, last {} s: {} ticks, {} frames of voice ({} decoded, {} from voices I can't place), {} voices placed",
                (now - since).as_secs(),
                check.ticks,
                check.frames,
                check.decoded,
                check.unplaced,
                placed.len(),
            );
        }
        *check = Check {
            since: Some(now),
            reported: true,
            ..Check::default()
        };
    }
}

/// songbird's side: who each voice stream belongs to, and each tick's audio.
struct Listening {
    ears: Arc<Ears>,
}

#[async_trait::async_trait]
impl EventHandler for Listening {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        match ctx {
            EventContext::SpeakingStateUpdate(speaking) => {
                if let Some(user) = speaking.user_id {
                    self.ears.who_is(speaking.ssrc, user.0);
                }
            }
            EventContext::VoiceTick(tick) => self.ears.tick(tick),
            _ => {}
        }
        None
    }
}

/// How every call is joined: decoding people's voices at the model's rate.
/// songbird only switches decoding on as a call connects, never later, so
/// it's always on; while Loski is deafened nothing arrives to decode.
pub fn call_config() -> songbird::Config {
    let decode = DecodeConfig::new(Channels::Mono, SampleRate::Hz16000);
    songbird::Config::default().decode_mode(DecodeMode::Decode(decode))
}

/// The call's ears: whose voice is whose, noted whether or not voice
/// commands are on, and with them on, what people say. Discord says whose
/// voice is whose once, the moment the call connects, so these go in
/// before joining (with the call's other events cleared).
pub fn add_events(call: &mut Call, ears: &Arc<Ears>) {
    call.add_global_event(
        Event::Core(CoreEvent::SpeakingStateUpdate),
        Listening { ears: ears.clone() },
    );
    if ears.listening() {
        call.add_global_event(
            Event::Core(CoreEvent::VoiceTick),
            Listening { ears: ears.clone() },
        );
    }
}

/// Undeafened while voice commands are on, deafened otherwise. Once the
/// call is connected.
pub async fn set_deaf(call: &mut Call, ears: &Ears) {
    let listening = ears.listening();
    if call.is_deaf() == listening {
        let _ = call.deafen(!listening).await;
    }
    *ears.check.lock() = Check::default();
    if listening {
        tracing::info!(
            "Voice (beta): listening in the call ({} deafened)",
            if call.is_deaf() { "still" } else { "not" }
        );
    }
}

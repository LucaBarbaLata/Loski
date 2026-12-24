//! Voice commands (beta), the part that knows nothing about Discord: the
//! speech model, turning a few seconds of someone talking into text on this
//! computer (whisper.cpp), and what that text asks for.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use tokio::{io::AsyncWriteExt, sync::oneshot};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadContext,
    WhisperVadContextParams,
};

/// A speech model to pick from in /voice: one of whisper.cpp's English ones.
pub struct Model {
    pub key: &'static str,
    pub label: &'static str,
    /// What it's like, for the menu.
    pub about: &'static str,
    file: &'static str,
    sha256: &'static str,
    /// Its size, to say before it downloads.
    pub mb: u32,
}

/// The speech models, the usual one first.
pub static MODELS: [Model; 2] = [
    Model {
        key: "accurate",
        label: "Accurate",
        about: "The usual one, the surest of what it hears",
        file: "ggml-base.en-q5_1.bin",
        sha256: "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f",
        mb: 60,
    },
    Model {
        key: "quick",
        label: "Quick",
        about: "About 2× faster, for slower computers",
        file: "ggml-tiny.en-q5_1.bin",
        sha256: "c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b",
        mb: 31,
    },
];

/// A model whose try took longer than this keeps people waiting.
const SLOW_TRY: Duration = Duration::from_millis(800);
/// The quick model at this speed means the usual one, which takes about
/// twice as long, is quick enough too.
const FAST_TRY: Duration = Duration::from_millis(300);

/// The model that suits a computer where trying `model` took `tried`: the
/// surest one that doesn't keep people waiting.
pub fn suited(model: &'static Model, tried: Duration) -> &'static Model {
    let [accurate, quick] = &MODELS;
    if model.key == accurate.key && tried > SLOW_TRY {
        quick
    } else if model.key == quick.key && tried < FAST_TRY {
        accurate
    } else {
        model
    }
}

/// The model with this key, or the usual one.
pub fn model(key: Option<&str>) -> &'static Model {
    MODELS
        .iter()
        .find(|m| Some(m.key) == key)
        .unwrap_or(&MODELS[0])
}

/// Samples a second, as the model hears them.
pub const RATE: usize = 16_000;

impl Model {
    pub fn path(&self, data_dir: &Path) -> PathBuf {
        data_dir.join("models").join(self.file)
    }

    /// Downloads it once, and checks it's the file it should be.
    pub async fn fetch(&self, http: &reqwest::Client, data_dir: &Path) -> Result<PathBuf> {
        let path = self.path(data_dir);
        if path.exists() {
            return Ok(path);
        }
        let dir = path.parent().context("no models folder")?;
        tokio::fs::create_dir_all(dir).await?;
        let partial = path.with_extension("part");
        let url = format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{}",
            self.file
        );
        let mut response = http
            .get(url)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .context("couldn't reach Hugging Face for the speech model")?
            .error_for_status()?;
        let mut file = tokio::fs::File::create(&partial).await?;
        let mut hasher = Sha256::new();
        while let Some(chunk) = response.chunk().await? {
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);
        if format!("{:x}", hasher.finalize()) != self.sha256 {
            let _ = tokio::fs::remove_file(&partial).await;
            bail!("the speech model didn't arrive whole (its checksum is off); try again");
        }
        tokio::fs::rename(&partial, &path).await?;
        tracing::info!("Downloaded the speech model to {}", path.display());
        Ok(path)
    }
}

/// Whether this processor runs the model as Loski's image builds it: with
/// AVX2 on Intel and AMD (any of the last ten years or so), on any 64-bit ARM.
pub fn cpu_supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx")
            && std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("fma")
            && std::is_x86_feature_detected!("f16c")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

/// What the model made of one bit of speech, and how long it took.
pub struct Heard {
    pub text: String,
    pub took: Duration,
    /// How sure the model was of its words, on average (0 to 1). Humming
    /// or a cough written down as "Loski" comes out low.
    pub confidence: f32,
}

/// One bit of speech, for the model.
pub struct Bit {
    pub samples: Vec<f32>,
    /// Words it might not expect (see `prompt`).
    pub prompt: String,
    /// With more room than it needs: slower, and it gets some short
    /// commands it otherwise loses after a letter or two (see `cut_short`).
    pub wide: bool,
}

struct Job {
    bit: Bit,
    reply: oneshot::Sender<Result<Heard>>,
}

/// The model, loaded on a thread of its own; bits of speech queue there.
pub struct Recognizer {
    jobs: std_mpsc::SyncSender<Job>,
}

impl Recognizer {
    /// Loads the model (a second or two) and starts its thread. It's tried
    /// on a moment of silence first, twice, since the first go is the
    /// slowest; how long the second took is about the least a command takes
    /// on this computer. When that's slow, it may just be busy right now, so
    /// it gets another go.
    pub fn start(model: &Path) -> Result<(Self, Duration)> {
        // whisper.cpp writes a lot to stderr; this keeps it quiet.
        whisper_rs::install_logging_hooks();
        let context = WhisperContext::new_with_params(model, WhisperContextParameters::default())
            .context("couldn't load the speech model")?;
        let mut state = context
            .create_state()
            .context("couldn't load the speech model")?;
        let quiet = Bit {
            samples: vec![0.0; RATE],
            prompt: String::new(),
            wide: false,
        };
        transcribe(&mut state, &quiet, threads())?;
        let mut tried = transcribe(&mut state, &quiet, threads())?.took;
        if tried > SLOW_TRY {
            tried = tried.min(transcribe(&mut state, &quiet, threads())?.took);
        }
        let (jobs, queue) = std_mpsc::sync_channel::<Job>(3);
        std::thread::Builder::new()
            .name("speech".into())
            .spawn(move || {
                for job in queue {
                    let heard = transcribe(&mut state, &job.bit, threads());
                    let _ = job.reply.send(heard);
                }
            })?;
        Ok((Self { jobs }, tried))
    }

    /// The text for `bit` (mono, 16 kHz). None when a few are queued
    /// already (people talking over each other): by then it'd be too late
    /// to act on.
    pub async fn hear(&self, bit: Bit) -> Option<Result<Heard>> {
        let (reply, answer) = oneshot::channel();
        self.jobs.try_send(Job { bit, reply }).ok()?;
        answer.await.ok()
    }
}

/// Runs everything voice commands need on a moment of silence, for `loski
/// selftest`: how long the model takes.
pub fn try_out(model: &Path) -> Result<Duration> {
    if !cpu_supported() {
        bail!("this processor can't run it");
    }
    Detector::new()?.speech(&[0.0; LOOK_BACK]);
    Ok(Recognizer::start(model)?.1)
}

/// Hands memory the model left behind back to the system: the allocator
/// would keep it for later otherwise.
pub fn give_back_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it only looks through the allocator's own free lists.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The most the model may write for one bit of speech.
const MAX_TOKENS: i32 = 32;
/// Samples in one 20 ms frame, as the call hands them over.
pub const FRAME: usize = RATE / 50;
/// Samples Silero looks at in one go.
const WINDOW: usize = 512;
/// How far back it looks each time: it needs a run-up to be sure.
const LOOK_BACK: usize = 16 * WINDOW;
/// Frames between looks. A look takes about 4 ms.
const LOOK_EVERY: u32 = 5;
/// The same in a pause, to notice at once that they go on ("Loski… skip").
const LOOK_EVERY_PAUSED: u32 = 2;
/// How sure it has to be that someone's speaking, and that they still are.
const SPEECH: f32 = 0.5;
const STILL_SPEECH: f32 = 0.35;
/// Quieter than this isn't someone at their microphone.
const FAINT: f64 = 100.0;
/// Frames a level is averaged over.
const SMOOTH_FRAMES: usize = 3;
/// Quiet this long (in frames) ends a bit of speech. On the bench, the
/// pause after "Loski" goes up to 26.
const END_QUIET: u32 = 32;
/// So does this long without anything near as loud as they were: what's
/// left is someone else in the room, or a song with someone singing.
const END_SOFT: u32 = 40;
/// How far under their loudest still counts as them, in dB.
const THEIRS_DB: f64 = 10.0;
/// Less speech than this (in frames) is a cough, not a command.
const MIN_VOICED: u32 = 12;
/// Longer than this is talk, not a command.
const MAX_FRAMES: usize = 7 * 50;
/// Frames kept from just before speech starts, for a soft first sound, and
/// from after it ends.
const BEFORE_FRAMES: usize = 15;
const AFTER_FRAMES: usize = 15;

/// Tells speech from anything else (music, a fan, typing): Silero's voice
/// detector, which whisper.cpp runs too. It's part of the program, at under
/// a megabyte.
pub struct Detector(WhisperVadContext);

static SILERO: &[u8] = include_bytes!("../assets/silero/silero-vad-v6.2.0.bin");

impl Detector {
    pub fn new() -> Result<Self> {
        whisper_rs::install_logging_hooks();
        // whisper.cpp only reads it from a file: one each, for the tests that
        // load it side by side.
        static LOADED: AtomicU32 = AtomicU32::new(0);
        let file = std::env::temp_dir().join(format!(
            "loski-silero-{}-{}.bin",
            std::process::id(),
            LOADED.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&file, SILERO).context("couldn't write Silero out")?;
        let mut params = WhisperVadContextParams::new();
        params.set_n_threads(1);
        let context = WhisperVadContext::new(&file.to_string_lossy(), params);
        let _ = std::fs::remove_file(&file);
        Ok(Self(context.context("couldn't load Silero")?))
    }

    /// How much the end of `samples` (about the last tenth of a second)
    /// sounds like someone speaking, from 0 to 1.
    pub fn speech(&mut self, samples: &[f32]) -> f32 {
        // Whole windows, up to the newest sample.
        let samples = &samples[samples.len() % WINDOW..];
        if samples.is_empty() || self.0.detect_speech(samples).is_err() {
            return 0.0;
        }
        let sure = self.0.probabilities();
        sure[sure.len().saturating_sub(3)..]
            .iter()
            .copied()
            .fold(0.0, f32::max)
    }
}

/// Cuts one person's voice, a frame at a time, into bits of speech short
/// enough to be commands. Silero says what's speech, so music from their
/// speakers isn't; and someone else talking near their microphone is told
/// apart by being quieter than they are.
#[derive(Default)]
pub struct Segmenter {
    /// The last moments as they came, for Silero.
    context: Vec<f32>,
    /// Frames since it last looked.
    fresh: u32,
    /// What it said then.
    speaking: bool,
    /// The last few frames' levels.
    recent: VecDeque<f64>,
    /// The speech so far, and how loud each frame of it is.
    audio: VecDeque<i16>,
    levels: VecDeque<f64>,
    /// The moment before speech starts, kept so a soft first sound comes along.
    before: Vec<i16>,
    /// The loudest they've been.
    loudest: f64,
    /// Frames since they last spoke.
    quiet: u32,
    /// Frames since anyone spoke about as loud as they do.
    soft: u32,
    /// Frames of speech in all.
    voiced: u32,
    /// It went on for longer than a command, so the start is gone.
    long: bool,
}

impl Segmenter {
    /// A frame of their voice. `speech` says how much the end of what it's
    /// given sounds like speech (see `Detector::speech`).
    pub fn hear(&mut self, pcm: &[i16], mut speech: impl FnMut(&[f32]) -> f32) {
        // Averaged over a few frames, so a drum hit doesn't count for much.
        self.recent.push_back(rms(pcm));
        if self.recent.len() > SMOOTH_FRAMES {
            self.recent.pop_front();
        }
        let level = self.recent.iter().sum::<f64>() / self.recent.len() as f64;

        self.context
            .extend(pcm.iter().map(|&s| f32::from(s) / 32768.0));
        if self.context.len() > LOOK_BACK {
            self.context.drain(..self.context.len() - LOOK_BACK);
        }
        self.fresh += 1;
        let paused = !self.speaking && !self.audio.is_empty();
        if self.fresh
            >= if paused {
                LOOK_EVERY_PAUSED
            } else {
                LOOK_EVERY
            }
        {
            self.fresh = 0;
            let enough = if self.speaking { STILL_SPEECH } else { SPEECH };
            self.speaking = speech(&self.context) >= enough;
        }

        let voice = self.speaking && level >= FAINT;
        if voice {
            self.quiet = 0;
            self.voiced += 1;
            self.loudest = self.loudest.max(level);
        } else {
            self.quiet = self.quiet.saturating_add(1);
        }
        if voice && level >= under(self.loudest, THEIRS_DB) {
            self.soft = 0;
        } else {
            self.soft = self.soft.saturating_add(1);
        }
        if !voice && self.audio.is_empty() {
            self.before.extend_from_slice(pcm);
            let keep = BEFORE_FRAMES * FRAME;
            if self.before.len() > keep {
                self.before.drain(..self.before.len() - keep);
            }
            return;
        }
        if self.audio.is_empty() {
            self.levels
                .extend(std::iter::repeat_n(0.0, self.before.len() / FRAME));
            self.audio.extend(self.before.drain(..));
        }
        self.audio.extend(pcm);
        self.levels.push_back(level);
        // Only the end of a long stretch is kept: a command may still come
        // at the end of someone else's talk.
        while self.levels.len() > MAX_FRAMES {
            self.levels.pop_front();
            self.audio.drain(..FRAME.min(self.audio.len()));
            self.long = true;
        }
    }

    /// A frame where they sent nothing.
    pub fn silence(&mut self) {
        self.quiet = self.quiet.saturating_add(1);
        self.soft = self.soft.saturating_add(1);
        self.context.clear();
        self.fresh = 0;
        self.speaking = false;
        self.recent.clear();
        self.before.clear();
    }

    /// The speech that just ended, if any (and it can be a command).
    pub fn finished(&mut self) -> Option<Vec<i16>> {
        if self.audio.is_empty() || (self.quiet < END_QUIET && self.soft < END_SOFT) {
            return None;
        }
        // From where they start to where they stop: around it may be
        // someone else, further from the microphone.
        let theirs = under(self.loudest, THEIRS_DB);
        let first = self.levels.iter().position(|&l| l >= theirs)?;
        let last = self.levels.iter().rposition(|&l| l >= theirs)?;
        let from = first.saturating_sub(BEFORE_FRAMES);
        let to = (last + 1 + AFTER_FRAMES).min(self.levels.len());
        let command = self.voiced >= MIN_VOICED && !(self.long && from == 0);
        let audio = command.then(|| {
            self.audio
                .iter()
                .copied()
                .skip(from * FRAME)
                .take((to - from) * FRAME)
                .collect()
        });
        self.forget();
        audio
    }

    /// Drops whatever was half-heard.
    pub fn forget(&mut self) {
        self.audio = VecDeque::new();
        self.levels.clear();
        self.loudest = 0.0;
        self.voiced = 0;
        self.long = false;
    }
}

/// `level`, `db` lower.
fn under(level: f64, db: f64) -> f64 {
    level / 10f64.powf(db / 20.0)
}

fn rms(pcm: &[i16]) -> f64 {
    if pcm.is_empty() {
        return 0.0;
    }
    let sum: f64 = pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / pcm.len() as f64).sqrt()
}

/// Threads for the model: more than four don't make it quicker.
fn threads() -> i32 {
    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4)) as i32
}

fn transcribe(state: &mut whisper_rs::WhisperState, bit: &Bit, threads: i32) -> Result<Heard> {
    let started = Instant::now();
    let samples = &bit.samples[..];
    // The model wants a second at least; short commands get some silence.
    let mut padded;
    let samples = if samples.len() < RATE {
        padded = samples.to_vec();
        padded.resize(RATE + RATE / 4, 0.0);
        &padded[..]
    } else {
        samples
    };
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some("en"));
    params.set_n_threads(threads);
    params.set_no_context(true);
    params.set_single_segment(true);
    params.set_no_timestamps(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    // No slower second tries: a command misheard is just said again.
    params.set_temperature_inc(0.0);
    // A command is a handful of words. This stops the model going round in
    // circles ("Loski, pause. Loski, pause…"), which once took 15 seconds.
    params.set_max_tokens(MAX_TOKENS);
    let context = audio_ctx(samples.len() as f32 / RATE as f32);
    params.set_audio_ctx(if bit.wide {
        context.max(WIDE_CTX)
    } else {
        context
    });
    // Names and command words it might not expect.
    params.set_initial_prompt(&bit.prompt);
    state
        .full(params, samples)
        .context("the speech model failed")?;
    let mut text = Vec::new();
    let mut sure = Vec::new();
    for segment in state.as_iter() {
        if let Ok(words) = segment.to_str_lossy() {
            text.push(words.into_owned());
        }
        for i in 0..segment.n_tokens() {
            let Some(token) = segment.get_token(i) else {
                continue;
            };
            // Markers like [_BEG_] and <|endoftext|> aren't words.
            let marker = token
                .to_str_lossy()
                .is_ok_and(|t| t.starts_with("[_") || t.starts_with("<|"));
            if !marker {
                sure.push(token.token_probability());
            }
        }
    }
    let confidence = if sure.is_empty() {
        0.0
    } else {
        sure.iter().sum::<f32>() / sure.len() as f32
    };
    Ok(Heard {
        text: text.join(" ").trim().to_string(),
        took: started.elapsed(),
        confidence,
    })
}

/// How much of the model's 30-second window `seconds` of speech gets:
/// much quicker than all of it for a few words. Cut any closer and it
/// starts losing words: on the bench, half the commands came out as just
/// "L" with the speech's length plus a little, and the shortest ones
/// ("Loski, stop") still did until the window was at least 384.
fn audio_ctx(seconds: f32) -> i32 {
    ((seconds * 50.0) as i32 + 256).clamp(384, 1500)
}

/// The window for a second listen.
const WIDE_CTX: i32 = 768;

/// Whether the model stopped after a piece of the bot's name ("L", "Los"),
/// which it does with some short commands over music: worth another listen,
/// with more room.
pub fn cut_short(text: &str, names: &[String]) -> bool {
    let words = words_of(text);
    let [word] = words.as_slice() else {
        return false;
    };
    names.iter().any(|name| {
        let name = name.to_lowercase();
        word.chars().next() == name.chars().next() && word.chars().count() < name.chars().count()
    })
}

/// Hints for the model: the bot's names, the words it listens for, and the
/// artists you play, so they're spelled the way you'd search for them.
pub fn prompt(names: &[String], artists: &[String]) -> String {
    let name = names.first().map_or("Loski", String::as_str);
    let mut hints = format!(
        "{name}, pause. {name}, skip. {name}, play Midnight City. {name}, volume up. {name}, like this."
    );
    for other in names.iter().skip(1) {
        hints.push_str(&format!(" {other}, skip."));
    }
    if !artists.is_empty() {
        hints.push_str(&format!(" Songs by {}.", artists.join(", ")));
    }
    hints
}

/// What someone asked for out loud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spoken {
    Pause,
    Resume,
    Skip,
    Previous,
    Leave,
    Louder,
    Quieter,
    Volume(u8),
    Shuffle,
    Like,
    /// No like after all.
    Unlike,
    Play(String),
    /// What's playing, said out loud.
    WhatsPlaying,
    /// A song right after this one.
    PlayNext(String),
    /// A song at the end of the queue.
    Add(String),
    /// Your liked songs.
    Liked,
    /// One of your playlists, by name.
    Playlist(String),
    /// A radio from what's playing.
    Radio,
    /// Songs like this one, or like this artist's.
    SomethingLike(String),
    /// A question about the music.
    Ask(Question),
    Repeat(RepeatWhat),
    /// Forward this many seconds, or back when below 0.
    Seek(i32),
    /// Leave in this many minutes, or after this song.
    Sleep(Option<u32>),
    /// No sleep timer after all.
    SleepOff,
}

impl Spoken {
    /// Whether it names a song or a playlist, whose spelling matters for
    /// finding it.
    pub fn names_something(&self) -> bool {
        matches!(
            self,
            Spoken::Play(_)
                | Spoken::PlayNext(_)
                | Spoken::Add(_)
                | Spoken::Playlist(_)
                | Spoken::SomethingLike(_)
        )
    }
}

/// What "repeat" is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatWhat {
    Off,
    Song,
    Queue,
}

/// What a question about the music is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// Who sings the song.
    Artist,
    Album,
    /// When it came out.
    Year,
    /// How long it is, and how much is left.
    Length,
    /// What plays after it.
    Next,
    /// What played before it.
    Before,
    /// Who asked for it.
    AskedBy,
    /// How often you've heard it.
    Plays,
    /// How much is in the queue.
    Queue,
}

/// What `text` asks the bot called `name` for, when a sentence in it starts
/// with the name (or something close, like "Lowski", or "hey Loski"); the
/// model writes down whoever else is talking nearby too. `None` is people
/// talking; `Some(Err(..))` is said to the bot but not a command it knows,
/// with what came after the name.
pub fn understand(text: &str, name: &str) -> Option<Result<Spoken, String>> {
    let target: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    if target.is_empty() {
        return None;
    }
    // The words, and where each sentence starts among them.
    let mut words = Vec::new();
    let mut starts = Vec::new();
    for sentence in text.split_inclusive(['.', '?', '!']) {
        starts.push(words.len());
        words.extend(words_of(sentence));
    }
    let mut not_a_command = None;
    for start in starts {
        // The name comes first, after a "hey" or "okay" at most, said as one
        // word or as two. Anywhere else it's people talking about the bot.
        let at = start
            + words[start.min(words.len())..]
                .iter()
                .take_while(|w| GREETINGS.contains(&w.as_str()))
                .count()
                .min(2);
        let Some(len) = [1, 2]
            .into_iter()
            .find(|&n| at + n <= words.len() && sounds_like(&words[at..at + n].concat(), &target))
        else {
            continue;
        };
        let rest = &words[at + len..];
        match command_in(rest) {
            Some(spoken) => return Some(Ok(spoken)),
            None => {
                not_a_command.get_or_insert_with(|| {
                    rest.iter()
                        .map(String::as_str)
                        .filter(|w| !FILLER.contains(w))
                        .collect::<Vec<_>>()
                        .join(" ")
                });
            }
        }
    }
    not_a_command.map(Err)
}

/// Like `understand`, for a bot answering to any of `names`.
pub fn understand_any(text: &str, names: &[String]) -> Option<Result<Spoken, String>> {
    let mut not_a_command = None;
    for name in names {
        match understand(text, name) {
            Some(Ok(spoken)) => return Some(Ok(spoken)),
            Some(Err(rest)) => {
                not_a_command.get_or_insert(Err(rest));
            }
            None => {}
        }
    }
    not_a_command
}

/// A command said without the name, right after someone said just the
/// name ("Loski." … "Skip.").
pub fn command(text: &str) -> Option<Spoken> {
    command_in(&words_of(text))
}

/// Words as the commands are matched: lowercase, without punctuation.
fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ';' | ':'))
        .map(|w| {
            // "Loski's" is the name too, and "don't" is "dont".
            w.chars()
                .filter(|c| c.is_alphanumeric() || *c == '%')
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Words that say nothing about what's asked.
const FILLER: [&str; 3] = ["please", "now", "thanks"];

/// The command in what came after the name.
fn command_in(words: &[String]) -> Option<Spoken> {
    let mut rest: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|w| !FILLER.contains(w))
        .collect();
    if let ["can" | "could" | "would" | "will", "you", ..] = rest.as_slice() {
        rest.drain(..2);
    }
    // A question that isn't about the music isn't a command either, whatever
    // words are in it ("what should we do next week").
    let asking = matches!(
        rest.as_slice(),
        [
            "who" | "whos" | "what" | "whats" | "which" | "when" | "where" | "wheres",
            ..
        ]
    ) || matches!(rest.as_slice(), ["how", next, ..] if *next != "about");
    pattern(&rest)
        .or_else(|| phrase(&rest))
        .or_else(|| (!asking).then(|| keyword(&rest)).flatten())
}

/// Below this, a bare "Loski" or words that aren't a command are let go. On
/// the bench, humming came out 4 to 56% sure (once written as "Loski,"),
/// commands at least 73%, and someone talking to Loski 94% or more.
const SURE_NAME: f32 = 0.65;
/// Below this, even a command is let go: the model wasn't hearing words.
const SURE_COMMAND: f32 = 0.45;

/// Whether the model was sure enough of its words to act on `meaning`.
pub fn sure_enough(meaning: &Option<Result<Spoken, String>>, confidence: f32) -> bool {
    match meaning {
        Some(Ok(_)) => confidence >= SURE_COMMAND,
        Some(Err(_)) => confidence >= SURE_NAME,
        None => true,
    }
}

/// What may come before the name.
const GREETINGS: [&str; 10] = [
    "hey", "hi", "ok", "okay", "yo", "oh", "um", "uh", "so", "alright",
];

/// A command said just so.
fn phrase(rest: &[&str]) -> Option<Spoken> {
    Some(match rest.join(" ").as_str() {
        "pause" | "stop" | "pause it" | "pause the music" | "stop the music" | "hold on"
        | "wait" => Spoken::Pause,
        "resume" | "start" | "play" | "continue" | "unpause" | "keep going" | "go on"
        | "play the music" | "start the music" => Spoken::Resume,
        "skip" | "next" | "skip it" | "skip this" | "skip this song" | "skip the song"
        | "next song" | "play next" | "play the next song" | "play the next one" => Spoken::Skip,
        "previous" | "back" | "go back" | "previous song" | "last song" => Spoken::Previous,
        "leave" | "go away" | "disconnect" | "bye" | "goodbye" | "get out" => Spoken::Leave,
        "louder" | "volume up" | "turn it up" | "turn up" | "turn up the volume" => Spoken::Louder,
        "quieter"
        | "softer"
        | "volume down"
        | "turn it down"
        | "turn down"
        | "turn down the volume" => Spoken::Quieter,
        "shuffle" | "shuffle the queue" => Spoken::Shuffle,
        "like" | "like it" | "like this" | "like this song" | "i like this"
        | "i like this song" | "love this" | "i love this" | "i love this song" | "heart"
        | "heart this" => Spoken::Like,
        "unlike" | "unlike it" | "unlike this" | "unlike this song" | "take back my like"
        | "take my like back" | "take the like back" | "remove my like" => Spoken::Unlike,
        _ => match rest {
            ["volume" | "set", .., amount] => Spoken::Volume(number(amount)?),
            ["play", song @ ..] if !song.is_empty() => Spoken::Play(song.join(" ")),
            _ => return None,
        },
    })
}

/// Commands with something particular in them, tried first: a time and a
/// direction ("back 10 seconds"), a song and where it goes ("play Numb
/// next"), what to repeat, when to leave.
fn pattern(rest: &[&str]) -> Option<Spoken> {
    let text = rest.join(" ");
    let fixed = match text.as_str() {
        "whats playing"
        | "what is playing"
        | "whats playing now"
        | "what song is playing"
        | "whats this"
        | "what is this"
        | "whats this song"
        | "what is this song"
        | "what song is this"
        | "whats the song"
        | "who is this"
        | "whos this" => Some(Spoken::WhatsPlaying),
        "radio"
        | "start a radio"
        | "start radio"
        | "play a radio"
        | "more like this"
        | "play more like this"
        | "play something like this"
        | "something like this" => Some(Spoken::Radio),
        "play my liked songs"
        | "play my likes"
        | "play my liked"
        | "play my favorites"
        | "play my favourites"
        | "play liked songs"
        | "liked songs"
        | "my liked songs" => Some(Spoken::Liked),
        "cancel the sleep timer"
        | "cancel sleep timer"
        | "cancel sleep"
        | "no sleep timer"
        | "stop the sleep timer"
        | "turn off the sleep timer" => Some(Spoken::SleepOff),
        "stop after this song"
        | "stop after this one"
        | "sleep after this song"
        | "leave after this song"
        | "leave after this one" => Some(Spoken::Sleep(None)),
        _ => None,
    };
    if fixed.is_some() {
        return fixed;
    }
    if let Some(asked) = question(rest).or_else(|| similar(rest)) {
        return Some(asked);
    }
    match rest {
        // "Liked" is often heard as "like", "life" or "light".
        ["play", "my", word, "songs" | "song" | "music"] | ["play", "my", word]
            if word.starts_with("li") || word.starts_with("favo") =>
        {
            return Some(Spoken::Liked);
        }
        ["play", "my" | "the", "playlist", name @ ..] | ["play", "playlist", name @ ..]
            if !name.is_empty() =>
        {
            return Some(Spoken::Playlist(name.join(" ")));
        }
        ["play", "my", name @ .., "playlist"] if !name.is_empty() => {
            return Some(Spoken::Playlist(name.join(" ")));
        }
        ["play" | "add" | "queue" | "put", song @ .., "next"] if !song.is_empty() => {
            return Some(Spoken::PlayNext(song.join(" ")));
        }
        ["add" | "queue", song @ ..] if !song.is_empty() => {
            let song = match song {
                [song @ .., "to", "the", "queue" | "list"] | [song @ .., "to", "queue"] => song,
                song => song,
            };
            if !song.is_empty() {
                return Some(Spoken::Add(song.join(" ")));
            }
        }
        _ => {}
    }
    let has = |words: &[&str]| rest.iter().any(|w| words.contains(w));
    if has(&["repeat", "repeating", "loop", "looping"]) {
        return Some(Spoken::Repeat(
            if has(&["off", "stop", "dont", "no", "cancel", "not"]) {
                RepeatWhat::Off
            } else if has(&["queue", "cue", "all", "everything", "playlist", "list"]) {
                RepeatWhat::Queue
            } else {
                RepeatWhat::Song
            },
        ));
    }
    // A stretch of time: "30 seconds", "a minute", "half an hour".
    let unit = rest.iter().position(|w| {
        matches!(
            *w,
            "second"
                | "seconds"
                | "secs"
                | "sec"
                | "minute"
                | "minutes"
                | "mins"
                | "hour"
                | "hours"
        )
    });
    if let Some(at) = unit {
        let count = if rest[..at].contains(&"half") {
            None
        } else {
            rest[..at].iter().rev().find_map(|w| amount(w))
        };
        let forward = has(&["forward", "ahead", "skip"]);
        let back = has(&["back", "backward", "backwards", "rewind"]);
        let seconds = match rest[at] {
            "hour" | "hours" => count.map_or(1800, |n| n * 3600),
            "minute" | "minutes" | "mins" => count.map_or(30, |n| n * 60),
            _ => count.unwrap_or(15),
        };
        if forward != back {
            let seconds = seconds.min(3600) as i32;
            return Some(Spoken::Seek(if forward { seconds } else { -seconds }));
        }
        if has(&["sleep", "stop", "leave", "off"]) {
            return Some(Spoken::Sleep(Some((seconds / 60).clamp(1, 600))));
        }
    }
    None
}

/// A question about the music. There are many ways to ask one ("who sings
/// this", "what band is this"), so it goes by how it starts and the words
/// that say what it's about.
fn question(rest: &[&str]) -> Option<Spoken> {
    // Longer than this is a chat, not a question.
    if rest.len() > 9 {
        return None;
    }
    let has = |words: &[&str]| rest.iter().any(|w| words.contains(w));
    let song = has(&[
        "song", "songs", "track", "tracks", "tune", "this", "that", "it", "one",
    ]);
    let about = match *rest.first()? {
        "who" | "whos" | "whose" => {
            if has(&[
                "added",
                "queued",
                "picked",
                "chose",
                "requested",
                "asked",
                "put",
            ]) {
                Question::AskedBy
            } else if has(&[
                "sings", "sing", "sang", "singing", "singer", "artist", "band", "by", "made",
                "makes", "playing", "performs",
            ]) {
                Question::Artist
            } else {
                return None;
            }
        }
        "what" | "whats" | "which" => {
            if has(&["album", "record"]) {
                Question::Album
            } else if has(&["artist", "band", "singer"]) {
                Question::Artist
            } else if has(&["year", "ear"]) {
                Question::Year
            } else if has(&["next"])
                && (rest.len() < 3 || has(&["is", "up", "comes", "coming", "plays"]) || song)
                || has(&["coming"]) && has(&["up"])
            {
                Question::Next
            } else if has(&["was", "last", "previous"])
                && has(&["song", "track", "playing", "that", "before"])
            {
                Question::Before
            } else if has(&["name", "called", "title"]) && song
                || has(&["playing"]) && !has(&["game", "we", "they"])
                || has(&["song", "track", "tune"]) && has(&["this", "that"])
            {
                return Some(Spoken::WhatsPlaying);
            } else {
                return None;
            }
        }
        "when" if song && has(&["out", "released", "release", "made", "from"]) => Question::Year,
        "how" => match rest.get(1) {
            Some(&"old") if song => Question::Year,
            Some(&("long" | "much")) if has(&["queue", "cue"]) => Question::Queue,
            Some(&("long" | "much")) if song || has(&["left"]) => Question::Length,
            Some(&"many") if has(&["times"]) => Question::Plays,
            Some(&"many") if has(&["songs", "tracks"]) => Question::Queue,
            Some(&"often") => Question::Plays,
            _ => return None,
        },
        "have" | "did" if has(&["before"]) && has(&["heard", "hear", "played", "play"]) => {
            Question::Plays
        }
        _ => return None,
    };
    Some(Spoken::Ask(about))
}

/// "Something like Numb", "songs similar to Numb", "a radio from Numb",
/// "Numb radio": songs like that one. About this very song, it's the radio
/// from what's playing.
fn similar(rest: &[&str]) -> Option<Spoken> {
    /// What may come before what's asked for.
    const LEAD: [&str; 10] = [
        "play", "plays", "start", "put", "on", "me", "us", "a", "the", "some",
    ];
    const SONGS: [&str; 7] = [
        "something",
        "anything",
        "stuff",
        "songs",
        "music",
        "tracks",
        "more",
    ];
    let lead = rest.iter().take_while(|w| LEAD.contains(w)).count();
    let what = match &rest[lead..] {
        [songs @ .., "like"] | [songs @ .., "similar"]
            if !songs.is_empty() && songs.iter().all(|w| SONGS.contains(w)) =>
        {
            &["this"][..]
        }
        ["radio", "from" | "for" | "of" | "with" | "like", what @ ..]
        | ["radio", "based", "on", what @ ..] => what,
        // "Play Numb radio", but not "play on the radio".
        [what @ .., "radio"] if lead > 0 && !matches!(rest[lead - 1], "the" | "on") => what,
        asked => {
            let songs = asked.iter().take_while(|w| SONGS.contains(w)).count();
            match &asked[songs..] {
                _ if songs == 0 => return None,
                ["like", what @ ..] | ["similar", "to", what @ ..] => what,
                _ => return None,
            }
        }
    };
    match what {
        [] => None,
        ["this" | "that" | "it"] | ["this" | "that", "song" | "one" | "track"] => {
            Some(Spoken::Radio)
        }
        what => Some(Spoken::SomethingLike(what.join(" "))),
    }
}

/// A count, said as digits or a word: "30", "thirty", "a".
fn amount(word: &str) -> Option<u32> {
    word.parse().ok().or(match word {
        "a" | "an" | "one" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "fifteen" => Some(15),
        "twenty" => Some(20),
        "thirty" => Some(30),
        "forty" => Some(40),
        "fortyfive" => Some(45),
        "fifty" => Some(50),
        "sixty" => Some(60),
        "ninety" => Some(90),
        _ => None,
    })
}

/// Failing that, the first command word in what was said: "Loski, um,
/// skip it" skips, "Loski, set the volume to 30" sets it.
fn keyword(rest: &[&str]) -> Option<Spoken> {
    rest.iter().enumerate().find_map(|(i, word)| {
        // "Don't stop" isn't "stop".
        if i > 0 && matches!(rest[i - 1], "dont" | "not" | "never") {
            return None;
        }
        let after = &rest[i + 1..];
        let word = match *word {
            "started" => "start",
            "stopped" => "stop",
            "skipped" => "skip",
            "paused" => "pause",
            "resumed" => "resume",
            word => word,
        };
        Some(match word {
            "play" => match after {
                [] | ["it"] | ["music"] | ["the", "music"] | ["again"] => Spoken::Resume,
                song => Spoken::Play(song.join(" ")),
            },
            "pause" | "stop" | "wait" => Spoken::Pause,
            "resume" | "start" | "continue" | "unpause" => Spoken::Resume,
            "skip" | "next" => Spoken::Skip,
            "previous" | "back" => Spoken::Previous,
            "leave" | "disconnect" | "bye" | "goodbye" => Spoken::Leave,
            "louder" => Spoken::Louder,
            "quieter" | "softer" => Spoken::Quieter,
            "shuffle" => Spoken::Shuffle,
            // A like is "like this" or "I love it", not "I'd like to hear…"
            // or "what's the weather like".
            "like" | "love"
                if after.first() != Some(&"to")
                    && (i == 0 || matches!(rest[i - 1], "i" | "we" | "really" | "so")) =>
            {
                Spoken::Like
            }
            "volume" | "turn" => after.iter().find_map(|w| match *w {
                "up" => Some(Spoken::Louder),
                "down" => Some(Spoken::Quieter),
                w => number(w).map(Spoken::Volume),
            })?,
            _ => return None,
        })
    })
}

/// "50", "50%" or "fifty", up to a hundred.
fn number(word: &str) -> Option<u8> {
    let word = word.trim_end_matches('%');
    let value = word.parse::<u32>().ok().or(match word {
        "zero" => Some(0),
        "ten" => Some(10),
        "twenty" => Some(20),
        "thirty" => Some(30),
        "forty" => Some(40),
        "fifty" => Some(50),
        "sixty" => Some(60),
        "seventy" => Some(70),
        "eighty" => Some(80),
        "ninety" => Some(90),
        "hundred" => Some(100),
        _ => None,
    })?;
    Some(value.min(100) as u8)
}

/// Close enough to the bot's name for a model that's never heard it: a
/// letter off for short names, two for long ones.
fn sounds_like(word: &str, name: &str) -> bool {
    let allowed = match name.chars().count() {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    };
    edit_distance(word, name) <= allowed
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substitute = previous + usize::from(ca != cb);
            previous = row[j + 1];
            row[j + 1] = substitute.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod bench;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_commands_after_the_name() {
        let hear = |text: &str| understand(text, "Loski").and_then(Result::ok);
        assert_eq!(hear("Loski, skip."), Some(Spoken::Skip));
        assert_eq!(hear("Hey Lowski, pause the music"), Some(Spoken::Pause));
        assert_eq!(hear("Losky next song please"), Some(Spoken::Skip));
        assert_eq!(hear("Loski, can you turn it up?"), Some(Spoken::Louder));
        assert_eq!(hear("Loski volume 40%"), Some(Spoken::Volume(40)));
        assert_eq!(
            hear("Loski, set the volume to fifty."),
            Some(Spoken::Volume(50))
        );
        assert_eq!(
            hear("Loski, play The Diary of Jane."),
            Some(Spoken::Play("the diary of jane".into()))
        );
        assert_eq!(hear("Loski play"), Some(Spoken::Resume));
        assert_eq!(hear("Loski, I love this song!"), Some(Spoken::Like));
        // Not said just so.
        assert_eq!(hear("Loski, um, skip it"), Some(Spoken::Skip));
        assert_eq!(hear("Loski's, stop."), Some(Spoken::Pause));
        assert_eq!(hear("Loski, stop it now"), Some(Spoken::Pause));
        assert_eq!(hear("Loski, could you start again"), Some(Spoken::Resume));
        assert_eq!(
            hear("Loski, set the volume to 30"),
            Some(Spoken::Volume(30))
        );
        assert_eq!(hear("Loski, turn the volume down"), Some(Spoken::Quieter));
        assert_eq!(hear("Loski, I'd like to hear Numb"), None);
        assert_eq!(hear("Loski, don't stop the music"), None);
        assert_eq!(hear("Loski started."), Some(Spoken::Resume));
        assert_eq!(hear("Okay Loski, pause"), Some(Spoken::Pause));
        // Talking about the bot isn't talking to it.
        assert_eq!(hear("I told Loski to stop yesterday"), None);
        assert_eq!(understand("I think Loski played this", "Loski"), None);
        // Talk that isn't for the bot.
        assert_eq!(hear("skip this one, it's boring"), None);
        assert_eq!(hear("lots of people skip it"), None);
        assert_eq!(hear("Loski, what's the weather"), None);
        assert_eq!(hear(""), None);
    }

    #[test]
    fn says_when_it_was_meant_for_the_bot() {
        assert_eq!(
            understand("Loski, look at this.", "Loski"),
            Some(Err("look at this".into()))
        );
        assert_eq!(understand("Loski.", "Loski"), Some(Err(String::new())));
        assert_eq!(understand("look at this", "Loski"), None);
    }

    #[test]
    fn finds_the_name_after_someone_else_talking() {
        let hear = |text: &str| understand(text, "Loski").and_then(Result::ok);
        assert_eq!(
            hear("Stop it. Ok Loski, pause. Can you play the game with us tonight?"),
            Some(Spoken::Pause)
        );
        assert_eq!(
            hear("That's so easy. Loski, skip. Can you play the game?"),
            Some(Spoken::Skip)
        );
        // Said as two sentences.
        assert_eq!(hear("Loski. Next song."), Some(Spoken::Skip));
        // Still not when the name isn't how a sentence starts.
        assert_eq!(hear("Stop it. I told Loski to stop."), None);
    }

    #[test]
    fn understands_the_newer_commands() {
        let hear = |text: &str| understand(text, "Loski").and_then(Result::ok);
        assert_eq!(hear("Loski, what's playing?"), Some(Spoken::WhatsPlaying));
        assert_eq!(
            hear("Loski, what song is this?"),
            Some(Spoken::WhatsPlaying)
        );
        assert_eq!(
            hear("Loski, play Numb next."),
            Some(Spoken::PlayNext("numb".into()))
        );
        assert_eq!(
            hear("Loski, add Bohemian Rhapsody to the queue."),
            Some(Spoken::Add("bohemian rhapsody".into()))
        );
        assert_eq!(hear("Loski, play my liked songs."), Some(Spoken::Liked));
        assert_eq!(hear("Loski, play my like songs."), Some(Spoken::Liked));
        assert_eq!(
            hear("Loski, repeat the cue."),
            Some(Spoken::Repeat(RepeatWhat::Queue))
        );
        assert_eq!(
            hear("Loski, play my playlist Chill Vibes."),
            Some(Spoken::Playlist("chill vibes".into()))
        );
        assert_eq!(
            hear("Loski, play my gym playlist"),
            Some(Spoken::Playlist("gym".into()))
        );
        assert_eq!(hear("Loski, more like this."), Some(Spoken::Radio));
        assert_eq!(
            hear("Loski, repeat this song."),
            Some(Spoken::Repeat(RepeatWhat::Song))
        );
        assert_eq!(
            hear("Loski, repeat the queue."),
            Some(Spoken::Repeat(RepeatWhat::Queue))
        );
        assert_eq!(
            hear("Loski, stop repeating."),
            Some(Spoken::Repeat(RepeatWhat::Off))
        );
        assert_eq!(hear("Loski, forward 30 seconds."), Some(Spoken::Seek(30)));
        assert_eq!(hear("Loski, skip ahead a minute."), Some(Spoken::Seek(60)));
        assert_eq!(hear("Loski, go back 10 seconds."), Some(Spoken::Seek(-10)));
        assert_eq!(hear("Loski, go back."), Some(Spoken::Previous));
        assert_eq!(
            hear("Loski, sleep in 30 minutes."),
            Some(Spoken::Sleep(Some(30)))
        );
        assert_eq!(
            hear("Loski, stop in half an hour."),
            Some(Spoken::Sleep(Some(30)))
        );
        assert_eq!(
            hear("Loski, stop in an hour."),
            Some(Spoken::Sleep(Some(60)))
        );
        assert_eq!(
            hear("Loski, stop after this song."),
            Some(Spoken::Sleep(None))
        );
        assert_eq!(
            hear("Loski, cancel the sleep timer."),
            Some(Spoken::SleepOff)
        );
        assert_eq!(hear("Loski, play next."), Some(Spoken::Skip));
        // The older ones still mean what they did.
        assert_eq!(hear("Loski, stop."), Some(Spoken::Pause));
        assert_eq!(
            hear("Loski, play Numb by Linkin Park."),
            Some(Spoken::Play("numb by linkin park".into()))
        );
    }

    #[test]
    fn the_model_suits_the_computer() {
        let pick = |model: &'static Model, ms: u64| suited(model, Duration::from_millis(ms)).key;
        let [accurate, quick] = &MODELS;
        assert_eq!(pick(accurate, 290), "accurate");
        assert_eq!(pick(accurate, 2_400), "quick");
        assert_eq!(pick(quick, 1_200), "quick");
        assert_eq!(pick(quick, 140), "accurate");
        // Neither sends it back to the other.
        assert_eq!(pick(quick, 810 / 2), "quick");
        assert_eq!(pick(accurate, 299 * 2), "accurate");
    }

    #[test]
    fn understands_questions() {
        for (said, about) in [
            ("who sings this", Question::Artist),
            ("who's singing?", Question::Artist),
            ("who is this by", Question::Artist),
            ("who made this song", Question::Artist),
            ("what band is this", Question::Artist),
            ("what's the artist", Question::Artist),
            ("what album is this from?", Question::Album),
            ("which album is this on", Question::Album),
            ("what's the album", Question::Album),
            ("what year is this from", Question::Year),
            ("when did this come out", Question::Year),
            ("when was this song released", Question::Year),
            ("how old is this song", Question::Year),
            ("how long is this song", Question::Length),
            ("how much is left", Question::Length),
            ("how long is left", Question::Length),
            ("what's next", Question::Next),
            ("what's up next?", Question::Next),
            ("what song is next", Question::Next),
            ("what's coming up", Question::Next),
            ("what was that song", Question::Before),
            ("what was the last song?", Question::Before),
            ("what was playing before", Question::Before),
            ("who added this", Question::AskedBy),
            ("who picked this song", Question::AskedBy),
            ("who asked for this", Question::AskedBy),
            ("how many times have I heard this", Question::Plays),
            ("how often did we play this", Question::Plays),
            ("have I heard this before", Question::Plays),
            ("how many songs are in the queue", Question::Queue),
            ("how long is the queue", Question::Queue),
        ] {
            assert_eq!(command(said), Some(Spoken::Ask(about)), "{said}");
        }
        for said in [
            "what's this song called",
            "what's the name of this song",
            "what are you playing",
            "which song is this",
            "who is this",
        ] {
            assert_eq!(command(said), Some(Spoken::WhatsPlaying), "{said}");
        }
        // Questions about something else.
        for said in [
            "who are you",
            "what's the weather",
            "what should I do next week",
            "what game are we playing",
            "how are you",
            "how long have you been here",
            "when is dinner",
            "did you eat before",
        ] {
            assert_eq!(command(said), None, "{said}");
        }
    }

    #[test]
    fn understands_songs_like_another() {
        let like = |what: &str| Some(Spoken::SomethingLike(what.into()));
        for (said, what) in [
            ("play something like Numb", like("numb")),
            (
                "something like Numb by Linkin Park",
                like("numb by linkin park"),
            ),
            ("play some music like Queen", like("queen")),
            ("play more songs like Creep", like("creep")),
            ("play songs similar to Numb", like("numb")),
            ("start a radio from Numb", like("numb")),
            ("radio based on Numb", like("numb")),
            ("play Linkin Park radio", like("linkin park")),
            ("play something like this", Some(Spoken::Radio)),
            ("play more songs like this one", Some(Spoken::Radio)),
            ("play something similar", Some(Spoken::Radio)),
            ("start this song radio", Some(Spoken::Radio)),
            // Songs that only sound like it.
            (
                "play Something Just Like This",
                Some(Spoken::Play("something just like this".into())),
            ),
            (
                "play Like a Prayer",
                Some(Spoken::Play("like a prayer".into())),
            ),
            ("play Radio Ga Ga", Some(Spoken::Play("radio ga ga".into()))),
            (
                "play On the Radio",
                Some(Spoken::Play("on the radio".into())),
            ),
        ] {
            assert_eq!(command(said), what, "{said}");
        }
    }

    #[test]
    fn a_like_is_given_and_taken_back() {
        for said in [
            "like",
            "like this",
            "I love this song",
            "I like it",
            "heart",
        ] {
            assert_eq!(command(said), Some(Spoken::Like), "{said}");
        }
        for said in ["unlike", "unlike this song", "take back my like"] {
            assert_eq!(command(said), Some(Spoken::Unlike), "{said}");
        }
        assert_eq!(command("I don't like this"), None);
    }

    #[test]
    fn answers_to_other_names() {
        let names = vec!["Loski".to_string(), "DJ".to_string()];
        assert_eq!(understand_any("DJ, skip.", &names), Some(Ok(Spoken::Skip)));
        assert_eq!(
            understand_any("Loski, pause.", &names),
            Some(Ok(Spoken::Pause))
        );
        assert_eq!(understand_any("Skip it.", &names), None);
        let hints = prompt(&names, &["Linkin Park".to_string()]);
        assert!(hints.contains("DJ, skip.") && hints.contains("Songs by Linkin Park."));
    }

    /// Every phrase in `phrases.txt`, from its text on: what the speech
    /// model would write down, and what Loski should make of it.
    #[test]
    fn phrases() {
        let mut part = "";
        let mut wrong = Vec::new();
        let mut read = 0;
        for line in include_str!("speech/phrases.txt").lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                part = name;
                continue;
            }
            read += 1;
            let (said, expected) = match line.split_once('\t') {
                Some((said, expected)) => (said, Some(expected)),
                None => (line, None),
            };
            assert_eq!(
                expected.is_some(),
                matches!(part, "commands" | "heard"),
                "[{part}] {line}"
            );
            let got = understand(said, "Loski").and_then(Result::ok);
            let right = match (&got, expected) {
                (Some(got), Some(expected)) => bench::matches(got, expected),
                (None, None) => true,
                _ => false,
            };
            if !right {
                wrong.push(format!("{said:?}: {got:?}, not {expected:?}"));
            }
        }
        assert!(read > 120, "only {read} phrases");
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn hears_a_command_on_its_own_after_the_name() {
        assert_eq!(command("Skip this song, please."), Some(Spoken::Skip));
        assert_eq!(command("Volume 40"), Some(Spoken::Volume(40)));
        assert_eq!(command("What's the weather like?"), None);
    }

    /// The voice commands bench, by hand (a few minutes):
    /// `LOSKI_SPEECH_MODEL=data/models/ggml-base.en-q5_1.bin
    /// LOSKI_BENCH=data/voice-bench cargo test voice_bench -- --ignored
    /// --nocapture`, with clips from `scripts/voice-bench.ps1`.
    #[test]
    #[ignore]
    fn voice_bench() {
        super::bench::run();
    }

    /// A frame of a square wave this loud.
    fn tone(level: i16) -> Vec<i16> {
        (0..FRAME)
            .map(|i| if i % 2 == 0 { level } else { -level })
            .collect()
    }

    /// The `i`th frame of someone talking: syllables, loud then soft.
    fn talking(i: usize) -> Vec<i16> {
        tone(if (i / 5).is_multiple_of(2) { 3000 } else { 500 })
    }

    /// Silero, for tests: it's speech, or it isn't.
    fn yes(_: &[f32]) -> f32 {
        1.0
    }
    fn no(_: &[f32]) -> f32 {
        0.0
    }

    #[test]
    fn cuts_speech_into_commands() {
        let mut cutter = Segmenter::default();
        // A second of speech, then a pause: one command.
        for i in 0..50 {
            cutter.hear(&talking(i), yes);
            assert!(cutter.finished().is_none());
        }
        let mut heard = None;
        // Silero only looks every few frames, so the pause shows a little
        // late.
        for _ in 0..END_QUIET + LOOK_EVERY {
            cutter.hear(&tone(0), no);
            heard = heard.or(cutter.finished());
        }
        let frames = heard.map(|audio| audio.len() / FRAME).unwrap_or_default();
        assert!((50..=50 + AFTER_FRAMES).contains(&frames), "{frames}");
        // A cough is too short.
        for _ in 0..8 {
            cutter.hear(&tone(3000), yes);
        }
        for _ in 0..END_SOFT {
            cutter.silence();
            assert!(cutter.finished().is_none());
        }
        // Talking on and on isn't a command.
        for i in 0..(8 * 50) {
            cutter.hear(&talking(i), yes);
        }
        for _ in 0..END_SOFT {
            cutter.silence();
            assert!(cutter.finished().is_none());
        }
    }

    #[test]
    fn hears_a_command_over_music() {
        // A steady sound around them (music, say) and their voice on top:
        // the command ends when they stop, though the music goes on.
        let mut cutter = Segmenter::default();
        let music = || tone(900);
        for _ in 0..50 {
            cutter.hear(&music(), no);
            assert!(cutter.finished().is_none());
        }
        for i in 0..60 {
            let voice = talking(i);
            let mixed: Vec<i16> = voice.iter().zip(music()).map(|(v, m)| v / 2 + m).collect();
            cutter.hear(&mixed, yes);
            assert!(cutter.finished().is_none());
        }
        let mut heard = None;
        for _ in 0..END_QUIET + LOOK_EVERY {
            cutter.hear(&music(), no);
            heard = heard.or(cutter.finished());
        }
        assert!(heard.is_some(), "the command never ended under the music");
    }

    #[test]
    fn hears_a_command_with_someone_else_talking() {
        // Someone further from the microphone never stops talking, and all
        // of it is speech to Silero.
        let mut cutter = Segmenter::default();
        for _ in 0..(9 * 50) {
            cutter.hear(&tone(300), yes);
            assert!(cutter.finished().is_none());
        }
        for i in 0..60 {
            cutter.hear(&talking(i), yes);
            assert!(cutter.finished().is_none());
        }
        let mut heard = None;
        for _ in 0..END_SOFT + SMOOTH_FRAMES as u32 {
            cutter.hear(&tone(300), yes);
            heard = heard.or(cutter.finished());
        }
        // Most of what the other one said is left out.
        let frames = heard.map(|audio| audio.len() / FRAME).unwrap_or_default();
        assert!(
            (60..=60 + BEFORE_FRAMES + AFTER_FRAMES).contains(&frames),
            "{frames}"
        );
    }

    #[test]
    fn silero_loads_and_knows_what_isnt_speech() {
        let mut silero = Detector::new().unwrap();
        assert!(silero.speech(&[0.0; LOOK_BACK]) < 0.1);
        // A chord, held.
        let chord: Vec<f32> = (0..LOOK_BACK)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                [220.0, 277.2, 329.6]
                    .iter()
                    .map(|f| (std::f32::consts::TAU * f * t).sin() * 0.1)
                    .sum()
            })
            .collect();
        assert!(silero.speech(&chord) < SPEECH);
        // Too little to go by.
        assert_eq!(silero.speech(&[]), 0.0);
    }

    #[test]
    fn listens_again_after_a_piece_of_the_name() {
        let names = ["Loski".to_string(), "DJ".to_string()];
        for piece in ["L", "Los.", "Lask", "D"] {
            assert!(cut_short(piece, &names), "{piece}");
        }
        for whole in ["Loski", "Loski, stop.", "Hello", "", "DJ"] {
            assert!(!cut_short(whole, &names), "{whole}");
        }
    }

    #[test]
    fn hears_names_of_any_length() {
        let hear = |text: &str, name: &str| understand(text, name).and_then(Result::ok);
        assert_eq!(hear("DJ Bob, skip", "DJ Bob"), Some(Spoken::Skip));
        assert_eq!(hear("deejay bob skip", "DJ Bob"), None);
        assert_eq!(hear("Max, pause", "Max"), Some(Spoken::Pause));
        assert_eq!(hear("Mac, pause", "Max"), None);
        assert_eq!(
            hear("Bartholomew, shuffle", "Bartholomeo"),
            Some(Spoken::Shuffle)
        );
    }
}

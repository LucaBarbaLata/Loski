//! Talking back (voice commands, beta): Loski's replies, spoken in the call.
//! The most natural voice is Chatterbox, on an NVIDIA graphics card, in a
//! container of its own next to Loski (`voice/`). Anywhere else there's
//! Kokoro, on the processor, and Piper, simpler and quicker. What a voice
//! needs is downloaded the first time it's picked in /voice.
//!
//! The usual lines are made ahead and kept in ./data, so most replies come
//! at once, and the voice itself is only in memory while someone Loski
//! listens to is in its call.

mod kokoro;
mod piper;
mod wav;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc as std_mpsc,
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use tokio::{io::AsyncWriteExt, sync::oneshot};

/// Something a voice needs, downloaded once into ./data/voices and checked.
#[derive(Clone, Copy)]
pub struct File {
    /// What it's kept as.
    name: &'static str,
    url: &'static str,
    sha256: &'static str,
    kb: u32,
}

/// The one of two files made for the processor Loski runs on. None on
/// others.
const fn for_this_computer(x86_64: File, aarch64: File) -> Option<File> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(x86_64)
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(aarch64)
    } else {
        None
    }
}

/// What's in `archive` (a .tar.gz with one folder in it), unpacked as
/// `name` where programs can run. That goes with the container, so it's
/// unpacked again after an update; the archive stays in ./data.
fn unpacked(archive: &Path, name: &str) -> Result<PathBuf> {
    let place = std::env::temp_dir().join("loski-voices");
    let done = place.join(name);
    if done.is_dir() {
        return Ok(done);
    }
    // Unpacked next to it and moved, so half of it never counts.
    let partial = place.join(format!("{name}.part"));
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial)?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .args(["--strip-components=1", "-C"])
        .arg(&partial)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status();
    if !status.is_ok_and(|s| s.success()) {
        bail!("couldn't unpack {}", archive.display());
    }
    std::fs::rename(&partial, &done)?;
    Ok(done)
}

/// A voice Loski can speak with.
pub struct Voice {
    pub key: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    made_by: MadeBy,
}

enum MadeBy {
    Kokoro {
        voice: File,
        british: bool,
    },
    Piper {
        model: File,
        /// The model's settings, next to it.
        config: File,
    },
}

macro_rules! kokoro {
    ($key:literal, $label:literal, $about:literal, $id:literal, $british:literal, $sha256:literal) => {
        Voice {
            key: $key,
            label: $label,
            about: $about,
            made_by: MadeBy::Kokoro {
                voice: File {
                    name: concat!("kokoro-", $id, ".bin"),
                    url: concat!(
                        "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/voices/",
                        $id,
                        ".bin"
                    ),
                    sha256: $sha256,
                    kb: 522,
                },
                british: $british,
            },
        }
    };
}

macro_rules! piper {
    ($key:literal, $label:literal, $about:literal, $path:literal, $name:literal, $sha256:literal, $config_sha256:literal) => {
        Voice {
            key: $key,
            label: $label,
            about: $about,
            made_by: MadeBy::Piper {
                model: File {
                    name: concat!($name, ".onnx"),
                    url: concat!(
                        "https://huggingface.co/rhasspy/piper-voices/resolve/main/",
                        $path,
                        "/",
                        $name,
                        ".onnx"
                    ),
                    sha256: $sha256,
                    kb: 63_201,
                },
                config: File {
                    name: concat!($name, ".onnx.json"),
                    url: concat!(
                        "https://huggingface.co/rhasspy/piper-voices/resolve/main/",
                        $path,
                        "/",
                        $name,
                        ".onnx.json"
                    ),
                    sha256: $config_sha256,
                    kb: 5,
                },
            },
        }
    };
}

/// The voices that run on the processor, the ones to try first on top.
#[rustfmt::skip]
pub const VOICES: [Voice; 10] = [
    kokoro!("heart", "Heart", "American English, warm and soft", "af_heart", false,
        "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b"),
    kokoro!("bella", "Bella", "American English, livelier", "af_bella", false,
        "f69d836209b78eb8c66e75e3cda491e26ea838a3674257e9d4e5703cbaf55c8b"),
    kokoro!("nicole", "Nicole", "American English, almost a whisper", "af_nicole", false,
        "cd2191ab31b914ed7b318416b0e4440fdf392ddad9106a060819aa600a64f59a"),
    kokoro!("emma", "Emma", "British English", "bf_emma", true,
        "669fe0647f9dd04fcab92f1439a40eeb4c8b4ab1f82e4996fe3d918ce4a63b73"),
    kokoro!("michael", "Michael", "American English, a calm man's voice", "am_michael", false,
        "1d1f21dd8da39c30705cd4c75d039d265e9bc4a2a93ed09bc9e1b1225eb95ba1"),
    kokoro!("fenrir", "Fenrir", "American English, a deeper man's voice", "am_fenrir", false,
        "c27989f741f7ee34d273a39d8a595cc0837d35f5ced9a29b7cc162614616df43"),
    kokoro!("george", "George", "British English, a man's voice", "bm_george", true,
        "c4b235a4c1f2cd3b939fed08b899ce9385638b763f7b73a59616c4fc9bd6c9bc"),
    piper!("lessac", "Lessac", "American English, clear and bright",
        "en/en_US/lessac/medium", "en_US-lessac-medium",
        "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f",
        "efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0"),
    piper!("ryan", "Ryan", "American English, deeper",
        "en/en_US/ryan/medium", "en_US-ryan-medium",
        "abf4c274862564ed647ba0d2c47f8ee7c9b717d27bdad9219100eb310db4047a",
        "44034c056cb15681b2ad494307c7f3f2e4499d1253c700c711fa0a4607ffe78d"),
    piper!("alan", "Alan", "British English",
        "en/en_GB/alan/medium", "en_GB-alan-medium",
        "0a309668932205e762801f1efc2736cd4b0120329622adf62be09e56339d3330",
        "c0f0d124e5895c00e7c03b35dcc8287f319a6998a365b182deb5c8e752ee8c1e"),
];

/// What /voice calls the graphics-card voice.
pub const SERVER_VOICE: &str = "chatterbox";

pub fn voice(key: &str) -> Option<&'static Voice> {
    VOICES.iter().find(|v| v.key == key)
}

fn voices_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("voices")
}

impl File {
    fn path(&self, data_dir: &Path) -> PathBuf {
        voices_dir(data_dir).join(self.name)
    }

    async fn fetch(&self, http: &reqwest::Client, data_dir: &Path) -> Result<PathBuf> {
        let path = self.path(data_dir);
        if path.exists() {
            return Ok(path);
        }
        tokio::fs::create_dir_all(voices_dir(data_dir)).await?;
        let partial = voices_dir(data_dir).join(format!("{}.part", self.name));
        let mut response = http
            .get(self.url)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .context("couldn't download the voice")?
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
            bail!("the voice didn't arrive whole (its checksum is off); try again");
        }
        tokio::fs::rename(&partial, &path).await?;
        tracing::info!("Downloaded {} to {}", self.name, path.display());
        Ok(path)
    }
}

impl Voice {
    /// Whether it can run on this computer.
    pub fn available(&self) -> bool {
        match self.made_by {
            MadeBy::Kokoro { .. } => kokoro::RUNTIME.is_some(),
            MadeBy::Piper { .. } => piper::PROGRAM.is_some(),
        }
    }

    /// Kokoro's voices sound the most natural; Piper's are quicker.
    pub fn simple(&self) -> bool {
        matches!(self.made_by, MadeBy::Piper { .. })
    }

    fn needs(&self) -> Vec<File> {
        match &self.made_by {
            MadeBy::Kokoro { voice, .. } => kokoro::RUNTIME
                .into_iter()
                .chain([kokoro::MODEL, *voice])
                .collect(),
            MadeBy::Piper { model, config } => piper::PROGRAM
                .into_iter()
                .chain([*model, *config])
                .collect(),
        }
    }

    /// What picking it still downloads, in MB.
    pub fn download_mb(&self, data_dir: &Path) -> u32 {
        let kb: u32 = self
            .needs()
            .iter()
            .filter(|f| !f.path(data_dir).exists())
            .map(|f| f.kb)
            .sum();
        kb.div_ceil(1000)
    }

    /// Downloads what it needs and isn't here yet, and checks it.
    pub async fn fetch(&self, http: &reqwest::Client, data_dir: &Path) -> Result<()> {
        for file in self.needs() {
            file.fetch(http, data_dir).await?;
        }
        Ok(())
    }

    /// Loads it. It has to be here already.
    fn start(&self, data_dir: &Path) -> Result<Box<dyn Speaker>> {
        Ok(match &self.made_by {
            MadeBy::Kokoro { voice, british } => {
                let runtime = kokoro::RUNTIME.context("Kokoro can't run on this processor")?;
                Box::new(kokoro::Kokoro::start(
                    &runtime.path(data_dir),
                    &kokoro::MODEL.path(data_dir),
                    &voice.path(data_dir),
                    *british,
                )?)
            }
            MadeBy::Piper { model, .. } => {
                let program = piper::PROGRAM.context("Piper can't run on this processor")?;
                Box::new(piper::Piper::start(
                    &program.path(data_dir),
                    &model.path(data_dir),
                )?)
            }
        })
    }
}

/// A line, spoken.
#[derive(Clone)]
pub struct Speech {
    pub samples: Arc<Vec<f32>>,
    /// Samples a second.
    pub rate: u32,
}

/// A voice that's loaded, saying one line at a time.
trait Speaker: Send {
    fn say(&mut self, text: &str) -> Result<Speech>;
}

/// Lines kept in memory once said; past this many, new ones aren't kept.
const KEPT: usize = 400;
/// Lines that may wait to be said at once; more and the newest is let go.
const WAITING: usize = 2;

/// Loski's voice, and the lines it has said.
pub struct Talker {
    engine: Engine,
    said: Mutex<HashMap<String, Speech>>,
    /// Where the usual lines are kept.
    kept: PathBuf,
    waiting: AtomicUsize,
    /// It was used or woken since it last rested.
    awake: AtomicBool,
}

enum Engine {
    Here(std_mpsc::Sender<Job>),
    Server { http: reqwest::Client, url: String },
}

enum Job {
    Say(String, oneshot::Sender<Result<Speech>>),
    Wake,
    Rest,
}

impl Talker {
    /// One of `VOICES`, on this computer. It loads when it's first needed.
    pub fn here(voice: &'static Voice, data_dir: &Path) -> Result<Self> {
        let from = data_dir.to_path_buf();
        let jobs = keep_speaking(move || voice.start(&from))?;
        Ok(Self::new(Engine::Here(jobs), voice.key, data_dir))
    }

    /// The graphics-card voice.
    pub fn server(http: reqwest::Client, data_dir: &Path) -> Self {
        let url = server_url();
        Self::new(Engine::Server { http, url }, SERVER_VOICE, data_dir)
    }

    fn new(engine: Engine, key: &str, data_dir: &Path) -> Self {
        Self {
            engine,
            said: Mutex::new(HashMap::new()),
            kept: voices_dir(data_dir).join("lines").join(key),
            waiting: AtomicUsize::new(0),
            awake: AtomicBool::new(false),
        }
    }

    /// `text` spoken. None when lines are already waiting to be said (by
    /// then this one would come too late).
    pub async fn say(&self, text: &str) -> Option<Result<Speech>> {
        if let Some(speech) = self.said.lock().get(text) {
            return Some(Ok(speech.clone()));
        }
        if self.waiting.fetch_add(1, Ordering::SeqCst) >= WAITING {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        let spoken = self.speak(text).await;
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        if let Ok(speech) = &spoken {
            let mut said = self.said.lock();
            if said.len() < KEPT {
                said.insert(text.to_string(), speech.clone());
            }
        }
        Some(spoken)
    }

    /// Gets `lines` ready, so they're said at once later: the ones kept from
    /// before are read back, the others are made one at a time and kept.
    /// Returns how many were made.
    pub async fn prepare(&self, lines: &[String]) -> usize {
        let mut made = 0;
        let mut files = HashSet::new();
        let _ = tokio::fs::create_dir_all(&self.kept).await;
        for line in lines {
            let file = kept_as(line);
            let path = self.kept.join(&file);
            files.insert(file);
            let before = match tokio::fs::read(&path).await {
                Ok(bytes) => wav::read(&bytes).filter(|s| !s.samples.is_empty()),
                Err(_) => None,
            };
            if let Some(speech) = before {
                self.said.lock().insert(line.clone(), speech);
                continue;
            }
            match self.speak(line).await {
                Ok(speech) => {
                    if let Err(e) = tokio::fs::write(&path, wav::write(&speech)).await {
                        tracing::debug!("couldn't keep \"{line}\": {e}");
                    }
                    self.said.lock().insert(line.clone(), speech);
                    made += 1;
                }
                Err(e) => {
                    tracing::debug!("couldn't make \"{line}\" ahead: {e:#}");
                    return made;
                }
            }
        }
        forget_others(&self.kept, &files).await;
        made
    }

    /// Whether it's (partly) in memory.
    pub fn awake(&self) -> bool {
        self.awake.load(Ordering::Relaxed)
    }

    /// Someone who may talk to me is here: the voice loads, without waiting
    /// for it.
    pub async fn wake(&self) {
        self.awake.store(true, Ordering::Relaxed);
        match &self.engine {
            Engine::Here(jobs) => {
                let _ = jobs.send(Job::Wake);
            }
            Engine::Server { http, url } => ask(http, url, "wake").await,
        }
    }

    /// Nobody's here: the voice gives back the memory it takes, on the
    /// graphics card or off it. The next line it has to make loads it again.
    pub async fn rest(&self) {
        self.awake.store(false, Ordering::Relaxed);
        match &self.engine {
            Engine::Here(jobs) => {
                let _ = jobs.send(Job::Rest);
            }
            Engine::Server { http, url } => ask(http, url, "rest").await,
        }
    }

    async fn speak(&self, text: &str) -> Result<Speech> {
        self.awake.store(true, Ordering::Relaxed);
        match &self.engine {
            Engine::Here(jobs) => {
                let (reply, answer) = oneshot::channel();
                jobs.send(Job::Say(text.to_string(), reply))
                    .ok()
                    .context("the voice stopped")?;
                answer.await.context("the voice stopped")?
            }
            Engine::Server { http, url } => {
                let response = http
                    .post(format!("{url}/say"))
                    .json(&serde_json::json!({ "text": text }))
                    // It may have to load first, about half a minute.
                    .timeout(Duration::from_secs(90))
                    .send()
                    .await
                    .context("the graphics-card voice didn't answer")?
                    .error_for_status()
                    .context("the graphics-card voice couldn't say it")?;
                let bytes = response.bytes().await?;
                wav::read(&bytes).context("the graphics-card voice's reply couldn't be read")
            }
        }
    }
}

/// Tells the graphics-card voice to `what`. One built before it could rest
/// doesn't know how, and just stays ready.
async fn ask(http: &reqwest::Client, url: &str, what: &str) {
    let asked = http
        .post(format!("{url}/{what}"))
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    if let Err(e) = asked {
        tracing::debug!("the graphics-card voice didn't {what}: {e}");
    }
}

/// The name a line is kept under.
fn kept_as(line: &str) -> String {
    let hash = format!("{:x}", Sha256::digest(line.as_bytes()));
    format!("{}.wav", &hash[..16])
}

/// Removes the lines kept in `dir` that aren't used any more, after an
/// update or a new name.
async fn forget_others(dir: &Path, files: &HashSet<String>) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".wav") && !files.contains(&name) {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

/// A thread that says lines one after another with the voice `start` loads:
/// when there's something to say, until it's told to rest.
fn keep_speaking(
    start: impl Fn() -> Result<Box<dyn Speaker>> + Send + 'static,
) -> Result<std_mpsc::Sender<Job>> {
    let (jobs, queue) = std_mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("talk".into())
        .spawn(move || {
            let mut speaker: Option<Box<dyn Speaker>> = None;
            for job in queue {
                match job {
                    Job::Wake if speaker.is_none() => match start() {
                        Ok(loaded) => speaker = Some(loaded),
                        Err(e) => tracing::warn!("Talking back: {e:#}"),
                    },
                    Job::Wake => {}
                    Job::Rest => {
                        speaker = None;
                        crate::speech::give_back_memory();
                    }
                    Job::Say(text, reply) => {
                        let mut said = say_with(&mut speaker, &start, &text);
                        if said.is_err() {
                            // It may have stopped: one fresh start, then a
                            // second try.
                            speaker = None;
                            said = say_with(&mut speaker, &start, &text);
                        }
                        let _ = reply.send(said);
                    }
                }
            }
        })?;
    Ok(jobs)
}

fn say_with(
    speaker: &mut Option<Box<dyn Speaker>>,
    start: &impl Fn() -> Result<Box<dyn Speaker>>,
    text: &str,
) -> Result<Speech> {
    let speaker = match speaker {
        Some(speaker) => speaker,
        None => speaker.insert(start()?),
    };
    speaker.say(text)
}

/// Where the graphics-card voice is: next to Loski in Docker Compose,
/// unless VOICE_SERVER says otherwise.
fn server_url() -> String {
    std::env::var("VOICE_SERVER")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| "http://voice:8800".to_string())
        .trim_end_matches('/')
        .to_string()
}

/// Whether the graphics-card voice is there to be asked: up, with its model
/// downloaded.
pub async fn server_ready(http: &reqwest::Client) -> bool {
    http.get(format!("{}/health", server_url()))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

/// A song's title as it's said: without "(feat. …)", " - Remastered 2011"
/// and the like, which sound clumsy read out.
pub fn spoken_title(title: &str) -> &str {
    let cut = [" (", " - ", " [", " feat."]
        .iter()
        .filter_map(|marker| title.find(marker))
        .filter(|&at| at > 0)
        .min()
        .unwrap_or(title.len());
    title[..cut].trim()
}

/// For `loski selftest`: a line with every voice downloaded here, how long
/// it took to load and to say.
pub fn try_out(voice: &Voice, data_dir: &Path) -> Result<(Duration, Duration, Speech)> {
    let started = std::time::Instant::now();
    let mut speaker = voice.start(data_dir)?;
    let loaded = started.elapsed();
    let speech = speaker.say("Playing Numb, by Linkin Park.")?;
    Ok((loaded, started.elapsed() - loaded, speech))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Says as many samples as the line has letters, and stops working after
    /// "break".
    struct Fake {
        broken: bool,
    }

    impl Speaker for Fake {
        fn say(&mut self, text: &str) -> Result<Speech> {
            if self.broken || text == "never" {
                bail!("broken");
            }
            self.broken = text == "break";
            Ok(Speech {
                samples: Arc::new(vec![0.5; text.len()]),
                rate: 24_000,
            })
        }
    }

    /// A talker with the fake voice, how often it was loaded, and a folder
    /// of its own.
    fn fake(name: &str) -> (Talker, Arc<AtomicUsize>, PathBuf) {
        let loads = Arc::new(AtomicUsize::new(0));
        let count = loads.clone();
        let jobs = keep_speaking(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Fake { broken: false }) as Box<dyn Speaker>)
        })
        .unwrap();
        let dir = std::env::temp_dir().join(format!("loski-talk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Talker::new(Engine::Here(jobs), "fake", &dir), loads, dir)
    }

    #[tokio::test]
    async fn loads_when_needed_and_rests() {
        let (talker, loads, _) = fake("rests");
        assert!(!talker.awake());
        assert_eq!(talker.say("Hi").await.unwrap().unwrap().samples.len(), 2);
        assert!(talker.awake());
        talker.say("Hello").await.unwrap().unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        talker.rest().await;
        assert!(!talker.awake());
        // Said before: no need to load.
        talker.say("Hi").await.unwrap().unwrap();
        assert!(!talker.awake());
        talker.wake().await;
        talker.say("Something new").await.unwrap().unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn starts_again_when_it_stops_working() {
        let (talker, loads, _) = fake("stops");
        talker.say("break").await.unwrap().unwrap();
        assert!(talker.say("Still here").await.unwrap().is_ok());
        assert_eq!(loads.load(Ordering::SeqCst), 2);
        // Tried twice, then the reply stays in the chat.
        assert!(talker.say("never").await.unwrap().is_err());
    }

    #[tokio::test]
    async fn keeps_the_usual_lines() {
        let (talker, _, dir) = fake("keeps");
        let lines = ["Skipping!".to_string(), "Hi! It's Loski.".to_string()];
        assert_eq!(talker.prepare(&lines).await, 2);

        // After a restart they're read back, without loading the voice; a
        // damaged one is made again, and one that isn't used any more goes.
        let kept = dir.join("voices").join("lines").join("fake");
        let (again, loads, _) = fake("elsewhere");
        let again = Talker {
            kept: kept.clone(),
            ..again
        };
        assert_eq!(again.prepare(&lines).await, 0);
        assert_eq!(loads.load(Ordering::SeqCst), 0);
        assert!(!again.awake());
        assert_eq!(
            again.say("Skipping!").await.unwrap().unwrap().samples.len(),
            9
        );
        std::fs::write(kept.join(kept_as(&lines[0])), b"RIFF").unwrap();
        assert_eq!(again.prepare(&lines[..1]).await, 1);
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Downloads the voices named in LOSKI_VOICES (all of them without it)
    /// into LOSKI_VOICE_DATA, and has each say something into its `samples`
    /// folder.
    #[tokio::test]
    #[ignore = "downloads up to 400 MB"]
    async fn voices_speak() {
        let data_dir = PathBuf::from(std::env::var("LOSKI_VOICE_DATA").unwrap());
        let only = std::env::var("LOSKI_VOICES").unwrap_or_default();
        let samples = data_dir.join("samples");
        std::fs::create_dir_all(&samples).unwrap();
        let http = reqwest::Client::new();
        let memory_mb = || {
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            let line = status.lines().find(|l| l.starts_with("VmRSS"));
            line.and_then(|l| l.split_whitespace().nth(1)?.parse::<u32>().ok())
                .map_or(0, |kb| kb / 1024)
        };
        println!("{} MB of memory before", memory_mb());
        for voice in &VOICES {
            if !only.is_empty() && !only.split(',').any(|k| k == voice.key) {
                continue;
            }
            let mb = voice.download_mb(&data_dir);
            voice.fetch(&http, &data_dir).await.unwrap();
            assert_eq!(voice.download_mb(&data_dir), 0);
            let (loaded, said, speech) = try_out(voice, &data_dir).unwrap();
            let secs = speech.samples.len() as f32 / speech.rate as f32;
            let loudest = speech.samples.iter().fold(0f32, |a, s| a.max(s.abs()));
            println!(
                "{}: {mb} MB, loaded in {} ms, {secs:.1} s said in {} ms, loudest {loudest:.2}",
                voice.label,
                loaded.as_millis(),
                said.as_millis()
            );
            // Awake, then resting.
            let mut speaker = voice.start(&data_dir).unwrap();
            speaker.say("Volume at fifty.").unwrap();
            let awake = memory_mb();
            drop(speaker);
            crate::speech::give_back_memory();
            println!("  {awake} MB of memory awake, {} MB resting", memory_mb());
            assert!((1.0..5.0).contains(&secs));
            assert!((0.05..=1.0).contains(&loudest));
            std::fs::write(
                samples.join(format!("{}.wav", voice.key)),
                wav::write(&speech),
            )
            .unwrap();
        }
    }

    #[test]
    fn finds_the_voice_server() {
        // Next to Loski in Docker Compose, unless told otherwise.
        if std::env::var_os("VOICE_SERVER").is_none() {
            assert_eq!(server_url(), "http://voice:8800");
        }
    }

    #[test]
    fn says_titles_without_the_extras() {
        assert_eq!(spoken_title("Numb"), "Numb");
        assert_eq!(
            spoken_title("Bohemian Rhapsody - Remastered 2011"),
            "Bohemian Rhapsody"
        );
        assert_eq!(spoken_title("Señorita (feat. Someone)"), "Señorita");
        assert_eq!(
            spoken_title("(What's The Story) Morning Glory?"),
            "(What's The Story) Morning Glory?"
        );
    }

    #[test]
    fn voices_are_known_by_key() {
        assert!(VOICES.iter().all(|v| voice(v.key).is_some()));
        assert!(voice("nobody").is_none());
        let nowhere = Path::new("/nowhere");
        assert_eq!(voice("heart").unwrap().download_mb(nowhere), 105);
        assert!((89..=90).contains(&voice("lessac").unwrap().download_mb(nowhere)));
        for v in &VOICES {
            for file in v.needs() {
                assert_eq!(file.sha256.len(), 64, "{}", file.name);
                assert!(file.url.starts_with("https://"));
            }
        }
    }
}

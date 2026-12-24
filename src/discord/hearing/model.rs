//! The speech model: which one suits this computer, and keeping it in
//! memory only while someone I listen to is in my call.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;

use super::answer::use_talker;
use crate::{
    discord::{App, friends, voice},
    speech::{self, Recognizer},
    store::Prefs,
    talk::{self, Talker},
};

/// The speech model to use: the one picked in /voice, or else the one that
/// suited this computer when it was tried.
pub(super) fn picked(prefs: &Prefs) -> &'static speech::Model {
    speech::model(prefs.voice_model.as_deref().or(prefs.voice_auto.as_deref()))
}

/// The speech model, loaded and tried.
pub(super) struct Loaded {
    pub(super) recognizer: Recognizer,
    pub(super) model: &'static speech::Model,
    /// How long its try took.
    pub(super) tried: Duration,
}

/// Loads `model`, downloading it first if it isn't here and that's fine.
async fn start(app: &App, model: &'static speech::Model, download: bool) -> Result<Loaded> {
    let path = if download {
        model.fetch(&app.web, &app.cfg.data_dir).await?
    } else {
        model.path(&app.cfg.data_dir)
    };
    let (recognizer, tried) =
        tokio::task::spawn_blocking(move || Recognizer::start(&path)).await??;
    Ok(Loaded {
        recognizer,
        model,
        tried,
    })
}

/// Loads the speech model picked. When that's left to me, how long its try
/// takes says whether another suits this computer better.
pub(super) async fn load_picked(app: &App, download: bool) -> Result<Loaded> {
    let prefs = app.prefs();
    let mut loaded = start(app, picked(&prefs), download).await?;
    if prefs.voice_model.is_some() {
        return Ok(loaded);
    }
    let better = speech::suited(loaded.model, loaded.tried);
    if better.key != loaded.model.key && (download || better.path(&app.cfg.data_dir).exists()) {
        tracing::info!(
            "Voice commands: the {} speech model took {} ms to try, so I'm using {}",
            loaded.model.label,
            loaded.tried.as_millis(),
            better.label
        );
        match start(app, better, download).await {
            Ok(other) => loaded = other,
            Err(e) => tracing::warn!("Voice commands: couldn't load {}: {e:#}", better.label),
        }
    }
    if prefs.voice_auto.as_deref() != Some(loaded.model.key) {
        app.update_prefs(|p| p.voice_auto = Some(loaded.model.key.to_string()));
    }
    Ok(loaded)
}

/// The speech model, loaded first when it's out of memory. None when voice
/// commands are off, or it can't be loaded: they're off then until the next
/// start.
pub(super) async fn ready(app: &App) -> Option<Arc<Recognizer>> {
    if let Some(recognizer) = app.ears.recognizer() {
        return Some(recognizer);
    }
    let _alone = app.ears.loading.lock().await;
    if !app.ears.listening() {
        return None;
    }
    if let Some(recognizer) = app.ears.recognizer() {
        return Some(recognizer);
    }
    match load_picked(app, false).await {
        Ok(loaded) if app.ears.listening() => {
            tracing::info!(
                "Voice commands: the {} speech model is in memory ({} ms to try)",
                loaded.model.label,
                loaded.tried.as_millis()
            );
            app.ears.use_recognizer(loaded.recognizer, loaded.tried);
            app.ears.recognizer()
        }
        // Turned off in the meantime.
        Ok(_) => None,
        Err(e) => {
            tracing::warn!("Voice commands are off: {e:#}");
            app.ears.turn(false);
            voice::hearing_changed(app).await;
            None
        }
    }
}

/// Whether someone who said yes to voice commands is in my call.
pub(super) fn someone_to_hear(app: &App) -> bool {
    app.ears.listening() && {
        let people = app.ears.people.lock().clone();
        friends::listeners(app)
            .iter()
            .any(|l| people.contains(&l.id))
    }
}

/// How long the speech model and my voice stay in memory with nobody to
/// listen to, for people who leave the call and come right back.
const REST_AFTER: Duration = Duration::from_secs(120);

/// Keeps the speech model and the voice I answer in in memory only while
/// someone who said yes is in my call. The speech model takes over 100 MB,
/// the voice up to 400 MB, or half a graphics card.
pub async fn keep_ready(app: Arc<App>) {
    let mut alone_since: Option<Instant> = None;
    loop {
        let wait = alone_since.map_or(REST_AFTER, |since| {
            REST_AFTER.saturating_sub(since.elapsed())
        });
        tokio::select! {
            () = app.ears.changed.notified() => {}
            () = tokio::time::sleep(wait) => {}
        }
        let someone = someone_to_hear(&app);
        let talker = app.ears.talker();
        let talking = talker.as_ref().is_some_and(|t| t.awake());
        if someone {
            alone_since = None;
            ready(&app).await;
            if let Some(talker) = talker.filter(|_| !talking) {
                talker.wake().await;
            }
        } else if app.ears.recognizer.lock().is_none() && !talking {
            alone_since = None;
        } else if alone_since
            .get_or_insert_with(Instant::now)
            .elapsed()
            .ge(&REST_AFTER)
        {
            alone_since = None;
            if app.ears.recognizer.lock().take().is_some() {
                tracing::info!("Voice commands: nobody to listen to, so the speech model rests");
            }
            if let Some(talker) = talker.filter(|_| talking) {
                talker.rest().await;
                tracing::info!("Talking back: nobody to talk to, so my voice rests");
            }
            // It's given back a moment later, on the model's own thread.
            tokio::time::sleep(Duration::from_secs(1)).await;
            tokio::task::spawn_blocking(speech::give_back_memory);
        }
    }
}

/// Voice commands and talking back, when they were on before a restart.
pub async fn wake(app: Arc<App>) {
    if !app.prefs().voice || !speech::cpu_supported() {
        return;
    }
    let model = picked(&app.prefs());
    if !model.path(&app.cfg.data_dir).exists() {
        return;
    }
    app.ears.turn(true);
    tracing::info!(
        "Voice commands (beta) are on, with the {} speech model, once there's someone to listen to",
        model.label
    );
    voice::hearing_changed(&app).await;
    let prefs = app.prefs();
    let Some(voice) = prefs.talk_voice.as_deref().and_then(talk::voice) else {
        return;
    };
    if !prefs.talk || !voice.available() {
        return;
    }
    let talker = match voice.fetch(&app.web, &app.cfg.data_dir).await {
        Ok(()) => Talker::here(voice, &app.cfg.data_dir),
        Err(e) => Err(e),
    };
    match talker {
        Ok(talker) => {
            use_talker(&app, talker);
            tracing::info!("Talking back (beta) is on, as {}", voice.label);
        }
        Err(e) => tracing::warn!("Talking back is off: {e:#}"),
    }
}

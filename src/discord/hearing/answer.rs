//! Talking back: the voice I answer in, ready while there's someone to
//! answer, and saying a line in the call.

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use super::model::someone_to_hear;
use crate::{
    discord::App,
    personality,
    talk::{self, Talker},
};

/// Keeps an eye on the graphics-card voice: it comes and goes with its
/// container, and downloads its model the first time. When it's picked for
/// talking back, it's put to use as soon as it's there. Asking also tells it
/// I'm still here: without a word from me it rests by itself.
pub async fn keep_talking(app: Arc<App>) {
    loop {
        let up = talk::server_ready(&app.web).await;
        if up != app.ears.server_up.swap(up, Ordering::Relaxed) {
            if up {
                tracing::info!("The graphics-card voice is ready");
            } else {
                tracing::info!("The graphics-card voice went away");
            }
        }
        let prefs = app.prefs();
        if up
            && prefs.talk
            && prefs.talk_voice.as_deref() == Some(talk::SERVER_VOICE)
            && app.ears.talker().is_none()
        {
            use_talker(&app, Talker::server(app.web.clone(), &app.cfg.data_dir));
            tracing::info!("Talking back (beta) is on, with the graphics-card voice");
        }
        tokio::time::sleep(Duration::from_secs(if up { 60 } else { 15 })).await;
    }
}

/// Talking back with `talker` from now on, the usual lines made ahead in
/// the background so they're said at once.
pub(super) fn use_talker(app: &Arc<App>, talker: Talker) {
    let talker = Arc::new(talker);
    let before = app.ears.talker.lock().replace(talker.clone());
    let lines = personality::spoken_lines(&app.name());
    let app = app.clone();
    tokio::spawn(async move {
        if let Some(before) = before.filter(|b| b.awake()) {
            before.rest().await;
        }
        let started = Instant::now();
        let made = talker.prepare(&lines).await;
        if made > 0 {
            tracing::info!(
                "Talking back: {made} lines made ahead, in {:.0} s",
                started.elapsed().as_secs_f32()
            );
        }
        // The graphics-card voice may still be loaded from before a restart,
        // so it's told either way.
        if someone_to_hear(&app) {
            talker.wake().await;
        } else {
            talker.rest().await;
        }
    });
}

/// A reply that took longer than this isn't said any more, only written: a
/// voice that was resting has to load first.
const TOO_LATE: Duration = Duration::from_secs(8);

/// Says `line` in the call when talking back is on, and how long that takes.
pub(super) async fn speak(app: &App, line: &str) -> Option<Duration> {
    let talker = app.ears.talker()?;
    let core = app.core.get()?;
    let asked = Instant::now();
    match talker.say(line).await? {
        Ok(_) if asked.elapsed() > TOO_LATE => {
            tracing::info!(
                "Talking back: my voice took {:.0} s, too late to say it",
                asked.elapsed().as_secs_f32()
            );
            None
        }
        Ok(speech) => Some(core.engine.say(&speech.samples, speech.rate)),
        Err(e) => {
            tracing::warn!("Talking back: {e:#}");
            None
        }
    }
}

/// Says `line` without holding up what I hear next.
pub(super) fn speak_soon(app: &Arc<App>, line: String) {
    let app = app.clone();
    tokio::spawn(async move {
        speak(&app, &line).await;
    });
}

//! What's chosen on the /voice card: on or off, who I listen to, the speech
//! model, the voice I answer in, and my other names.

use std::sync::atomic::Ordering;

use anyhow::Result;

use super::{
    VoiceCmd,
    answer::{speak_soon, use_talker},
    card::{AUTOMATIC, VoiceView, voice_card},
    model::{Loaded, load_picked},
};
use crate::{
    discord::{cards, interact::Ix, oops, voice},
    personality, speech,
    talk::{self, Talker},
};

pub async fn voice_cmd(ix: &Ix, _: VoiceCmd) -> Result<()> {
    let view = VoiceView::read(&ix.app, ix);
    ix.reply_private(vec![voice_card(&ix.app.icons, &view)])
        .await
}

/// A button on the /voice card; `key` is what follows `loski:voice:`.
pub async fn change(ix: &Ix, key: &str, value: Option<&str>) -> Result<()> {
    let app = &ix.app;
    let me = ix.user_id.map_or(0, |u| u.get());
    match key {
        "me" | "notme" => {
            app.update_prefs(|p| {
                p.voice_people.retain(|&id| id != me);
                if key == "me" {
                    p.voice_people.push(me);
                }
            });
            app.ears.set_people(&app.prefs().voice_people);
            // The mic by their name on the panel.
            app.ui.mark_dirty();
        }
        "on" if ix.is_owner() => return load(ix, true).await,
        "model" if ix.is_owner() => {
            app.update_prefs(|p| {
                p.voice_model = value
                    .filter(|&key| key != AUTOMATIC)
                    .map(|key| speech::model(Some(key)).key.to_string());
                // Automatic again means trying again.
                p.voice_auto = None;
            });
            if app.ears.listening() {
                return load(ix, false).await;
            }
        }
        "talk" if ix.is_owner() && value == Some(talk::SERVER_VOICE) => {
            return turn_on_server_talk(ix).await;
        }
        "talk" if ix.is_owner() => match value.and_then(talk::voice) {
            Some(voice) => return turn_on_talk(ix, voice).await,
            None => {
                app.update_prefs(|p| p.talk = false);
                let before = app.ears.talker.lock().take();
                if let Some(before) = before {
                    before.rest().await;
                }
                tracing::info!("Talking back (beta) is off");
            }
        },
        "off" if ix.is_owner() => {
            app.update_prefs(|p| p.voice = false);
            app.ears.turn(false);
            voice::hearing_changed(app).await;
            app.ui.mark_dirty();
            tracing::info!("Voice commands (beta) are off");
        }
        "close" => {
            ix.ack().await?;
            ix.delete_reply().await;
            return Ok(());
        }
        "names" if ix.is_owner() => {
            let current = app.prefs().voice_names.join(", ");
            return ix
                .modal(
                    "loski:m:voicenames",
                    "Names I answer to",
                    vec![cards::text_field(
                        "names",
                        "Other names",
                        Some("Besides my own name, comma-separated. \"none\" for none."),
                        "DJ, Lowski",
                        (!current.is_empty()).then_some(current),
                        120,
                    )],
                )
                .await;
        }
        "refresh" => {}
        _ => return ix.refuse().await,
    }
    ix.update_message(vec![voice_card(&app.icons, &VoiceView::read(app, ix))])
        .await
}

/// The other names form came back: up to five names, each a word or two.
pub async fn set_names(ix: &Ix, input: &str) -> Result<()> {
    let app = &ix.app;
    let mut names: Vec<String> = Vec::new();
    for name in input.split([',', ';', '\n']).map(str::trim) {
        let fits = name.chars().any(char::is_alphanumeric) && name.chars().count() <= 32;
        let new = !names.iter().any(|n| n.eq_ignore_ascii_case(name));
        if fits && new && !name.eq_ignore_ascii_case("none") && names.len() < 5 {
            names.push(name.to_string());
        }
    }
    app.update_prefs(|p| p.voice_names = names);
    ix.update_message(vec![voice_card(&app.icons, &VoiceView::read(app, ix))])
        .await
}

/// Downloads the voice if needed, tries it, and says hello in the call.
async fn turn_on_talk(ix: &Ix, voice: &'static talk::Voice) -> Result<()> {
    let app = &ix.app;
    let data_dir = &app.cfg.data_dir;
    let busy = {
        let mut getting = app.ears.getting_voice.lock();
        let busy = getting.is_some();
        getting.get_or_insert_with(|| voice.download_mb(data_dir));
        busy
    };
    if busy {
        return ix.ack().await;
    }
    ix.update_message(vec![voice_card(&app.icons, &VoiceView::read(app, ix))])
        .await?;
    let started = async {
        voice.fetch(&app.web, data_dir).await?;
        let talker = Talker::here(voice, data_dir)?;
        if let Some(hello) = talker.say(&personality::say_hello(&app.name())).await {
            hello?;
        }
        anyhow::Ok(talker)
    }
    .await;
    *app.ears.getting_voice.lock() = None;
    let result = match started {
        Ok(talker) => {
            app.update_prefs(|p| {
                p.talk = true;
                p.talk_voice = Some(voice.key.to_string());
            });
            use_talker(app, talker);
            tracing::info!("Talking back (beta) is on, as {}", voice.label);
            if app.voice.channel().is_some() {
                speak_soon(app, personality::say_hello(&app.name()));
            }
            Ok(())
        }
        Err(e) => {
            tracing::warn!("Couldn't turn talking back on: {e:#}");
            Err(oops(format!("I couldn't turn talking back on: {e}")))
        }
    };
    let card = voice_card(&app.icons, &VoiceView::read(app, ix));
    ix.edit(vec![card]).await?;
    result
}

/// Talking back with the graphics-card voice, if it's up, and hello in the
/// call.
async fn turn_on_server_talk(ix: &Ix) -> Result<()> {
    let app = &ix.app;
    let data_dir = &app.cfg.data_dir;
    if !talk::server_ready(&app.web).await {
        return Err(oops(
            "The graphics-card voice isn't running. It needs `COMPOSE_PROFILES=gpu-voice` in .env and `loski build`, then a few minutes to download its model; see INSTALLATION.md.",
        ));
    }
    app.ears.server_up.store(true, Ordering::Relaxed);
    app.update_prefs(|p| {
        p.talk = true;
        p.talk_voice = Some(talk::SERVER_VOICE.to_string());
    });
    use_talker(app, Talker::server(app.web.clone(), data_dir));
    tracing::info!("Talking back (beta) is on, with the graphics-card voice");
    if app.voice.channel().is_some() {
        speak_soon(app, personality::say_hello(&app.name()));
    }
    ix.update_message(vec![voice_card(&app.icons, &VoiceView::read(app, ix))])
        .await
}

/// Downloads the speech model picked if needed and loads it. Turning voice
/// commands on, you're the first person I listen to; otherwise another
/// model takes over from the one listening.
async fn load(ix: &Ix, turning_on: bool) -> Result<()> {
    let app = &ix.app;
    if app.ears.busy.swap(true, Ordering::Relaxed) {
        return ix.ack().await;
    }
    ix.update_message(vec![voice_card(&app.icons, &VoiceView::read(app, ix))])
        .await?;
    let loaded = {
        let _alone = app.ears.loading.lock().await;
        load_picked(app, true).await
    };
    app.ears.busy.store(false, Ordering::Relaxed);
    let result = match loaded {
        Ok(Loaded {
            recognizer,
            model,
            tried,
        }) => {
            if turning_on {
                let owner = app.owner_id().get();
                app.update_prefs(|p| {
                    p.voice = true;
                    if !p.voice_people.contains(&owner) {
                        p.voice_people.push(owner);
                    }
                });
                app.ears.set_people(&app.prefs().voice_people);
            }
            app.ears.use_recognizer(recognizer, tried);
            app.ears.turn(true);
            if turning_on {
                voice::hearing_changed(app).await;
            }
            app.ui.mark_dirty();
            tracing::info!(
                "Voice commands (beta) are on, with the {} speech model ({} ms to try)",
                model.label,
                tried.as_millis()
            );
            Ok(())
        }
        Err(e) => {
            tracing::warn!("Couldn't load the speech model: {e:#}");
            Err(oops(format!("I couldn't load the speech model: {e}")))
        }
    };
    let card = voice_card(&app.icons, &VoiceView::read(app, ix));
    ix.edit(vec![card]).await?;
    result
}

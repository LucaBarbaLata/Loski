//! From speech to a command: what was said, whether it was to me, and the
//! wait for the rest after just my name.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::sync::mpsc;

use super::{Note, act::act, answer::speak_soon, call::Utterance, model::ready};
use crate::{
    discord::{
        App, LONG_SECS, SHORT_SECS,
        cards::{self, Btn},
        friends,
        icons::Icon,
    },
    personality,
    speech::{self, Bit, RATE},
    spotify::auth::now_unix,
    util::{escape_md, truncate},
};

/// The names I answer to: my own first, then any others picked in /voice.
pub(super) fn names(app: &App) -> Vec<String> {
    let mut names = vec![app.name()];
    names.extend(app.prefs().voice_names);
    names
}

/// How often the artists you play most are counted again.
const ARTISTS_EVERY: Duration = Duration::from_secs(600);
/// Artists named in the hints: enough for the ones you play most.
const HINT_ARTISTS: usize = 12;

/// Hints for the speech model: my names, and with `artists`, the artists
/// you play most, so "Linkin Park" comes out the way Spotify spells it.
/// Artists are only hinted at for a second listen to a song asked for: on
/// the bench they cost short commands ("Loski, stop") more than they gave.
fn hints(app: &App, artists: bool) -> String {
    let names = names(app);
    if !artists {
        return speech::prompt(&names, &[]);
    }
    if let Some((at, artists)) = app.ears.artists.lock().as_ref()
        && at.elapsed() < ARTISTS_EVERY
    {
        return speech::prompt(&names, artists);
    }
    let mut plays: HashMap<String, usize> = HashMap::new();
    for entry in app.store.recent_history(500) {
        if let Some(artist) = entry.artist_list.into_iter().next() {
            *plays.entry(artist).or_default() += 1;
        }
    }
    let mut artists: Vec<(String, usize)> = plays.into_iter().collect();
    artists.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let artists: Vec<String> = artists
        .into_iter()
        .take(HINT_ARTISTS)
        .map(|(artist, _)| artist)
        .collect();
    let hints = speech::prompt(&names, &artists);
    *app.ears.artists.lock() = Some((Instant::now(), artists));
    hints
}

/// How long after someone says just my name the next thing they say counts
/// as a command, without the name.
const FOLLOW_UP: Duration = Duration::from_secs(6);
/// A song asked for gets a second listen (see `run`) only when the first
/// was quicker than this: on a slow computer it would double the wait.
const SECOND_LISTEN_UNDER: Duration = Duration::from_secs(1);

/// Turns what people said into text, and acts on what's for me.
pub async fn run(app: Arc<App>, mut heard: mpsc::Receiver<Utterance>) {
    // Who said just my name, and when: the next thing they say is for me.
    let mut called: HashMap<u64, Instant> = HashMap::new();
    while let Some(Utterance { user, audio }) = heard.recv().await {
        let Some(recognizer) = ready(&app).await else {
            continue;
        };
        let names = names(&app);
        let name = names[0].clone();
        let seconds = audio.len() as f32 / RATE as f32;
        let samples: Vec<f32> = audio.iter().map(|&s| f32::from(s) / 32768.0).collect();
        let listen = |prompt: String, wide: bool| {
            recognizer.hear(Bit {
                samples: samples.clone(),
                prompt,
                wide,
            })
        };
        let mut heard = match listen(hints(&app, false), false).await {
            Some(Ok(heard)) => heard,
            Some(Err(e)) => {
                tracing::warn!("Voice commands: {e:#}");
                continue;
            }
            None => {
                tracing::debug!("Voice commands: too much at once, let a bit go");
                continue;
            }
        };
        app.ears.timed(heard.took);
        // A piece of my name and nothing more: there was a command after it.
        if speech::cut_short(&heard.text, &names)
            && let Some(Ok(again)) = listen(hints(&app, false), true).await
        {
            heard = speech::Heard {
                took: heard.took + again.took,
                ..again
            };
        }
        let who = friends::listeners(&app)
            .into_iter()
            .find(|l| l.id == user)
            .map(|l| l.name)
            .or_else(|| app.room.name_of(user))
            .unwrap_or_else(|| "Someone".to_string());
        let mut meaning = speech::understand_any(&heard.text, &names);
        // A song or playlist asked for: a second listen, knowing your
        // artists, so their names are spelled the way Spotify has them.
        if let Some(Ok(asked)) = &meaning
            && asked.names_something()
            && heard.took < SECOND_LISTEN_UNDER
            && let Some(Ok(again)) = listen(hints(&app, true), false).await
            && let Some(Ok(better)) = speech::understand_any(&again.text, &names)
            && better.names_something()
        {
            meaning = Some(Ok(better));
            heard = speech::Heard {
                took: heard.took + again.took,
                ..again
            };
        }
        let following_up = called
            .remove(&user)
            .is_some_and(|at| at.elapsed() <= FOLLOW_UP + Duration::from_secs_f32(seconds));
        if following_up && meaning.is_none() {
            meaning = Some(speech::command(&heard.text).ok_or_else(|| heard.text.clone()));
        }
        // Humming or a cough written down as my name comes out unsure: only
        // what was clearly said to me gets an answer.
        let unsure = !speech::sure_enough(&meaning, heard.confidence);
        if unsure {
            meaning = None;
        }
        if meaning.is_some()
            && let Some(talker) = app.ears.talker()
        {
            // By the time there's something to answer, my voice is ready.
            tokio::spawn(async move { talker.wake().await });
        }
        let sure = heard.confidence;
        // While this is a beta: what was said to me, how quickly I got it,
        // and what it meant. Other talk isn't written down.
        let took = heard.took.as_millis();
        match &meaning {
            None if unsure => tracing::info!(
                "Voice (beta): {who}, {seconds:.1} s, {took} ms, sure {sure:.2} → too unsure to answer"
            ),
            None => tracing::info!("Voice (beta): {who}, {seconds:.1} s, {took} ms → not for me"),
            Some(result) => tracing::info!(
                "Voice (beta): {who}, {seconds:.1} s, {took} ms, sure {sure:.2}: \"{}\" → {}",
                heard.text,
                match result {
                    Ok(command) => format!("{command:?}"),
                    Err(rest) if rest.is_empty() => "just my name".to_string(),
                    Err(_) => "not a command I know".to_string(),
                }
            ),
        }
        let for_me = meaning.is_some();
        // A song played from what was heard can be swapped for another.
        let mut pick = None;
        let (outcome, said) = match meaning {
            None => ("not for me".to_string(), None),
            Some(Ok(command)) => match act(&app, user, &who, command).await {
                Ok(reply) => {
                    let said = format!(
                        "{} **{}**: {}",
                        app.icons.md(Icon::Music),
                        escape_md(&who),
                        reply.chat
                    );
                    if let Some(line) = reply.say {
                        speak_soon(&app, line);
                    }
                    pick = reply.pick;
                    (reply.chat, Some(said))
                }
                Err(e) => {
                    let said = format!(
                        "{} **{}**: {e}",
                        app.icons.md(Icon::Problem),
                        escape_md(&who)
                    );
                    speak_soon(&app, personality::say_failed(&e.to_string()).to_string());
                    (e.to_string(), Some(said))
                }
            },
            // Just my name: I'm listening for the rest.
            Some(Err(rest)) if rest.is_empty() && !following_up => {
                called.insert(user, Instant::now());
                speak_soon(&app, personality::say_yes().to_string());
                let said = format!(
                    "{} **{}**: yes? Say what you'd like: skip, pause, play a song…",
                    app.icons.md(Icon::Info),
                    escape_md(&who),
                );
                ("listening for the rest".to_string(), Some(said))
            }
            // Talking about me at length ("Loski is honestly the best bot"):
            // nothing to answer, though it's in "Last heard".
            Some(Err(rest)) if rest.split_whitespace().count() > 4 => {
                ("talking about me".to_string(), None)
            }
            // Said to me, but not something I know: say what I heard, so
            // it's clear what to say instead.
            Some(Err(rest)) => {
                let heard = if rest.is_empty() {
                    "my name".to_string()
                } else {
                    format!("\"{}\"", escape_md(&truncate(&rest, 80)))
                };
                let said = format!(
                    "{} **{}**: I heard {heard}, but that's not a command I know. Try \"{name}, pause\", \"{name}, skip\" or \"{name}, play\" and a song.",
                    app.icons.md(Icon::Info),
                    escape_md(&who),
                    name = escape_md(&name),
                );
                speak_soon(&app, personality::say_missed().to_string());
                ("not a command I know".to_string(), Some(said))
            }
        };
        app.ears.note(Note {
            at: now_unix(),
            user,
            who: who.clone(),
            text: heard.text.clone(),
            outcome,
            took_ms: took as u64,
            for_me,
        });
        let Some(said) = said else {
            continue;
        };
        let mut parts = vec![cards::text(said)];
        if let Some(query) = &pick {
            let query: String = query.chars().take(80).collect();
            parts.push(cards::row(vec![
                Btn::icon(&format!("loski:vpick:{query}"), Icon::Search)
                    .with_label("Not this one?")
                    .build(&app.icons),
            ]));
        }
        // With a button on it, it stays long enough to be pressed.
        let secs = if pick.is_some() {
            LONG_SECS
        } else {
            SHORT_SECS
        };
        if let Some(home) = app.ui.home() {
            app.announce(home, cards::card(None, parts), secs).await;
        }
    }
}

//! Doing what was asked, by the same rules as the buttons.

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use twilight_model::id::Id;

use super::answer::speak;
use crate::{
    discord::{
        App, Core,
        answers::{self, spoken_song},
        commands::{self, Placement},
        friends::{self, Access},
        interact::Ix,
        library, oops, requests, voice,
    },
    engine::Repeat,
    personality,
    speech::{RepeatWhat, Spoken},
    spotify::auth::now_unix,
    util::escape_md,
};

/// What someone in the call may do, as with buttons.
fn access_of(app: &App, user: u64) -> Access {
    if user == app.owner_id().get() {
        return Access::Owner;
    }
    let prefs = app.prefs();
    let roles = match (app.voice.guild(), Id::new_checked(user)) {
        (Some(guild), Some(id)) => app
            .cache
            .member(guild, id)
            .map(|m| m.roles().to_vec())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    if friends::is_co_dj(&prefs, user, &roles) {
        friends::co_dj_access(&prefs)
    } else {
        Access::Listener
    }
}

/// What came of a command: a line for the chat, one to say out loud when
/// talking back is on (`None` once it's been said), and for a song picked
/// from what was heard, what was searched for.
pub(super) struct Reply {
    pub(super) chat: String,
    pub(super) say: Option<String>,
    pub(super) pick: Option<String>,
}

impl Reply {
    fn new(chat: impl Into<String>, say: impl Into<String>) -> Self {
        Self {
            chat: chat.into(),
            say: Some(say.into()),
            pick: None,
        }
    }
}

/// The call I'm in, for anything that queues songs.
fn in_call(app: &App) -> Result<commands::Target> {
    match (app.voice.guild(), app.voice.channel()) {
        (Some(guild), Some(channel)) => Ok((guild, channel)),
        _ => Err(oops("I'm not in a call.")),
    }
}

/// "30 seconds", "a minute", "2 minutes".
fn stretch(seconds: u32) -> String {
    match seconds {
        60 => "a minute".to_string(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        1 => "a second".to_string(),
        s => format!("{s} seconds"),
    }
}

/// Does what was asked, and says what happened.
pub(super) async fn act(app: &Arc<App>, user: u64, who: &str, command: Spoken) -> Result<Reply> {
    let core = app.core()?;
    let engine = &core.engine;
    let access = access_of(app, user);
    let needs = match command {
        // Anyone in the call likes songs, votes to skip, asks about what's on,
        // and asks for songs (as requests, for someone who may only listen).
        Spoken::Like
        | Spoken::Unlike
        | Spoken::Skip
        | Spoken::WhatsPlaying
        | Spoken::Ask(_)
        | Spoken::Play(_)
        | Spoken::PlayNext(_)
        | Spoken::Add(_) => Access::Listener,
        // Your own Spotify library.
        Spoken::Liked | Spoken::Playlist(_) => Access::Owner,
        _ => Access::Full,
    };
    if access < needs {
        return Err(oops("that one's for whoever runs me."));
    }
    Ok(match command {
        Spoken::Pause => {
            engine.pause();
            Reply::new("paused.", personality::say_paused())
        }
        Spoken::Resume => {
            engine.resume();
            Reply::new("carrying on.", personality::say_resumed())
        }
        Spoken::Skip if access >= Access::Full => {
            engine.skip(1);
            Reply::new("skipped.", personality::say_skipped())
        }
        Spoken::Skip => {
            let track = engine
                .current_track()
                .ok_or_else(|| oops("nothing's playing."))?;
            let (votes, needed) = friends::vote_skip(app, &track, user)?;
            if votes >= needed {
                engine.skip(1);
                Reply::new(
                    format!("the call voted to skip ({votes} of {needed})."),
                    personality::VOTED_SKIP,
                )
            } else {
                Reply::new(
                    format!("a vote to skip ({votes} of {needed})."),
                    format!("Vote counted: {votes} of {needed}."),
                )
            }
        }
        Spoken::Previous => {
            engine.previous();
            Reply::new("back one.", personality::say_back())
        }
        Spoken::Leave => {
            // Goodbye first, while I'm still in the call to say it.
            if let Some(took) = speak(app, personality::say_bye()).await {
                tokio::time::sleep(took).await;
            }
            voice::send_away(app, None).await;
            Reply {
                chat: "bye!".into(),
                say: None,
                pick: None,
            }
        }
        Spoken::Louder | Spoken::Quieter | Spoken::Volume(_) => {
            let level = match command {
                Spoken::Louder => (engine.volume() + 10).min(100),
                Spoken::Quieter => engine.volume().saturating_sub(10),
                Spoken::Volume(level) => level,
                _ => engine.volume(),
            };
            engine.set_volume(level);
            Reply::new(format!("volume {level}."), personality::say_volume(level))
        }
        Spoken::Shuffle => {
            engine.shuffle();
            Reply::new("shuffled.", personality::say_shuffled())
        }
        // Said twice, it stays liked: only the panel's ♥ is a switch.
        Spoken::Like | Spoken::Unlike => {
            let like = command == Spoken::Like;
            let track = engine
                .current_track()
                .ok_or_else(|| oops("nothing's playing."))?;
            let title = escape_md(&track.title);
            match (like, friends::set_like(app, &track, user, who, like)?) {
                (true, true) => Reply::new(format!("♥ {title}."), personality::say_liked()),
                (true, false) => {
                    Reply::new(format!("♥ {title}, still."), personality::LIKED_ALREADY)
                }
                (false, true) => Reply::new("like taken back.", personality::UNLIKED),
                (false, false) => Reply::new("you haven't liked this one.", personality::NOT_LIKED),
            }
        }
        Spoken::Ask(question) => {
            let answer = answers::about(app, &core, user, question).await?;
            Reply::new(answer.chat, answer.say)
        }
        Spoken::WhatsPlaying => {
            let track = engine
                .current_track()
                .ok_or_else(|| oops("nothing's playing."))?;
            Reply::new(
                format!(
                    "it's **{}** by {}.",
                    escape_md(&track.title),
                    escape_md(&track.artists_joined())
                ),
                format!("This is {}.", spoken_song(&track)),
            )
        }
        song @ (Spoken::Play(_) | Spoken::PlayNext(_) | Spoken::Add(_)) => {
            play(app, &core, access, user, who, song).await?
        }
        Spoken::Liked => {
            let target = in_call(app)?;
            let liked = core
                .spotify
                .liked_songs(false)
                .await
                .map_err(|e| oops(format!("Hmm, {e}")))?;
            commands::enqueue(
                app,
                &core,
                target,
                liked.tracks,
                Placement::Now,
                liked.source,
                None,
            )
            .await?;
            Reply::new(
                "playing your liked songs, the newest first.",
                personality::LIKED_SONGS,
            )
        }
        Spoken::Playlist(name) => {
            let target = in_call(app)?;
            let (name, playlist) = library::my_playlist(&core, &name).await?;
            commands::enqueue(
                app,
                &core,
                target,
                playlist.tracks,
                Placement::Now,
                playlist.source,
                None,
            )
            .await?;
            Reply::new(
                format!("playing your playlist **{}**.", escape_md(&name)),
                format!("Playing {name}."),
            )
        }
        Spoken::Radio => {
            let count = library::radio_from_current(&core, &app.store).await?;
            Reply::new(
                format!("a radio from this song: {count} songs coming up."),
                personality::RADIO,
            )
        }
        Spoken::SomethingLike(query) => {
            in_call(app)?;
            let (like, count) = library::radio_like(&core, &app.store, &query).await?;
            Reply {
                chat: format!(
                    "{count} songs like **{}** by {}.",
                    escape_md(&like.title),
                    escape_md(&like.artists_joined())
                ),
                say: Some(format!("Playing songs like {}.", spoken_song(&like))),
                pick: None,
            }
        }
        Spoken::Repeat(what) => {
            let (repeat, chat, say) = match what {
                RepeatWhat::Song => (
                    Repeat::Track,
                    "repeating this song.",
                    personality::REPEAT_SONG,
                ),
                RepeatWhat::Queue => (
                    Repeat::Queue,
                    "repeating the queue.",
                    personality::REPEAT_QUEUE,
                ),
                RepeatWhat::Off => (Repeat::Off, "repeat off.", personality::REPEAT_OFF),
            };
            engine.set_repeat(repeat);
            Reply::new(chat, say)
        }
        Spoken::Seek(seconds) => {
            let track = engine
                .current_track()
                .ok_or_else(|| oops("nothing's playing."))?;
            let at = i64::from(engine.position_ms().unwrap_or(0));
            let last = i64::from(track.duration_ms.saturating_sub(1_000));
            engine.seek((at + i64::from(seconds) * 1_000).clamp(0, last) as u32);
            let how_far = stretch(seconds.unsigned_abs());
            if seconds >= 0 {
                Reply::new(format!("forward {how_far}."), format!("Forward {how_far}."))
            } else {
                Reply::new(format!("back {how_far}."), format!("Back {how_far}."))
            }
        }
        Spoken::Sleep(Some(minutes)) => {
            engine.sleep_in(Duration::from_secs(u64::from(minutes) * 60));
            let end = now_unix() + i64::from(minutes) * 60;
            Reply::new(
                format!("🌙 I'll fade out and leave <t:{end}:R>."),
                format!("Okay. I'll stop in {}.", stretch(minutes * 60)),
            )
        }
        Spoken::Sleep(None) => {
            if !engine.sleep_after_song() {
                return Err(oops("nothing's playing."));
            }
            Reply::new(
                "🌙 I'll leave when this song ends.",
                personality::AFTER_SONG,
            )
        }
        Spoken::SleepOff => {
            if !engine.cancel_sleep() {
                return Err(oops("there's no sleep timer."));
            }
            Reply::new("sleep timer off.", personality::SLEEP_OFF)
        }
    })
}

/// "Play …", "play … next", "add …": the best match on Spotify, where it was
/// asked for. Playing it now or next needs full control; someone who may
/// only add songs adds it at the end; someone who may only listen asks for
/// it, on the requests card.
async fn play(
    app: &Arc<App>,
    core: &Core,
    access: Access,
    user: u64,
    who: &str,
    command: Spoken,
) -> Result<Reply> {
    let (query, wanted) = match command {
        Spoken::PlayNext(query) => (query, Placement::Next),
        Spoken::Add(query) => (query, Placement::End),
        Spoken::Play(query) => (query, Placement::Now),
        _ => return Err(oops("that isn't a song.")),
    };
    let placement = if access >= Access::Full {
        wanted
    } else {
        Placement::End
    };
    if access < Access::Queue {
        requests::may_ask(app, user)?;
    }
    let track = commands::search(core, &query)
        .await
        .map_err(|e| oops(format!("search failed: {e}")))?
        .first()
        .cloned()
        .ok_or_else(|| oops(format!("I couldn't find \"{query}\".")))?;
    let title = format!(
        "**{}** by {}",
        escape_md(&track.title),
        escape_md(&track.artists_joined())
    );
    let spoken = spoken_song(&track);
    if access < Access::Queue {
        let asked = requests::ask(
            app,
            user,
            who.to_string(),
            track,
            rand::random(),
            app.ui.home(),
        )
        .await;
        return Ok(Reply::new(
            asked,
            format!("{spoken} is on the requests list."),
        ));
    }
    commands::enqueue(app, core, in_call(app)?, vec![track], placement, None, None).await?;
    let (chat, say) = match placement {
        Placement::Now => (format!("playing {title}."), format!("Playing {spoken}.")),
        Placement::Next => (
            format!("{title}, up next."),
            format!("{spoken} is up next."),
        ),
        Placement::End => (
            format!("{title}, added to the queue."),
            format!("Added {spoken}."),
        ),
    };
    Ok(Reply {
        chat,
        say: Some(say),
        pick: Some(query),
    })
}

/// "Not this one?" under a song played from what I heard: the search card,
/// to pick the right one.
pub async fn pick_again(ix: &Ix, query: &str) -> Result<()> {
    let core = ix.app.core()?;
    let results = commands::search(&core, query)
        .await
        .map_err(|e| oops(format!("Search failed: {e}")))?;
    if results.is_empty() {
        return Err(oops(personality::nothing_found()));
    }
    let results = results
        .iter()
        .take(commands::PICKER_RESULTS)
        .cloned()
        .collect();
    commands::show_picker(ix, query, results).await
}

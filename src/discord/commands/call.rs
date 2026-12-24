//! Loski in the call: /join, follow mode, 24/7, and where the panel goes.

use anyhow::Result;
use twilight_interactions::command::{CommandModel, CreateCommand};

use super::require_voice;
use crate::{
    discord::{
        ERROR_SECS, SHORT_SECS,
        cards::{self, color},
        interact::Ix,
        oops, panel, settings, voice,
    },
    engine::Status,
};

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "nowplaying",
    desc = "What's playing: the song, where it's at and what's next"
)]
pub struct NowPlayingCmd;

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "panel",
    desc = "Bring the now playing panel to this channel, until Loski leaves the call"
)]
pub struct PanelCmd;

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "join",
    desc = "Come into your voice channel, without playing anything yet"
)]
pub struct JoinCmd {
    /// Play along with whatever you're playing on Spotify, in sync (False stops)
    follow: Option<bool>,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "24-7",
    desc = "Stay in voice and keep the music going, even when nobody's listening"
)]
pub struct AlwaysOnCmd {
    /// On or off (leave it out to switch)
    on: Option<bool>,
}

/// What's playing, only for whoever asked.
pub(super) async fn now_playing(ix: &Ix, _: NowPlayingCmd) -> Result<()> {
    let app = &ix.app;
    let core = app.core()?;
    let card = panel::now_card(app, &core.engine.snapshot());
    ix.reply_private(vec![card]).await
}

/// The panel here, until Loski leaves the call.
pub(super) async fn panel_here(ix: &Ix, _: PanelCmd) -> Result<()> {
    let app = &ix.app;
    let core = app.core()?;
    let channel = ix
        .channel_id
        .ok_or_else(|| oops("This only works in a server."))?;
    match app.voice.guild() {
        None => {
            return Err(oops(
                "I'm not in a call. `/play` something, then `/panel` brings the panel here.",
            ));
        }
        Some(guild) if ix.guild_id != Some(guild) => {
            return Err(oops("I'm playing in another server right now."));
        }
        Some(_) => {}
    }
    ix.defer_ephemeral().await?;
    app.ui.put_here(channel);
    panel::repost(app, &core).await;
    let card = cards::info(
        &app.icons,
        "Here's the panel 👇 It stays in this channel until I leave the call.",
    );
    ix.reply(vec![card]).await?;
    ix.delete_later(8);
    Ok(())
}

/// `/join follow:`: follow mode on or off.
async fn follow(ix: &Ix, on: bool) -> Result<()> {
    let app = &ix.app;
    let core = app.core()?;
    if !on {
        let text = if core.engine.is_following() {
            core.engine.set_following(false);
            "Stopped following your Spotify."
        } else {
            "I wasn't following your Spotify."
        };
        return ix
            .reply_temp(vec![cards::info(&app.icons, text)], SHORT_SECS)
            .await;
    }

    let (guild, channel) = require_voice(ix)?;
    ix.defer().await?;
    if let Some(home) = ix.channel_id {
        app.ui.asked_from(home);
    }
    voice::join(app, &core, guild, channel).await?;
    core.engine.set_following(true);
    panel::repost(app, &core).await;
    let card = cards::toast(
        &app.icons,
        "**Following your Spotify.** Whatever you play there plays here, in sync.\n\
         -# Mute Spotify on your device so you don't hear it twice. `/join follow:False` stops it.",
        None,
        color::SUCCESS,
    );
    ix.reply_temp(vec![card], ERROR_SECS).await
}

pub(super) async fn join(ix: &Ix, cmd: JoinCmd) -> Result<()> {
    if let Some(on) = cmd.follow {
        // It's your Spotify; co-DJs can only call me over.
        if !ix.is_owner() {
            return ix.refuse().await;
        }
        return follow(ix, on).await;
    }
    let app = &ix.app;
    let core = app.core()?;
    let (guild, channel) = require_voice(ix)?;
    if app.voice.channel() == Some(channel) {
        let card = cards::info(&app.icons, &format!("I'm already in <#{channel}>."));
        return ix.reply_temp(vec![card], SHORT_SECS).await;
    }
    ix.defer().await?;
    if let Some(home) = ix.channel_id {
        app.ui.asked_from(home);
    }
    voice::join(app, &core, guild, channel).await?;
    let snap = core.engine.snapshot();
    let quiet = snap.status == Status::Idle && !snap.following && !snap.connect;
    let text = if !quiet {
        format!("**Here in <#{channel}>.** The music came with me.")
    } else if app.always_on() {
        format!("**Here in <#{channel}>,** and staying: 24/7 is on, so I'll keep the music going.")
    } else {
        // Nothing to play: the usual wait before leaving starts now.
        voice::schedule_idle_leave(app);
        format!("**Here in <#{channel}>.** `/play` something, or I'll head out in a few minutes.")
    };
    let card = cards::toast(&app.icons, &text, None, color::SUCCESS);
    ix.reply_temp(vec![card], SHORT_SECS).await
}

pub(super) async fn always_on(ix: &Ix, cmd: AlwaysOnCmd) -> Result<()> {
    let app = &ix.app;
    let on = cmd.on.unwrap_or(!app.always_on());
    ix.defer().await?;
    settings::set_always_on(app, on);
    // The panel says whether Loski is about to leave.
    app.ui.mark_dirty();
    // Switched on while Loski's out of voice: it comes to you, if you're in a call.
    if on
        && app.voice.guild().is_none()
        && let Ok((guild, channel)) = require_voice(ix)
    {
        let core = app.core()?;
        if let Some(home) = ix.channel_id {
            app.ui.asked_from(home);
        }
        voice::join(app, &core, guild, channel).await?;
    }
    voice::always_on_changed(app).await;
    let card = match (on, app.voice.channel()) {
        (true, Some(channel)) => cards::toast(
            &app.icons,
            &format!(
                "**24/7 is on.** I'm staying in <#{channel}> and keeping the music going, even when nobody's there. When the queue runs out, a radio picks up from the last song.\n\
                 -# Songs I play to an empty room don't count in your stats. `/stop` sends me away until the next `/play`."
            ),
            None,
            color::SUCCESS,
        ),
        (true, None) => cards::toast(
            &app.icons,
            "**24/7 is on.** I'll stay in the next channel you `/join` or `/play` in, and keep the music going there.",
            None,
            color::SUCCESS,
        ),
        (false, _) => cards::info(
            &app.icons,
            "**24/7 is off.** I'll leave the usual way: after you go, or a while after the music ends.",
        ),
    };
    ix.reply_temp(vec![card], ERROR_SECS).await
}

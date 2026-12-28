//! The slash commands: the list Discord gets, and running the one you used.
//! Most live here by topic; the rest are with the feature they belong to.

mod call;
mod play;
mod playback;
mod queue;
mod search;

use std::sync::Arc;

use anyhow::Result;
use twilight_interactions::command::{CommandInputData, CommandModel, CreateCommand};
use twilight_model::{
    application::{
        command::{Command, CommandType},
        interaction::{Interaction, InteractionData},
    },
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::{
    App, LONG_SECS, friends, interact::Ix, library, lyrics, mixes, oops, requests, scenes,
    settings, sound, stats, status, voice,
};
use crate::personality;
use call::{
    AlwaysOnCmd, JoinCmd, NowPlayingCmd, PanelCmd, always_on, join, now_playing, panel_here,
};
pub(super) use play::{PICKER_RESULTS, open_elsewhere, picker_card, show_picker};
pub use play::{Placement, enqueue, join_target};
use play::{PlayCmd, play};
pub(super) use playback::seek_to;
use playback::{
    PauseCmd, PreviousCmd, RepeatCmd, ResumeCmd, SeekCmd, SkipCmd, StopCmd, VolumeCmd, pause,
    previous, repeat, resume, seek, skip, stop, volume,
};
use queue::{
    ClearCmd, HistoryCmd, MoveCmd, QueueCmd, RemoveCmd, ShuffleCmd, clear, history, move_track,
    queue, remove, shuffle,
};
pub use search::autocomplete;
pub(super) use search::{choice, search, search_items, song_suggestions};

#[derive(CommandModel, CreateCommand)]
#[command(name = "help", desc = "Everything Loski can do")]
pub struct HelpCmd;

/// Every command. Descriptions and right-click entries go by the bot's name.
pub(super) fn definitions(bot: &str) -> Vec<Command> {
    let mut commands: Vec<Command> = [
        PlayCmd::create_command().into(),
        PauseCmd::create_command().into(),
        ResumeCmd::create_command().into(),
        SkipCmd::create_command().into(),
        PreviousCmd::create_command().into(),
        SeekCmd::create_command().into(),
        NowPlayingCmd::create_command().into(),
        PanelCmd::create_command().into(),
        QueueCmd::create_command().into(),
        RemoveCmd::create_command().into(),
        MoveCmd::create_command().into(),
        ClearCmd::create_command().into(),
        ShuffleCmd::create_command().into(),
        RepeatCmd::create_command().into(),
        VolumeCmd::create_command().into(),
        HistoryCmd::create_command().into(),
        StopCmd::create_command().into(),
        JoinCmd::create_command().into(),
        AlwaysOnCmd::create_command().into(),
        HelpCmd::create_command().into(),
        library::RadioCmd::create_command().into(),
        library::LikedCmd::create_command().into(),
        library::PlaylistCmd::create_command().into(),
        sound::FilterCmd::create_command().into(),
        sound::SleepCmd::create_command().into(),
        stats::StatsCmd::create_command().into(),
        super::badges::ProfileCmd::create_command().into(),
        super::leaderboard::LeaderboardCmd::create_command().into(),
        mixes::MixCmd::create_command().into(),
        scenes::SceneCmd::create_command().into(),
        status::StatusCmd::create_command().into(),
        requests::RequestCmd::create_command().into(),
        lyrics::LyricsCmd::create_command().into(),
        settings::SettingsCmd::create_command().into(),
        stats::WrappedCmd::create_command().into(),
        super::customize::CustomizeCmd::create_command().into(),
        super::hearing::VoiceCmd::create_command().into(),
    ]
    .into_iter()
    .chain(library::message_commands(bot))
    .collect();
    for command in &mut commands {
        command.description = command.description.replace("Loski", bot);
    }
    commands
}

/// Commands are registered per server so changes show up immediately.
/// Their ids are kept for /help's clickable commands.
pub async fn register(app: &App, guild: Id<GuildMarker>) -> Result<()> {
    let registered = app
        .http
        .interaction(app.app_id)
        .set_guild_commands(guild, &definitions(&app.name()))
        .await?
        .models()
        .await?;
    let ids = registered
        .into_iter()
        .filter_map(|command| Some((command.name, command.id?)))
        .collect();
    app.command_ids.lock().insert(guild, ids);
    Ok(())
}

pub async fn run(app: Arc<App>, interaction: Interaction) {
    let ix = Ix::new(app, &interaction);
    let Some(InteractionData::ApplicationCommand(data)) = interaction.data else {
        return;
    };
    // Anyone can ask for a song; co-DJs get what you allowed them.
    if ix.access() < friends::command_needs(&data.name) {
        let _ = ix.refuse().await;
        return;
    }
    if data.kind == CommandType::Message {
        if let Err(e) = library::message_command(&ix, *data).await {
            ix.fail(e).await;
        }
        return;
    }
    let name = data.name.clone();
    let input = CommandInputData::from(*data);

    macro_rules! dispatch {
        ($($name:literal => $model:ty => $handler:ident),* $(,)?) => {
            match name.as_str() {
                $($name => match <$model>::from_interaction(input) {
                    Ok(cmd) => $handler(&ix, cmd).await,
                    Err(e) => Err(anyhow::anyhow!("couldn't read the command: {e}")),
                },)*
                other => Err(anyhow::anyhow!("unknown command /{other}")),
            }
        };
    }

    let result = dispatch! {
        "play" => PlayCmd => play,
        "pause" => PauseCmd => pause,
        "resume" => ResumeCmd => resume,
        "skip" => SkipCmd => skip,
        "previous" => PreviousCmd => previous,
        "seek" => SeekCmd => seek,
        "nowplaying" => NowPlayingCmd => now_playing,
        "panel" => PanelCmd => panel_here,
        "queue" => QueueCmd => queue,
        "remove" => RemoveCmd => remove,
        "move" => MoveCmd => move_track,
        "clear" => ClearCmd => clear,
        "shuffle" => ShuffleCmd => shuffle,
        "repeat" => RepeatCmd => repeat,
        "volume" => VolumeCmd => volume,
        "history" => HistoryCmd => history,
        "stop" => StopCmd => stop,
        "join" => JoinCmd => join,
        "24-7" => AlwaysOnCmd => always_on,
        "help" => HelpCmd => help,
        "radio" => library::RadioCmd => radio,
        "liked" => library::LikedCmd => liked,
        "playlist" => library::PlaylistCmd => playlist,
        "filter" => sound::FilterCmd => filter,
        "sleep" => sound::SleepCmd => sleep,
        "stats" => stats::StatsCmd => stats,
        "profile" => super::badges::ProfileCmd => profile,
        "leaderboard" => super::leaderboard::LeaderboardCmd => leaderboard,
        "mix" => mixes::MixCmd => mix,
        "scene" => scenes::SceneCmd => scene,
        "status" => status::StatusCmd => status,
        "request" => requests::RequestCmd => request,
        "lyrics" => lyrics::LyricsCmd => lyrics_cmd,
        "settings" => settings::SettingsCmd => settings_cmd,
        "wrapped" => stats::WrappedCmd => wrapped,
        "customize" => super::customize::CustomizeCmd => customize,
        "voice" => super::hearing::VoiceCmd => voice_cmd,
    };
    if let Err(e) = result {
        ix.fail(e).await;
    }
}

pub(super) fn guild(ix: &Ix) -> Result<Id<GuildMarker>> {
    ix.guild_id
        .ok_or_else(|| oops("This only works in a server."))
}

/// Where Loski goes to play: a voice channel in a server.
pub type Target = (Id<GuildMarker>, Id<ChannelMarker>);

/// Where Loski should play for this person: your voice channel; for a
/// co-DJ, the channel Loski's already in, or theirs.
pub(super) fn require_voice(ix: &Ix) -> Result<Target> {
    let app = &ix.app;
    let guild = guild(ix)?;
    let channel = if ix.is_owner() {
        voice::user_channel(app, guild, app.owner_id())
    } else {
        let here = app
            .voice
            .guild()
            .filter(|g| *g == guild)
            .and(app.voice.channel());
        here.or_else(|| ix.user_id.and_then(|u| voice::user_channel(app, guild, u)))
    };
    let channel = channel.ok_or_else(|| oops(personality::join_voice_first()))?;
    Ok((guild, channel))
}

async fn help(ix: &Ix, cmd: HelpCmd) -> Result<()> {
    super::help::help(ix, cmd).await
}

/// What a /help page's button runs: the command, with its usual choices.
pub(super) async fn shortcut(ix: &Ix, command: &str) -> Result<()> {
    let app = &ix.app;
    match command {
        "nowplaying" => now_playing(ix, NowPlayingCmd).await,
        "lyrics" => lyrics::open(ix, &*app.core()?).await,
        "queue" => queue(ix, QueueCmd { page: None }).await,
        "history" => {
            let everything = HistoryCmd {
                search: None,
                when: None,
                with: None,
                requests: None,
            };
            history(ix, everything).await
        }
        "mix" => mixes::mix(ix, mixes::MixCmd::List(mixes::MixListCmd)).await,
        "scenes" => {
            let card = scenes::list_card(&app.icons, &app.store.load_scenes());
            ix.reply_private(vec![card]).await
        }
        "stats" => stats::show(ix, crate::stats::Range::Month, LONG_SECS * 2).await,
        "profile" => super::badges::profile(ix, super::badges::ProfileCmd { person: None }).await,
        "settings" => settings::settings(ix, settings::SettingsCmd).await,
        "customize" => super::customize::customize(ix, super::customize::CustomizeCmd).await,
        "voice" => super::hearing::voice_cmd(ix, super::hearing::VoiceCmd).await,
        "status" => status::status(ix, status::StatusCmd).await,
        "mysound" => {
            let card = sound::eq_card(&app.icons, &sound::EqView::read(app), false);
            ix.reply_private(vec![card]).await
        }
        "friends" => {
            let card = friends::friends_card(&app.icons, &app.prefs());
            ix.reply_private(vec![card]).await
        }
        _ => ix.ack().await,
    }
}

async fn customize(ix: &Ix, cmd: super::customize::CustomizeCmd) -> Result<()> {
    super::customize::customize(ix, cmd).await
}

async fn profile(ix: &Ix, cmd: super::badges::ProfileCmd) -> Result<()> {
    super::badges::profile(ix, cmd).await
}

async fn leaderboard(ix: &Ix, cmd: super::leaderboard::LeaderboardCmd) -> Result<()> {
    super::leaderboard::leaderboard(ix, cmd).await
}

async fn voice_cmd(ix: &Ix, cmd: super::hearing::VoiceCmd) -> Result<()> {
    super::hearing::voice_cmd(ix, cmd).await
}

async fn scene(ix: &Ix, cmd: scenes::SceneCmd) -> Result<()> {
    scenes::scene(ix, cmd).await
}

async fn radio(ix: &Ix, cmd: library::RadioCmd) -> Result<()> {
    library::radio(ix, cmd).await
}

async fn liked(ix: &Ix, cmd: library::LikedCmd) -> Result<()> {
    library::liked(ix, cmd).await
}

async fn playlist(ix: &Ix, cmd: library::PlaylistCmd) -> Result<()> {
    library::playlist(ix, cmd).await
}

async fn filter(ix: &Ix, cmd: sound::FilterCmd) -> Result<()> {
    sound::filter(ix, cmd).await
}

async fn sleep(ix: &Ix, cmd: sound::SleepCmd) -> Result<()> {
    sound::sleep(ix, cmd).await
}

async fn stats(ix: &Ix, cmd: stats::StatsCmd) -> Result<()> {
    stats::stats(ix, cmd).await
}

async fn mix(ix: &Ix, cmd: mixes::MixCmd) -> Result<()> {
    mixes::mix(ix, cmd).await
}

async fn status(ix: &Ix, cmd: status::StatusCmd) -> Result<()> {
    status::status(ix, cmd).await
}

async fn request(ix: &Ix, cmd: requests::RequestCmd) -> Result<()> {
    requests::request(ix, cmd).await
}

async fn lyrics_cmd(ix: &Ix, cmd: lyrics::LyricsCmd) -> Result<()> {
    lyrics::lyrics(ix, cmd).await
}

async fn settings_cmd(ix: &Ix, cmd: settings::SettingsCmd) -> Result<()> {
    settings::settings(ix, cmd).await
}

async fn wrapped(ix: &Ix, cmd: stats::WrappedCmd) -> Result<()> {
    stats::wrapped(ix, cmd).await
}

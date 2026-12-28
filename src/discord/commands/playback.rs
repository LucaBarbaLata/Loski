//! The song that's playing: pause, skip, seek, repeat, volume and stop.

use anyhow::Result;
use twilight_interactions::command::{CommandModel, CommandOption, CreateCommand, CreateOption};

use crate::{
    discord::{Core, SHORT_SECS, cards, interact::Ix, oops, voice},
    engine::Repeat,
    personality,
    util::{SeekTarget, escape_md, fmt_ms, parse_seek},
};

#[derive(CommandModel, CreateCommand)]
#[command(name = "pause", desc = "Pause the music")]
pub struct PauseCmd;

#[derive(CommandModel, CreateCommand)]
#[command(name = "resume", desc = "Resume the music")]
pub struct ResumeCmd;

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "skip",
    desc = "Skip the current song, or jump ahead in the queue"
)]
pub struct SkipCmd {
    /// How many songs to skip
    #[command(min_value = 1, max_value = 500)]
    count: Option<i64>,
    /// Or jump to this position in the queue (see /queue)
    #[command(min_value = 1)]
    to: Option<i64>,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "previous",
    desc = "Go back to the previous song, or restart this one"
)]
pub struct PreviousCmd;

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "seek",
    desc = "Jump to a point in the song, like 1:23, +15 or -10"
)]
pub struct SeekCmd {
    /// A time like 1:23, or +15 / -10 to jump forward or back
    #[command(max_length = 12)]
    position: String,
}

#[derive(CommandOption, CreateOption)]
pub enum RepeatChoice {
    #[option(name = "off", value = "off")]
    Off,
    #[option(name = "this song", value = "track")]
    Track,
    #[option(name = "the queue", value = "queue")]
    Queue,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "repeat",
    desc = "Repeat this song, the whole queue, or nothing"
)]
pub struct RepeatCmd {
    /// What to repeat
    mode: RepeatChoice,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "volume",
    desc = "Check or set the volume (remembered between sessions)"
)]
pub struct VolumeCmd {
    /// 0 to 100
    #[command(min_value = 0, max_value = 100)]
    level: Option<i64>,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "stop",
    desc = "Stop the music, clear the queue and leave the voice channel"
)]
pub struct StopCmd;

pub(super) async fn pause(ix: &Ix, _: PauseCmd) -> Result<()> {
    let core = ix.app.core()?;
    if !core.engine.pause() {
        return Err(oops(personality::nothing_playing()));
    }
    ix.reply_temp(vec![cards::info(&ix.app.icons, "Paused.")], SHORT_SECS)
        .await
}

pub(super) async fn resume(ix: &Ix, _: ResumeCmd) -> Result<()> {
    let core = ix.app.core()?;
    if !core.engine.resume() {
        return Err(oops("Nothing's paused."));
    }
    ix.reply_temp(vec![cards::info(&ix.app.icons, "Back on.")], SHORT_SECS)
        .await
}

pub(super) async fn skip(ix: &Ix, cmd: SkipCmd) -> Result<()> {
    let core = ix.app.core()?;
    if core.engine.is_following() {
        return Err(oops(
            "I'm following your Spotify. Skip there, or stop with `/join follow:False`.",
        ));
    }
    if let Some(position) = cmd.to {
        return skip_to(ix, &core, position.max(1) as usize).await;
    }
    let count = cmd.count.unwrap_or(1).max(1) as usize;
    let skipped = core
        .engine
        .skip(count)
        .ok_or_else(|| oops(personality::nothing_playing()))?;
    let text = if count > 1 {
        format!("Skipped {count} songs.")
    } else {
        format!(
            "{} (**{}**)",
            personality::skipped(),
            escape_md(&skipped.title)
        )
    };
    ix.reply_temp(vec![cards::info(&ix.app.icons, &text)], SHORT_SECS)
        .await
}

pub(super) async fn previous(ix: &Ix, _: PreviousCmd) -> Result<()> {
    let core = ix.app.core()?;
    if !core.engine.previous() {
        return Err(oops("There's nothing to go back to."));
    }
    ix.reply_temp(vec![cards::info(&ix.app.icons, "Rewound.")], SHORT_SECS)
        .await
}

/// Jumps to a time like "1:23", "+15" or "-10" and returns where that is.
pub fn seek_to(core: &Core, input: &str) -> Result<u32> {
    let target = parse_seek(input)
        .ok_or_else(|| oops("Try something like `1:23`, `95`, `+15` or `-10`."))?;
    let now = core
        .engine
        .position_ms()
        .ok_or_else(|| oops(personality::nothing_playing()))?;
    let to = match target {
        SeekTarget::Absolute(ms) => ms,
        SeekTarget::Forward(ms) => now.saturating_add(ms),
        SeekTarget::Back(ms) => now.saturating_sub(ms),
    };
    if !core.engine.seek(to) {
        return Err(oops(personality::nothing_playing()));
    }
    Ok(to)
}

pub(super) async fn seek(ix: &Ix, cmd: SeekCmd) -> Result<()> {
    let core = ix.app.core()?;
    let to = seek_to(&core, &cmd.position)?;
    let text = format!("Jumped to `{}`.", fmt_ms(to as u64));
    ix.reply_temp(vec![cards::info(&ix.app.icons, &text)], SHORT_SECS)
        .await
}

/// `/skip to:`: jumps ahead in the queue, dropping what's in between.
async fn skip_to(ix: &Ix, core: &Core, position: usize) -> Result<()> {
    let track = core
        .engine
        .skip_to(position)
        .ok_or_else(|| oops(format!("There's no song #{position} in the queue.")))?;
    let text = format!("Jumping to **{}**.", escape_md(&track.title));
    ix.reply_temp(vec![cards::info(&ix.app.icons, &text)], SHORT_SECS)
        .await
}

pub(super) async fn repeat(ix: &Ix, cmd: RepeatCmd) -> Result<()> {
    let core = ix.app.core()?;
    let mode = match cmd.mode {
        RepeatChoice::Off => Repeat::Off,
        RepeatChoice::Track => Repeat::Track,
        RepeatChoice::Queue => Repeat::Queue,
    };
    core.engine.set_repeat(mode);
    let text = match mode {
        Repeat::Off => "Repeat is off.",
        Repeat::Track => "Repeating this song.",
        Repeat::Queue => "Repeating the queue.",
    };
    ix.reply_temp(vec![cards::info(&ix.app.icons, text)], SHORT_SECS)
        .await
}

pub(super) async fn volume(ix: &Ix, cmd: VolumeCmd) -> Result<()> {
    let core = ix.app.core()?;
    let text = match cmd.level {
        Some(level) => {
            let level = core.engine.set_volume(level.clamp(0, 100) as u8);
            format!("Volume set to **{level}%**.")
        }
        None => format!("Volume is **{}%**.", core.engine.volume()),
    };
    ix.reply_temp(vec![cards::info(&ix.app.icons, &text)], SHORT_SECS)
        .await
}

pub(super) async fn stop(ix: &Ix, _: StopCmd) -> Result<()> {
    if ix.app.voice.guild().is_none() {
        return Err(oops("I'm not in a voice channel."));
    }
    voice::send_away(&ix.app, None).await;
    let card = cards::info(&ix.app.icons, personality::goodbye());
    ix.reply_temp(vec![card], SHORT_SECS).await
}

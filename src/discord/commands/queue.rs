//! The queue and what played before: /queue, /remove, /move, /clear,
//! /shuffle and /history.

use anyhow::Result;
use twilight_interactions::command::{
    CommandModel, CommandOption, CreateCommand, CreateOption, ResolvedUser,
};

use crate::{
    discord::{
        LONG_SECS, SHORT_SECS,
        cards::{self, Btn},
        components,
        icons::Icon,
        interact::Ix,
        oops, panel, stats,
    },
    personality,
    util::{escape_md, truncate},
};

#[derive(CommandModel, CreateCommand)]
#[command(name = "queue", desc = "See what's coming up")]
pub struct QueueCmd {
    /// Page number
    #[command(min_value = 1)]
    pub(super) page: Option<i64>,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "remove",
    desc = "Remove a song from the queue, or a run of songs"
)]
pub struct RemoveCmd {
    /// Position in the queue (see /queue)
    #[command(min_value = 1)]
    position: i64,
    /// Remove everything up to this position too
    #[command(min_value = 1)]
    to: Option<i64>,
}

#[derive(CommandModel, CreateCommand)]
#[command(name = "move", desc = "Move a song to a different spot in the queue")]
pub struct MoveCmd {
    /// Current position (see /queue)
    #[command(min_value = 1)]
    from: i64,
    /// New position (leave it out to play the song next)
    #[command(min_value = 1)]
    to: Option<i64>,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "clear",
    desc = "Clear everything coming up (the current song keeps playing)"
)]
pub struct ClearCmd {
    /// Only take out songs that are in the queue more than once
    repeats: Option<bool>,
}

#[derive(CommandModel, CreateCommand)]
#[command(name = "shuffle", desc = "Shuffle what's coming up")]
pub struct ShuffleCmd;

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "history",
    desc = "What you've listened to: recent plays, or search them"
)]
pub struct HistoryCmd {
    /// Words from a song title or artist
    #[command(max_length = 100)]
    pub(super) search: Option<String>,
    /// How far back to look
    pub(super) when: Option<HistoryWhen>,
    /// Songs you played with this friend in the call, or that they asked for
    pub(super) with: Option<ResolvedUser>,
    /// Only songs friends asked for with /request
    pub(super) requests: Option<bool>,
}

#[derive(CommandOption, CreateOption)]
pub enum HistoryWhen {
    #[option(name = "today", value = "today")]
    Today,
    #[option(name = "the last 7 days", value = "week")]
    Week,
    #[option(name = "the last 30 days", value = "month")]
    Month,
    #[option(name = "the last year", value = "year")]
    Year,
}

pub(super) async fn queue(ix: &Ix, cmd: QueueCmd) -> Result<()> {
    let core = ix.app.core()?;
    let view = core.engine.queue_view();
    if view.following || view.connect {
        return Err(oops(
            "Your Spotify app is in charge right now, so the queue is there. `/play` something to switch back.",
        ));
    }
    let page = cmd.page.unwrap_or(1).saturating_sub(1).max(0) as usize;
    let card = panel::queue_card(&ix.app.icons, ix.app.ui.color(), &view, page, None);
    ix.reply_temp(vec![card], LONG_SECS).await
}

pub(super) async fn remove(ix: &Ix, cmd: RemoveCmd) -> Result<()> {
    let core = ix.app.core()?;
    let undo = core.engine.save_undo();
    let position = cmd.position.max(1) as usize;
    let text = match cmd.to.map(|to| to.max(1) as usize) {
        Some(to) if to != position => {
            let (first, last) = (position.min(to), position.max(to));
            match core.engine.remove_range(first, last) {
                0 => return Err(oops(format!("There's no song #{first} in the queue."))),
                1 => "Removed 1 song.".to_string(),
                n => format!("Removed {n} songs (#{first} to #{}).", first + n - 1),
            }
        }
        _ => {
            let track = core
                .engine
                .remove(position)
                .ok_or_else(|| oops(format!("There's no song #{position} in the queue.")))?;
            format!("Removed **{}**.", escape_md(&track.title))
        }
    };
    reply_undoable(ix, &text, undo).await
}

/// `/clear repeats:True`: only the songs that are in the queue twice go.
async fn dedupe(ix: &Ix) -> Result<()> {
    let core = ix.app.core()?;
    let undo = core.engine.save_undo();
    let text = match core.engine.dedupe() {
        0 => {
            let card = cards::info(&ix.app.icons, "No repeats in the queue.");
            return ix.reply_temp(vec![card], SHORT_SECS).await;
        }
        1 => "Removed 1 song that was already in the queue.".to_string(),
        n => format!("Removed {n} songs that were already in the queue."),
    };
    reply_undoable(ix, &text, undo).await
}

pub(super) async fn move_track(ix: &Ix, cmd: MoveCmd) -> Result<()> {
    let core = ix.app.core()?;
    let from = cmd.from.max(1) as usize;
    let to = cmd.to.map_or(1, |to| to.max(1) as usize);
    let track = core
        .engine
        .move_track(from, to)
        .ok_or_else(|| oops("Those positions aren't both in the queue."))?;
    let text = if to == 1 {
        format!("**{}** plays next.", escape_md(&track.title))
    } else {
        format!("Moved **{}** to #{to}.", escape_md(&track.title))
    };
    ix.reply_temp(vec![cards::info(&ix.app.icons, &text)], SHORT_SECS)
        .await
}

pub(super) async fn clear(ix: &Ix, cmd: ClearCmd) -> Result<()> {
    if cmd.repeats == Some(true) {
        return dedupe(ix).await;
    }
    let core = ix.app.core()?;
    let undo = core.engine.save_undo();
    let text = match core.engine.clear() {
        0 => {
            let card = cards::info(&ix.app.icons, "The queue was already empty.");
            return ix.reply_temp(vec![card], SHORT_SECS).await;
        }
        1 => "Cleared 1 song.".to_string(),
        n => format!("Cleared {n} songs."),
    };
    reply_undoable(ix, &text, undo).await
}

pub(super) async fn shuffle(ix: &Ix, _: ShuffleCmd) -> Result<()> {
    let core = ix.app.core()?;
    let undo = core.engine.save_undo();
    let count = core.engine.shuffle();
    if count < 2 {
        return Err(oops("Need at least two songs in the queue to shuffle."));
    }
    let text = format!("{} ({count} songs)", personality::shuffled());
    reply_undoable(ix, &text, undo).await
}

pub(super) async fn history(ix: &Ix, cmd: HistoryCmd) -> Result<()> {
    let app = &ix.app;
    let now = stats::now(app);
    let (since, when) = match cmd.when {
        Some(HistoryWhen::Today) => (
            now.date_naive()
                .and_hms_opt(0, 0, 0)
                .and_then(|midnight| midnight.and_local_timezone(now.timezone()).earliest())
                .map(|t| t.timestamp()),
            Some("today"),
        ),
        Some(HistoryWhen::Week) => (Some(now.timestamp() - 7 * 86_400), Some("the last 7 days")),
        Some(HistoryWhen::Month) => (
            Some(now.timestamp() - 30 * 86_400),
            Some("the last 30 days"),
        ),
        Some(HistoryWhen::Year) => (Some(now.timestamp() - 365 * 86_400), Some("the last year")),
        None => (None, None),
    };
    let search = cmd
        .search
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut about = Vec::new();
    if let Some(words) = &search {
        about.push(format!("“{}”", escape_md(&truncate(words, 40))));
    }
    about.extend(when.map(str::to_string));
    if let Some(friend) = &cmd.with {
        let name = friend
            .member
            .as_ref()
            .and_then(|m| m.nick.clone())
            .or_else(|| friend.resolved.global_name.clone())
            .unwrap_or_else(|| friend.resolved.name.clone());
        about.push(format!("with **{}**", escape_md(&truncate(&name, 32))));
    }
    if cmd.requests == Some(true) {
        about.push("friends' requests".to_string());
    }
    let filter = crate::stats::HistoryFilter {
        search,
        since,
        with: cmd.with.map(|f| f.resolved.id.get()),
        requests: cmd.requests == Some(true),
    };
    *app.history_view.lock() = (filter, about.join(" · "));
    let card = components::history_card(app, None);
    ix.reply_temp(vec![card], LONG_SECS * 2).await
}

/// How long a queue change's Undo button stays.
const UNDO_SECS: u64 = 15;

/// The confirmation for a change to the queue, with an Undo button while it lasts.
async fn reply_undoable(ix: &Ix, text: &str, undo: u64) -> Result<()> {
    let icons = &ix.app.icons;
    let card = cards::card(
        None,
        vec![
            cards::text(format!("{} {text}", icons.md(Icon::Info))),
            cards::row(vec![
                Btn::icon(&format!("loski:undo:{undo}"), Icon::Undo)
                    .with_label("Undo")
                    .build(icons),
            ]),
        ],
    );
    ix.reply_temp(vec![card], UNDO_SECS).await
}

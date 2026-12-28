//! /play, the search card, and putting songs in the queue.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use twilight_interactions::command::{CommandModel, CreateCommand};
use twilight_model::channel::message::{Component, component::ButtonStyle};

use super::{Target, require_voice, search::search};
use crate::{
    discord::{
        App, Core, Pick, SHORT_SECS,
        cards::{self, Btn, color},
        icons::{Icon, Icons},
        interact::Ix,
        oops, voice,
    },
    personality,
    spotify::{
        Lookup, MAX_TRACKS_PER_REQUEST, Resolved,
        links::{Found, Link},
        parse_lookup,
        web::{SearchItem, SearchKind},
    },
    track::TrackInfo,
    util::{escape_md, truncate},
};

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "play",
    desc = "Play a song, album, playlist or artist, by name or link"
)]
pub struct PlayCmd {
    /// Song name, or a link: Spotify, YouTube, Apple Music, Deezer, SoundCloud or TikTok
    #[command(autocomplete = true, max_length = 300)]
    song: String,
    /// Play it right after the current song
    next: Option<bool>,
}

pub(super) async fn play(ix: &Ix, cmd: PlayCmd) -> Result<()> {
    let app = &ix.app;
    let core = app.core()?;
    let target = require_voice(ix)?;
    ix.defer().await?;
    if let Some(channel) = ix.channel_id {
        app.ui.asked_from(channel);
    }
    let placement = if cmd.next.unwrap_or(false) {
        Placement::Next
    } else {
        Placement::End
    };

    let (tracks, source, truncated) = match parse_lookup(&cmd.song) {
        Lookup::Text(query) => {
            let results = search(&core, &query)
                .await
                .map_err(|e| oops(format!("Search failed: {e}")))?;
            if results.is_empty() {
                return Err(oops(personality::nothing_found()));
            }
            let results = results.iter().take(PICKER_RESULTS).cloned().collect();
            return show_picker(ix, &query, results).await;
        }
        Lookup::Elsewhere(link) => match open_elsewhere(ix, &core, &link).await? {
            Some(resolved) => (resolved.tracks, resolved.source, resolved.truncated),
            None => return Ok(()),
        },
        lookup => {
            let resolved = core
                .spotify
                .resolve(lookup)
                .await
                .map_err(|e| oops(format!("Hmm, {e}")))?
                .ok_or_else(|| oops(personality::nothing_found()))?;
            (resolved.tracks, resolved.source, resolved.truncated)
        }
    };

    let note = truncated
        .then(|| format!("Only the first {MAX_TRACKS_PER_REQUEST} songs, to keep things snappy."));
    let card = enqueue(app, &core, target, tracks, placement, source, note).await?;
    ix.reply_temp(vec![card], SHORT_SECS).await
}

/// The Spotify version of a link from another service. When none is surely
/// the same, the search card shows what's close (and this returns `None`).
pub async fn open_elsewhere(ix: &Ix, core: &Core, link: &Link) -> Result<Option<Resolved>> {
    let found = core
        .spotify
        .find_elsewhere(link)
        .await
        .map_err(|e| oops(format!("Hmm, {e}.")))?;
    match found {
        Found::Song(track) => Ok(Some(Resolved {
            tracks: vec![*track],
            source: None,
            truncated: false,
        })),
        Found::Album(id) => core
            .spotify
            .resolve(Lookup::Album(id))
            .await
            .map_err(|e| oops(format!("Hmm, {e}"))),
        Found::Maybe { query, results } => {
            show_picker(ix, &query, results).await?;
            Ok(None)
        }
    }
}

/// How many results the search card shows (with covers).
pub const PICKER_RESULTS: usize = 5;

pub async fn show_picker(ix: &Ix, query: &str, results: Vec<TrackInfo>) -> Result<()> {
    let nonce = ix.id.get();
    let pick = Pick {
        query: query.to_string(),
        kind: SearchKind::Songs,
        items: results.into_iter().map(SearchItem::from_track).collect(),
        selected: 0,
        created: Instant::now(),
    };
    let picker = picker_card(&ix.app.icons, &pick, nonce);
    ix.app.picks.lock().insert(nonce, pick);
    ix.reply(vec![picker]).await?;

    // Unanswered search cards clean themselves up.
    let app = ix.app.clone();
    let token = ix.token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(90)).await;
        if app.picks.lock().remove(&nonce).is_some() {
            let _ = app
                .http
                .interaction(app.app_id)
                .delete_response(&token)
                .await;
        }
    });
    Ok(())
}

/// The search card: tabs for what to search, each result with its cover, a
/// menu to choose one, and buttons for how to play it.
pub fn picker_card(icons: &Icons, pick: &Pick, nonce: u64) -> Component {
    let what = match pick.kind {
        SearchKind::Songs => "song",
        SearchKind::Albums => "album",
        SearchKind::Playlists => "playlist",
        SearchKind::Artists => "artist",
    };
    let mut components = vec![
        cards::text(format!(
            "{} **Results for “{}”**\n-# {}",
            icons.md(Icon::Search),
            escape_md(&truncate(&pick.query, 80)),
            personality::pick_prompt()
        )),
        cards::row(
            SearchKind::ALL
                .iter()
                .map(|&kind| {
                    let style = if kind == pick.kind {
                        ButtonStyle::Primary
                    } else {
                        ButtonStyle::Secondary
                    };
                    Btn::label(&format!("picktab:{nonce}:{}", kind.key()), kind.label())
                        .style(style)
                        .build(icons)
                })
                .collect(),
        ),
    ];

    if pick.items.is_empty() {
        components.push(cards::text(format!(
            "No {what}s found for that. Try another tab or different words."
        )));
    }
    for (i, item) in pick.items.iter().enumerate() {
        let marker = if i == pick.selected { "▸ " } else { "" };
        let explicit = if item.explicit { "  `Explicit`" } else { "" };
        let line = format!(
            "{marker}`{}` **{}**{explicit}\n{}",
            i + 1,
            escape_md(&truncate(&item.title, 70)),
            escape_md(&truncate(&item.subtitle, 110)),
        );
        components.push(cards::text_with_cover(line, item.cover.as_deref()));
    }

    if !pick.items.is_empty() {
        let options = pick
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mut option = cards::option(
                    truncate(&format!("{}. {}", i + 1, item.title), 100),
                    i.to_string(),
                    Some(truncate(&item.subtitle, 100)),
                    None,
                );
                option.default = i == pick.selected;
                option
            })
            .collect();
        components.push(cards::divider());
        components.push(cards::row(vec![cards::select(
            &format!("pick:{nonce}"),
            &format!(
                "Choose a{} {what}",
                if what == "album" || what == "artist" {
                    "n"
                } else {
                    ""
                }
            ),
            false,
            options,
        )]));
    }
    let none = pick.items.is_empty();
    components.push(cards::row(vec![
        Btn::icon(&format!("pickgo:{nonce}:now"), Icon::Play)
            .with_label("Play now")
            .style(ButtonStyle::Primary)
            .disabled(none)
            .build(icons),
        Btn::icon(&format!("pickgo:{nonce}:next"), Icon::PlayNext)
            .with_label("Play next")
            .disabled(none)
            .build(icons),
        Btn::icon(&format!("pickgo:{nonce}:end"), Icon::Add)
            .with_label("Add to queue")
            .disabled(none)
            .build(icons),
        Btn::label(&format!("pickcancel:{nonce}"), "Cancel").build(icons),
    ]));
    cards::card(Some(color::BRAND), components)
}

/// Where new songs go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Start playing straight away.
    Now,
    /// Right after the current song.
    Next,
    /// At the end of the queue.
    End,
}

/// Joins the voice channel you're in (or moves there).
pub async fn join_target(app: &App, core: &Core, (guild, channel): Target) -> Result<()> {
    voice::join(app, core, guild, channel).await
}

/// Joins the channel, queues the songs and returns the confirmation card.
pub async fn enqueue(
    app: &App,
    core: &Core,
    target: Target,
    tracks: Vec<TrackInfo>,
    placement: Placement,
    source: Option<String>,
    note: Option<String>,
) -> Result<Component> {
    if tracks.is_empty() {
        return Err(oops("None of those songs can be played here, sorry."));
    }
    join_target(app, core, target).await?;

    let mut tracks = tracks;
    if let Some(from) = source.as_deref() {
        let from: Arc<str> = Arc::from(from);
        for track in &mut tracks {
            // A song may say already where it came from (whose request it was).
            track.from.get_or_insert_with(|| from.clone());
        }
    }
    let count = tracks.len();
    let first = tracks[0].clone();
    let result = match placement {
        Placement::Now => core.engine.play_now(tracks),
        Placement::Next => core.engine.enqueue(tracks, true),
        Placement::End => core.engine.enqueue(tracks, false),
    };

    let mut text = if count == 1 {
        let song = format!(
            "**[{}]({})** by {}",
            escape_md(&first.title),
            first.url(),
            escape_md(&first.artists_joined())
        );
        if result.started {
            format!("{} {song}", personality::now_starting())
        } else {
            let place = if result.position == 1 {
                "up next".to_string()
            } else {
                format!("#{} in the queue", result.position)
            };
            format!("{} {song} · {place}", personality::queued())
        }
    } else {
        format!(
            "{} Added **{count} songs** from {}.",
            personality::queued(),
            source.as_deref().unwrap_or("that link")
        )
    };
    if let Some(note) = note {
        text.push_str(&format!("\n-# {note}"));
    }
    if let Some(mode) = result.left_mode {
        text.push_str(&format!(
            "\n-# {mode} is off now; this is the Discord queue."
        ));
    }
    let cover = if count == 1 {
        first.cover_thumb_url.as_deref()
    } else {
        None
    };
    Ok(cards::toast(&app.icons, &text, cover, color::SUCCESS))
}

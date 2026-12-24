//! Finding songs by name: the searches, kept for a moment, and what's
//! suggested as you type.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use anyhow::Result;
use parking_lot::Mutex;
use twilight_interactions::command::{AutocompleteValue, CommandInputData, CommandModel};
use twilight_model::application::{
    command::{CommandOptionChoice, CommandOptionChoiceValue},
    interaction::{Interaction, InteractionData},
};

use super::play::PICKER_RESULTS;
use crate::{
    discord::{App, Core, friends, interact::Ix, library, lyrics, mixes, requests, scenes, stats},
    spotify::{
        Lookup, parse_lookup,
        web::{SearchItem, SearchKind},
    },
    taste::{self, Known},
    track::TrackInfo,
    util::{fmt_ms, truncate},
};

#[derive(CommandModel)]
#[command(autocomplete = true)]
pub struct PlayComplete {
    song: AutocompleteValue<String>,
}

type SearchHits = Arc<Vec<TrackInfo>>;

/// Search results are cached briefly; autocomplete fires on every keystroke.
static SEARCH_CACHE: LazyLock<Mutex<HashMap<String, (Instant, SearchHits)>>> =
    LazyLock::new(Default::default);
const SEARCH_CACHE_TTL: Duration = Duration::from_secs(120);

pub async fn search(core: &Core, query: &str) -> Result<SearchHits> {
    let key = query.trim().to_lowercase();
    if let Some((at, hits)) = SEARCH_CACHE.lock().get(&key)
        && at.elapsed() < SEARCH_CACHE_TTL
    {
        return Ok(hits.clone());
    }
    let hits = Arc::new(core.spotify.web.search_tracks(query, 10).await?);
    let mut cache = SEARCH_CACHE.lock();
    if cache.len() > 200 {
        cache.retain(|_, (at, _)| at.elapsed() < SEARCH_CACHE_TTL);
    }
    cache.insert(key, (Instant::now(), hits.clone()));
    Ok(hits)
}

pub fn choice(name: String, value: String) -> CommandOptionChoice {
    CommandOptionChoice {
        name: truncate(&name, 100),
        name_localizations: None,
        value: CommandOptionChoiceValue::String(value),
    }
}

pub async fn autocomplete(app: Arc<App>, interaction: Interaction) {
    let ix = Ix::new(app, &interaction);
    let Some(InteractionData::ApplicationCommand(data)) = interaction.data else {
        return;
    };
    // Your recent plays are suggested to you and co-DJs only.
    let recent = ix.access() >= friends::Access::Queue;
    let choices = if ix.access() < friends::command_needs(&data.name) {
        Vec::new()
    } else if data.name == "request" {
        requests::suggestions(&ix.app, CommandInputData::from(*data)).await
    } else if data.name == "mix" {
        mixes::autocomplete(&ix.app, &data)
    } else if data.name == "stats" {
        mixes::focused(&data.options)
            .map(|(option, typed)| stats::day_suggestions(&ix.app, option, typed))
            .unwrap_or_default()
    } else if data.name == "scene" {
        scenes::autocomplete(&ix.app, &data).await
    } else if data.name == "lyrics" {
        lyrics::suggestions(&ix.app, CommandInputData::from(*data), recent).await
    } else if data.name == "play" {
        match PlayComplete::from_interaction(CommandInputData::from(*data)) {
            Ok(PlayComplete {
                song: AutocompleteValue::Focused(partial),
            }) => song_suggestions(&ix.app, &partial, recent).await,
            _ => Vec::new(),
        }
    } else {
        let name = data.name.clone();
        library::autocomplete(&ix.app, &name, *data).await
    };
    let _ = ix.autocomplete(choices).await;
}

/// Songs matching what's typed so far; with nothing typed, your recent
/// plays when `recent` allows.
pub async fn song_suggestions(app: &App, partial: &str, recent: bool) -> Vec<CommandOptionChoice> {
    let Some(core) = app.core.get() else {
        return vec![choice(
            "Log in to Spotify first (check your DMs)".into(),
            "login".into(),
        )];
    };
    let partial = partial.trim();

    if partial.is_empty() {
        if !recent {
            return Vec::new();
        }
        // Nothing typed yet: offer recent plays.
        let mut seen = HashSet::new();
        return app
            .store
            .recent_history(50)
            .into_iter()
            .filter(|e| seen.insert(e.uri.clone()))
            .take(10)
            .map(|e| choice(format!("↺ {} — {}", e.title, e.artists), e.uri))
            .collect();
    }

    // A link: offer it back without the tracking junk.
    let link = match parse_lookup(partial) {
        Lookup::Text(_) => None,
        Lookup::Elsewhere(link) => Some((format!("🔗 {}: ", link.service.label()), link.url)),
        _ => Some((
            "🔗 ".to_string(),
            partial.split('?').next().unwrap_or(partial).to_string(),
        )),
    };
    if let Some((label, link)) = link {
        // Discord takes 100 characters. A longer link is sent as it was typed.
        if link.chars().count() > 100 {
            return Vec::new();
        }
        return vec![choice(format!("{label}{link}"), link)];
    }

    let known = if recent {
        known_songs(app).await
    } else {
        Arc::default()
    };
    // Songs you've played before come first, the most played on top.
    let yours = taste::matching(&known, partial, KNOWN_SUGGESTIONS);
    let mut choices: Vec<CommandOptionChoice> = yours
        .iter()
        .map(|song| {
            let plays = match song.plays {
                1 => "1 play".to_string(),
                n => format!("{n} plays"),
            };
            choice(
                format!(
                    "↺ {} — {} · {plays}",
                    truncate(&song.title, 50),
                    truncate(&song.artists, 30)
                ),
                song.uri.clone(),
            )
        })
        .collect();
    match search(core, partial).await {
        Ok(hits) => choices.extend(
            hits.iter()
                .filter(|t| {
                    !yours.iter().any(|song| {
                        song.uri == t.spotify_uri()
                            || (song.title == t.title && song.artists == t.artists_joined())
                    })
                })
                .map(|t| {
                    choice(
                        format!(
                            "{} — {} · {}",
                            t.title,
                            t.artists_joined(),
                            fmt_ms(t.duration_ms as u64)
                        ),
                        t.spotify_uri(),
                    )
                }),
        ),
        Err(e) => tracing::debug!("autocomplete search failed: {e:#}"),
    }
    // Discord takes 25 at most.
    choices.truncate(25);
    choices
}

/// How many songs from your history go before Spotify's results.
const KNOWN_SUGGESTIONS: usize = 5;

/// Every song in your history. Kept for a minute, since suggestions are
/// asked for on every keystroke.
async fn known_songs(app: &App) -> Arc<Vec<Known>> {
    type Cached = Option<(Instant, Arc<Vec<Known>>)>;
    static KNOWN: Mutex<Cached> = Mutex::new(None);
    if let Some((at, songs)) = KNOWN.lock().as_ref()
        && at.elapsed() < Duration::from_secs(60)
    {
        return songs.clone();
    }
    let store = app.store.clone();
    let songs = tokio::task::spawn_blocking(move || taste::known_songs(&store.all_history()))
        .await
        .unwrap_or_default();
    let songs = Arc::new(songs);
    *KNOWN.lock() = Some((Instant::now(), songs.clone()));
    songs
}

type ItemHits = Arc<Vec<SearchItem>>;

/// Album, playlist and artist searches for the search card's tabs.
type ItemKey = (String, &'static str);
static ITEM_CACHE: LazyLock<Mutex<HashMap<ItemKey, (Instant, ItemHits)>>> =
    LazyLock::new(Default::default);

pub async fn search_items(core: &Core, query: &str, kind: SearchKind) -> Result<ItemHits> {
    let key = (query.trim().to_lowercase(), kind.key());
    if let Some((at, hits)) = ITEM_CACHE.lock().get(&key)
        && at.elapsed() < SEARCH_CACHE_TTL
    {
        return Ok(hits.clone());
    }
    let hits = Arc::new(
        core.spotify
            .web
            .search(query, kind, PICKER_RESULTS as u8)
            .await?,
    );
    let mut cache = ITEM_CACHE.lock();
    if cache.len() > 200 {
        cache.retain(|_, (at, _)| at.elapsed() < SEARCH_CACHE_TTL);
    }
    cache.insert(key, (Instant::now(), hits.clone()));
    Ok(hits)
}

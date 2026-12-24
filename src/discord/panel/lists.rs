//! The queue card and the history card.

use twilight_model::channel::message::{Component, component::ButtonStyle};

use crate::{
    discord::{
        cards::{self, Btn},
        icons::{Icon, Icons},
    },
    engine::{QueueView, Repeat, Status},
    store::HistoryEntry,
    util::{escape_md, fmt_duration_words, fmt_ms, truncate},
};

const QUEUE_PAGE_SIZE: usize = 10;

/// The queue card's page (0-based) that shows upcoming position `pos`.
pub fn queue_page_of(pos: usize) -> usize {
    pos.saturating_sub(1) / QUEUE_PAGE_SIZE
}

/// Songs shown by /history.
pub const HISTORY_SIZE: usize = 15;
/// Of those, the newest few shown with their covers.
const HISTORY_COVERS: usize = 5;

/// The queue, ten songs a page. `selected` is a 1-based queue position whose
/// actions (play now, move to top, remove) are shown.
pub fn queue_card(
    icons: &Icons,
    accent: u32,
    view: &QueueView,
    page: usize,
    selected: Option<usize>,
) -> Component {
    let pages = view.upcoming.len().div_ceil(QUEUE_PAGE_SIZE).max(1);
    let page = page.min(pages - 1);

    let now = match &view.current {
        Some(t) if view.status != Status::Idle => cards::text_with_cover(
            format!(
                "-# QUEUE\n**Now:** [{}]({}) · {} `{}`",
                escape_md(&truncate(&t.title, 60)),
                t.url(),
                escape_md(&truncate(&t.artists_joined(), 40)),
                fmt_ms(t.duration_ms as u64)
            ),
            t.cover_thumb_url.as_deref(),
        ),
        _ => cards::text("-# QUEUE\n**Now:** nothing"),
    };

    let list: Vec<String> = if view.upcoming.is_empty() {
        vec!["The queue is empty. Add songs with `/play`.".to_string()]
    } else {
        view.upcoming
            .iter()
            .enumerate()
            .skip(page * QUEUE_PAGE_SIZE)
            .take(QUEUE_PAGE_SIZE)
            .map(|(i, t)| {
                format!(
                    "`{:>2}` **{}** · {} `{}`",
                    i + 1,
                    escape_md(&truncate(&t.title, 50)),
                    escape_md(&truncate(&t.artists_joined(), 32)),
                    fmt_ms(t.duration_ms as u64)
                )
            })
            .collect()
    };

    let total: u64 = view.upcoming.iter().map(|t| t.duration_ms as u64).sum();
    let mut footer = format!(
        "-# Page {} of {} · {} songs · {}",
        page + 1,
        pages,
        view.upcoming.len(),
        fmt_duration_words(total)
    );
    if view.repeat != Repeat::Off {
        footer.push_str(&format!(" · Repeat {}", view.repeat.label()));
    }

    let mut components = vec![now, cards::divider()];
    components.extend(cards::text_blocks(list));
    components.push(cards::text(footer));

    if !view.upcoming.is_empty() {
        let options = view
            .upcoming
            .iter()
            .enumerate()
            .skip(page * QUEUE_PAGE_SIZE)
            .take(QUEUE_PAGE_SIZE)
            .map(|(i, t)| {
                let mut option = cards::option(
                    truncate(&format!("{}. {}", i + 1, t.title), 100),
                    format!("{}:{}", i + 1, t.base62()),
                    Some(truncate(&t.artists_joined(), 100)),
                    None,
                );
                option.default = selected == Some(i + 1);
                option
            })
            .collect();
        components.push(cards::row(vec![cards::select(
            &format!("loski:qsel:{page}"),
            "Pick a song to play, move or remove",
            false,
            options,
        )]));
    }

    let chosen = selected.and_then(|pos| Some((pos, view.upcoming.get(pos.checked_sub(1)?)?)));
    if let Some((pos, track)) = chosen {
        let target = format!("{pos}:{}:{page}", track.base62());
        components.push(cards::text(format!(
            "-# SELECTED\n`{pos}` **{}** · {}",
            escape_md(&truncate(&track.title, 60)),
            escape_md(&truncate(&track.artists_joined(), 40))
        )));
        let last = view.upcoming.len();
        components.push(cards::row(vec![
            Btn::icon(&format!("loski:qact:play:{target}"), Icon::Play)
                .with_label("Play now")
                .style(ButtonStyle::Primary)
                .build(icons),
            Btn::icon(&format!("loski:qact:top:{target}"), Icon::PlayNext)
                .with_label("Play next")
                .disabled(pos == 1)
                .build(icons),
            // One step at a time; the song stays picked for the next press.
            Btn::icon(&format!("loski:qact:up:{target}"), Icon::MoveUp)
                .disabled(pos == 1)
                .build(icons),
            Btn::icon(&format!("loski:qact:down:{target}"), Icon::MoveDown)
                .disabled(pos == last)
                .build(icons),
            Btn::label(&format!("loski:qact:to:{target}"), "Move to…")
                .disabled(last < 2)
                .build(icons),
        ]));
        components.push(cards::row(vec![
            Btn::label(&format!("loski:qact:del:{target}"), "Remove")
                .style(ButtonStyle::Danger)
                .build(icons),
            Btn::label(&format!("loski:qpage:{page}"), "Back").build(icons),
        ]));
    }

    let mut buttons = Vec::new();
    if pages > 1 {
        // Marked, as "Back" above can lead to the same page and Discord
        // turns down a card where two buttons share an id.
        buttons.push(
            Btn::icon(
                &format!("loski:qpage:{}:prev", page.saturating_sub(1)),
                Icon::Left,
            )
            .disabled(page == 0)
            .build(icons),
        );
        buttons.push(
            Btn::icon(&format!("loski:qpage:{}:next", page + 1), Icon::Right)
                .disabled(page + 1 >= pages)
                .build(icons),
        );
    }
    buttons.push(
        Btn::icon(&format!("loski:qshuffle:{page}"), Icon::Shuffle)
            .with_label("Shuffle")
            .disabled(view.upcoming.len() < 2)
            .build(icons),
    );
    let dedupe = match view.duplicates {
        0 => None,
        1 => Some("Remove 1 repeat".to_string()),
        n => Some(format!("Remove {n} repeats")),
    };
    buttons.push(
        Btn::icon("loski:qsavemix", Icon::Add)
            .with_label("Save as mix")
            .disabled(view.upcoming.is_empty() && view.current.is_none())
            .build(icons),
    );
    buttons.push(Btn::label("loski:qclose", "Close").build(icons));
    if let Some(label) = &dedupe {
        buttons.push(Btn::label(&format!("loski:qdedupe:{page}"), label).build(icons));
    }
    // Five buttons fit on a row.
    for row in buttons.chunks(5) {
        components.push(cards::row(row.to_vec()));
    }
    cards::card(Some(accent), components)
}

/// Recent plays, newest first, with a menu to play one again. `selected`
/// is the Spotify id picked in that menu.
pub fn history_card(
    icons: &Icons,
    accent: u32,
    entries: &[HistoryEntry],
    selected: Option<&str>,
    search: Option<(&str, usize)>,
) -> Component {
    let heading = match search {
        Some((about, total)) => format!(
            "{} **History** · {about}\n-# {} match, newest first",
            icons.md(Icon::History),
            if total == 1 {
                "1 play".to_string()
            } else {
                format!("{total} plays")
            }
        ),
        None => format!("{} **Recently played**", icons.md(Icon::History)),
    };
    if entries.is_empty() {
        let empty = if search.is_some() {
            "Nothing matches. Try fewer words, or a longer stretch of time."
        } else {
            "Nothing yet. Songs show up here once they've played for 30 seconds."
        };
        return cards::card(
            Some(accent),
            vec![cards::text(format!("{heading}\n{empty}"))],
        );
    }

    // The newest few with their covers, like the panel's up next; the
    // rest as plain lines so the card stays short.
    let mut components = vec![cards::text(heading)];
    let (recent, older) = entries.split_at(entries.len().min(HISTORY_COVERS));
    for entry in recent {
        let line = format!(
            "**[{}](https://open.spotify.com/track/{})**\n-# {} · <t:{}:R>",
            escape_md(&truncate(&entry.title, 60)),
            entry.track_id(),
            escape_md(&truncate(&entry.artists, 48)),
            entry.played_at
        );
        components.push(cards::text_with_cover(line, entry.cover.as_deref()));
    }
    if !older.is_empty() {
        let lines = older.iter().map(|entry| {
            format!(
                "-# <t:{}:R> · [{}](https://open.spotify.com/track/{}) · {}",
                entry.played_at,
                escape_md(&truncate(&entry.title, 50)),
                entry.track_id(),
                escape_md(&truncate(&entry.artists, 32))
            )
        });
        components.push(cards::gap());
        components.extend(cards::text_blocks(lines));
    }

    // Each song once in the menu, even if you played it a few times.
    let mut seen = std::collections::HashSet::new();
    let songs: Vec<&HistoryEntry> = entries
        .iter()
        .filter(|e| seen.insert(e.track_id()))
        .collect();
    let options = songs
        .iter()
        .map(|e| {
            let mut option = cards::option(
                truncate(&e.title, 100),
                e.track_id(),
                Some(truncate(&e.artists, 100)),
                None,
            );
            option.default = selected == Some(e.track_id());
            option
        })
        .collect();
    components.push(cards::row(vec![cards::select(
        "loski:hsel",
        "Play one of these again",
        false,
        options,
    )]));

    let chosen = selected.and_then(|id| songs.iter().find(|e| e.track_id() == id));
    match chosen {
        Some(entry) => {
            let id = entry.track_id();
            components.push(cards::text(format!(
                "-# SELECTED\n**{}** · {}",
                escape_md(&truncate(&entry.title, 60)),
                escape_md(&truncate(&entry.artists, 40))
            )));
            components.push(cards::row(vec![
                Btn::icon(&format!("loski:hgo:now:{id}"), Icon::Play)
                    .with_label("Play now")
                    .style(ButtonStyle::Primary)
                    .build(icons),
                Btn::icon(&format!("loski:hgo:next:{id}"), Icon::PlayNext)
                    .with_label("Play next")
                    .build(icons),
                Btn::icon(&format!("loski:hgo:end:{id}"), Icon::Add)
                    .with_label("Add to queue")
                    .build(icons),
                Btn::label("loski:hback", "Back").build(icons),
            ]));
        }
        None => components.push(cards::row(vec![
            Btn::label("loski:qclose", "Close").build(icons),
        ])),
    }
    cards::card(Some(accent), components)
}

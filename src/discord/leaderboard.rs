//! The weekly leaderboard: who listened most in a server, and to what. Once
//! you pick a channel for it on the Friends card, last week's goes up there
//! every Monday morning; `/leaderboard` shows the week so far. It's off
//! until you do, since it shows everyone what you all listen to.

use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::Result;
use chrono::{DateTime, Datelike, Days, NaiveDate, Timelike};
use chrono_tz::Tz;
use futures::future::join_all;
use twilight_interactions::command::{CommandModel, CommandOption, CreateCommand, CreateOption};
use twilight_model::{
    channel::message::{AllowedMentions, Component},
    http::attachment::Attachment,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::{
    App, LONG_SECS, badges, cards, commands,
    icons::{Icon, Icons},
    interact::Ix,
    oops,
    stats::{
        compared_short, days_span, drawn_artists, drawn_songs, fetch_cover, moved_words, now,
        plural, short_duration, top_covers,
    },
};
use crate::{
    genres::GenreMap,
    picture::{self, BoardPerson, BoardPicture},
    stats::{self, Moved, Range, Stats},
    store::HistoryEntry,
    util::{escape_md, fmt_duration_words, truncate},
};

/// The Monday of the last week that's been dealt with.
const MARKER: &str = "board_week";
/// When it goes up on Monday, where you are.
const POST_HOUR: u32 = 9;
/// Listeners on the picture, and in words.
const DRAWN: usize = 5;
const LISTED: usize = 10;

#[derive(CommandOption, CreateOption)]
pub enum BoardWeek {
    #[option(name = "This week so far", value = "this")]
    This,
    #[option(name = "Last week", value = "last")]
    Last,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "leaderboard",
    desc = "Who listened most in this server this week, and to what"
)]
pub struct LeaderboardCmd {
    /// Which week (this one if you leave it out)
    week: Option<BoardWeek>,
}

/// Someone on the leaderboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: u64,
    pub listened_ms: u64,
    pub plays: u32,
    /// How their place changed since the week before; None when nobody
    /// listened then.
    pub moved: Option<Moved>,
}

pub struct Board {
    /// Everything that played that week with someone there.
    pub stats: Stats,
    pub people: Vec<Person>,
}

fn monday_of(day: NaiveDate) -> NaiveDate {
    day - Days::new(day.weekday().num_days_from_monday().into())
}

/// Who listened from `first` to `last`, most first: id, time and plays.
fn ranked(
    history: &[HistoryEntry],
    first: NaiveDate,
    last: NaiveDate,
    owner: u64,
    tz: Tz,
) -> Vec<(u64, u64, u32)> {
    let mut people: HashMap<u64, (u64, u32)> = HashMap::new();
    for entry in history {
        let day = DateTime::from_timestamp(entry.played_at, 0)
            .map(|at| at.with_timezone(&tz).date_naive());
        if !day.is_some_and(|day| day >= first && day <= last) {
            continue;
        }
        let you = (!entry.without_you).then_some(owner);
        for id in entry.with.iter().copied().chain(you) {
            let person = people.entry(id).or_default();
            person.0 += stats::listened(entry);
            person.1 += 1;
        }
    }
    let mut people: Vec<_> = people
        .into_iter()
        .map(|(id, (ms, plays))| (id, ms, plays))
        .collect();
    people.sort_by_key(|&(id, ms, plays)| (std::cmp::Reverse((ms, plays)), id));
    people
}

/// The leaderboard of the week that starts on `monday`. `history` is what
/// played in that server.
pub fn board(
    history: &[HistoryEntry],
    monday: NaiveDate,
    owner: u64,
    now: DateTime<Tz>,
    genres: &GenreMap,
) -> Board {
    let sunday = monday + Days::new(6);
    let week = Range::Days {
        first: monday,
        last: sunday,
    };
    let tz = now.timezone();
    let before = ranked(
        history,
        monday - Days::new(7),
        monday - Days::new(1),
        owner,
        tz,
    );
    let people = ranked(history, monday, sunday, owner, tz)
        .into_iter()
        .enumerate()
        .map(|(place, (id, listened_ms, plays))| Person {
            id,
            listened_ms,
            plays,
            moved: (!before.is_empty())
                .then(|| Moved::between(before.iter().position(|p| p.0 == id), place)),
        })
        .collect();
    Board {
        stats: stats::compute(history, week, now, genres),
        people,
    }
}

/// Last week's Monday, when its leaderboard hasn't gone up yet. `last` is
/// the Monday of the week dealt with before.
fn due(now: DateTime<Tz>, last: Option<&str>) -> Option<NaiveDate> {
    let today = now.date_naive();
    let monday = monday_of(today);
    if today == monday && now.hour() < POST_HOUR {
        return None;
    }
    let week = monday - Days::new(7);
    (last != Some(week.to_string().as_str())).then_some(week)
}

/// Turns the leaderboard on in `channel` (or off). The first one goes up
/// next Monday; the weeks before stay as they were.
pub fn set_channel(app: &App, place: Option<(Id<GuildMarker>, Id<ChannelMarker>)>) {
    if place.is_some() {
        let last_week = monday_of(now(app).date_naive()) - Days::new(7);
        app.store.write_marker(MARKER, &last_week.to_string());
    }
    app.update_prefs(|p| p.board_in = place.map(|(guild, channel)| (guild.get(), channel.get())));
}

async fn read(app: &App, guild: Id<GuildMarker>, monday: NaiveDate) -> Result<Board> {
    // Songs from before the server was noted down can only be this one's
    // when there's no other.
    let only = app.cache.iter().guilds().count() <= 1;
    let (store, now, known) = (app.store.clone(), now(app), app.genres.known());
    let owner = app.owner_id().get();
    let board = tokio::task::spawn_blocking(move || {
        let mut history = store.all_history();
        history.retain(|e| e.guild.map_or(only, |g| g == guild.get()));
        board(&history, monday, owner, now, &known)
    })
    .await?;
    Ok(board)
}

/// "DEC 14–20"
fn dates(stats: &Stats) -> String {
    days_span(stats.first_day, stats.last_day).to_uppercase()
}

/// The leaderboard, with `picture` as its image, or in words without one.
/// `names` go with `board.people`.
pub fn board_card(
    icons: &Icons,
    board: &Board,
    names: &[String],
    picture: Option<&str>,
) -> Component {
    let stats = &board.stats;
    let so_far = stats.last_day >= stats.today;
    let title = format!(
        "{} **{}**\n-# {}",
        icons.md(Icon::Stats),
        if so_far {
            "This week so far"
        } else {
            "The week's leaderboard"
        },
        dates(stats)
    );
    if board.people.is_empty() {
        return cards::card(
            Some(cards::color::BRAND),
            vec![cards::text(format!(
                "{title}\nNobody listened {}. `/play` something in a call and you're on the board.",
                if so_far { "yet" } else { "that week" }
            ))],
        );
    }
    let line = |(place, (person, name)): (usize, (&Person, &String))| {
        format!(
            "`{}` **{}** · {} · {}{}",
            place + 1,
            escape_md(&truncate(name, 32)),
            fmt_duration_words(person.listened_ms),
            plural(person.plays, "play", "plays"),
            moved_words(person.moved)
        )
    };
    let lines: Vec<String> = board
        .people
        .iter()
        .zip(names)
        .enumerate()
        .take(LISTED)
        .map(line)
        .collect();
    let mut parts = vec![cards::text(title)];
    match picture {
        Some(url) => {
            let top: Vec<String> = names
                .iter()
                .zip(&board.people)
                .take(DRAWN)
                .map(|(name, p)| format!("{name} {}", fmt_duration_words(p.listened_ms)))
                .collect();
            parts.push(cards::image(
                url,
                &truncate(&format!("Top listeners: {}", top.join(", ")), 1000),
            ));
            // The ones who didn't fit on the picture.
            if lines.len() > DRAWN {
                parts.push(cards::text(lines[DRAWN..].join("\n")));
            }
        }
        None => {
            parts.push(cards::text(lines.join("\n")));
            if let Some(song) = stats.top_songs.first() {
                parts.push(cards::text(format!(
                    "-# TOP SONG\n[**{}**](https://open.spotify.com/track/{}) by {} · {}",
                    escape_md(&truncate(&song.title, 80)),
                    song.track_id(),
                    escape_md(&truncate(&song.artists, 60)),
                    plural(song.plays, "play", "plays")
                )));
            }
        }
    }
    cards::card(Some(cards::color::BRAND), parts)
}

/// The card for `board`, with its picture.
async fn present(app: &App, guild: Id<GuildMarker>, board: &Board) -> (Component, Vec<Attachment>) {
    let people = board.people.iter().take(LISTED);
    let known = join_all(people.map(|p| badges::who(app, Some(guild), Id::new(p.id)))).await;
    let names: Vec<String> = known.iter().map(|(name, _)| name.clone()).collect();
    // A slow picture isn't worth waiting for; the card has it all in words.
    let jpeg = tokio::time::timeout(Duration::from_secs(12), draw(app, board, known))
        .await
        .ok()
        .flatten();
    let reference = format!("attachment://{}", picture::BOARD_FILENAME);
    let card = board_card(
        &app.icons,
        board,
        &names,
        jpeg.as_ref().map(|_| reference.as_str()),
    );
    let files = jpeg
        .into_iter()
        .map(|bytes| Attachment::from_bytes(picture::BOARD_FILENAME.to_string(), bytes, 1))
        .collect();
    (card, files)
}

async fn draw(app: &App, board: &Board, known: Vec<(String, String)>) -> Option<Vec<u8>> {
    let stats = &board.stats;
    let most = board.people.first()?.listened_ms.max(1);
    let avatars = known
        .iter()
        .take(DRAWN)
        .map(|(_, avatar)| fetch_cover(&app.web, Some(avatar.clone())));
    let (avatars, covers) = tokio::join!(join_all(avatars), top_covers(app, stats));
    let so_far = stats.last_day >= stats.today;
    let mut chips = Vec::new();
    if !so_far {
        // Half a week against a whole one says nothing.
        chips.extend(compared_short(stats));
    }
    if let Some((genre, _)) = stats.top_genres.first() {
        chips.push(format!("Mostly {genre}"));
    }
    if let Some((day, _)) = stats.best_day {
        chips.push(format!("Best day: {}", day.format("%A")));
    }
    let picture = BoardPicture {
        kicker: if so_far {
            format!("THIS WEEK · {}", dates(stats))
        } else {
            format!("LAST WEEK · {}", dates(stats))
        },
        mark: picture::signature(&app.name()),
        headline: short_duration(stats.listened_ms),
        subline: format!(
            "of music · {} · {} · {}",
            plural(stats.plays, "play", "plays"),
            plural(stats.songs as u64, "song", "songs"),
            plural(board.people.len() as u64, "listener", "listeners"),
        ),
        chips,
        people: board
            .people
            .iter()
            .zip(known)
            .zip(avatars)
            .map(|((person, (name, _)), avatar)| BoardPerson {
                name,
                time: short_duration(person.listened_ms),
                share: person.listened_ms as f32 / most as f32,
                avatar,
                moved: person.moved,
            })
            .collect(),
        songs: drawn_songs(stats, covers),
        artists: drawn_artists(stats),
    };
    tokio::task::spawn_blocking(move || picture::render_board(&picture))
        .await
        .ok()
}

pub async fn leaderboard(ix: &Ix, cmd: LeaderboardCmd) -> Result<()> {
    let app = &ix.app;
    let guild = commands::guild(ix)?;
    let on = app
        .prefs()
        .board_in
        .is_some_and(|(server, _)| server == guild.get());
    if !on && !ix.is_owner() {
        return Err(oops("The leaderboard isn't on in this server."));
    }
    ix.defer().await?;
    let this_week = monday_of(now(app).date_naive());
    let monday = match cmd.week {
        Some(BoardWeek::Last) => this_week - Days::new(7),
        Some(BoardWeek::This) | None => this_week,
    };
    let board = read(app, guild, monday).await?;
    let (card, files) = present(app, guild, &board).await;
    ix.reply_files(vec![card], &files).await?;
    ix.delete_later(LONG_SECS * 2);
    Ok(())
}

/// Checks every hour whether last week's leaderboard still has to go up:
/// on Monday morning, or later in the week if Loski was off then.
pub async fn board_loop(app: Arc<App>) {
    // In case the marker can't be written: never the same week twice.
    let mut posted = None;
    loop {
        if let Err(e) = post_if_due(&app, &mut posted).await {
            tracing::warn!("couldn't make the leaderboard: {e:#}");
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

async fn post_if_due(app: &App, posted: &mut Option<NaiveDate>) -> Result<()> {
    let place = app.prefs().board_in;
    let Some((guild, channel)) = place.and_then(|(guild, channel)| {
        Some((
            Id::<GuildMarker>::new_checked(guild)?,
            Id::<ChannelMarker>::new_checked(channel)?,
        ))
    }) else {
        return Ok(());
    };
    let last = app.store.read_marker(MARKER);
    let Some(monday) = due(now(app), last.as_deref()).filter(|m| *posted != Some(*m)) else {
        return Ok(());
    };
    let board = read(app, guild, monday).await?;
    if !board.people.is_empty() {
        let (card, files) = present(app, guild, &board).await;
        let sent = app
            .http
            .create_message(channel)
            .flags(cards::V2)
            // Names only; nobody gets a ping.
            .allowed_mentions(Some(&AllowedMentions::default()))
            .attachments(&files)
            .components(&[card])
            .await;
        if let Err(e) = sent {
            tracing::warn!("couldn't post the leaderboard: {e}");
            app.alert(
                "board",
                &format!(
                    "I couldn't post the week's leaderboard in <#{channel}>. Check that I can see that channel, send messages and attach files there, or pick another one in Settings → Friends."
                ),
            )
            .await;
            return Ok(());
        }
        app.all_clear("board", "The week's leaderboard is up.")
            .await;
        tracing::info!("Posted the leaderboard for the week of {monday}");
    }
    *posted = Some(monday);
    app.store.write_marker(MARKER, &monday.to_string());
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    const OWNER: u64 = 1;

    fn at(day: u32, hour: u32) -> DateTime<Tz> {
        chrono_tz::Europe::Bucharest
            .with_ymd_and_hms(2026, 12, day, hour, 0, 0)
            .unwrap()
    }

    fn entry(day: u32, hour: u32, minutes: u64, with: &[u64], without_you: bool) -> HistoryEntry {
        HistoryEntry {
            played_at: at(day, hour).timestamp(),
            uri: "spotify:track:a".into(),
            title: "A".into(),
            artists: "B".into(),
            artist_list: vec!["B".into()],
            cover: None,
            listened_ms: Some(minutes * 60_000),
            with: with.to_vec(),
            requested_by: None,
            without_you,
            guild: Some(5),
        }
    }

    #[test]
    fn ranks_who_was_there_and_how_they_moved() {
        // Dec 14, 2026 is a Monday.
        let monday = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let history = [
            // The week before: you first, then 7.
            entry(8, 20, 30, &[], false),
            entry(9, 20, 10, &[7], false),
            // Sunday night still belongs to it.
            entry(13, 23, 1, &[], false),
            // That week: 7 stayed on without you, 8 is new.
            entry(14, 0, 10, &[7], false),
            entry(17, 21, 20, &[7], true),
            entry(20, 23, 5, &[7, 8], true),
            // And the Monday after isn't in it.
            entry(21, 0, 500, &[8], false),
        ];
        let board = board(&history, monday, OWNER, at(23, 12), &GenreMap::new());
        let people: Vec<_> = board
            .people
            .iter()
            .map(|p| (p.id, p.listened_ms / 60_000, p.plays, p.moved))
            .collect();
        assert_eq!(
            people,
            [
                (7, 35, 3, Some(Moved::Up(1))),
                (OWNER, 10, 1, Some(Moved::Down(1))),
                (8, 5, 1, Some(Moved::New)),
            ]
        );
        assert_eq!(board.stats.plays, 3);
        assert_eq!(board.stats.before().map(|b| b.plays), Some(3));
    }

    #[test]
    fn goes_up_once_a_week_from_monday_morning() {
        let week = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        // Monday the 21st: not at night, but from nine.
        assert_eq!(due(at(21, 8), Some("2026-12-07")), None);
        assert_eq!(due(at(21, 9), Some("2026-12-07")), Some(week));
        assert_eq!(due(at(21, 10), Some("2026-12-14")), None);
        // Loski was off on Monday: it goes up when it's back.
        assert_eq!(due(at(24, 3), Some("2026-12-07")), Some(week));
        assert_eq!(due(at(27, 23), Some("2026-12-14")), None);
        assert_eq!(monday_of(at(20, 23).date_naive()), week);
        assert_eq!(monday_of(week), week);
    }
}

//! Questions about the music, asked out loud ("Loski, who sings this?"):
//! what to say in the call, and in its chat.

use std::sync::Arc;

use anyhow::Result;
use chrono::Datelike;

use super::{App, Core, oops};
use crate::{
    engine::Snapshot,
    speech::Question,
    store::HistoryEntry,
    talk,
    track::TrackInfo,
    util::{escape_md, fmt_duration_words, fmt_ms},
};

/// An answer, for the chat and to say out loud.
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub chat: String,
    pub say: String,
}

fn answer(chat: impl Into<String>, say: impl Into<String>) -> Answer {
    Answer {
        chat: chat.into(),
        say: say.into(),
    }
}

/// Answers `user`'s question.
pub async fn about(app: &Arc<App>, core: &Core, user: u64, asked: Question) -> Result<Answer> {
    let now = core.engine.snapshot();
    let playing = || {
        core.engine
            .current_track()
            .ok_or_else(|| oops("nothing's playing."))
    };
    Ok(match asked {
        Question::Artist => artist(&*playing()?),
        Question::Album => album(&*playing()?),
        Question::Year => {
            let this_year = chrono::Utc::now().with_timezone(&app.timezone()).year();
            year(&*playing()?, this_year)
        }
        Question::Length => length(&*playing()?, now.position_ms),
        Question::Next => next(&now),
        Question::Before => {
            let song = core
                .engine
                .previous_track()
                .ok_or_else(|| oops("nothing played before this one."))?;
            let (chat, say) = named(&song);
            answer(format!("that was {chat}."), format!("That was {say}."))
        }
        Question::AskedBy => {
            let song = playing()?;
            let friend = song.requested_by.map(|by| {
                app.room
                    .name_of(by)
                    .unwrap_or_else(|| "a friend".to_string())
            });
            asked_by(&song, friend.as_deref())
        }
        Question::Plays => {
            let song = playing()?;
            let store = app.store.clone();
            let history = tokio::task::spawn_blocking(move || store.all_history()).await?;
            let you = user == app.owner_id().get();
            plays(&song, heard(&history, &song, user, you))
        }
        Question::Queue => queue(&now),
    })
}

/// A song's name and who it's by, written and said.
fn named(song: &TrackInfo) -> (String, String) {
    (
        format!(
            "**{}** by {}",
            escape_md(&song.title),
            escape_md(&song.artists_joined())
        ),
        spoken_song(song),
    )
}

/// A song as it's said: its name without the extras, and who it's by.
pub fn spoken_song(song: &TrackInfo) -> String {
    let title = talk::spoken_title(&song.title);
    match song.artists.first() {
        Some(artist) => format!("{title}, by {artist}"),
        None => title.to_string(),
    }
}

fn artist(song: &TrackInfo) -> Answer {
    let said = match song.artists.as_slice() {
        [] => return answer("I don't know who it's by.", "I don't know who that is."),
        [artist] => artist.clone(),
        [artist, with @ ..] => format!("{artist}, with {}", listed(with)),
    };
    answer(
        format!("it's **{}**.", escape_md(&song.artists_joined())),
        format!("That's {said}."),
    )
}

fn album(song: &TrackInfo) -> Answer {
    let year = song.year.map(|y| format!(", from {y}")).unwrap_or_default();
    let album = talk::spoken_title(&song.album);
    if album.is_empty() {
        return answer(
            "I don't know what album it's on.",
            "I don't know what album it's on.",
        );
    }
    // Singles are albums named after their song.
    if album.eq_ignore_ascii_case(talk::spoken_title(&song.title)) {
        return answer(
            format!(
                "it's on **{}**, named after the song{year}.",
                escape_md(&song.album)
            ),
            format!("It's on a record named after the song{year}."),
        );
    }
    answer(
        format!("it's on **{}**{year}.", escape_md(&song.album)),
        format!("It's on {album}{year}."),
    )
}

fn year(song: &TrackInfo, this_year: i32) -> Answer {
    let Some(year) = song.year else {
        return answer(
            "I don't know when it came out.",
            "I don't know when it came out.",
        );
    };
    let ago = match this_year - year {
        ..=0 => ", this year".to_string(),
        1 => ", last year".to_string(),
        n => format!(", {n} years ago"),
    };
    answer(
        format!("it came out in **{year}**{ago}."),
        format!("It came out in {year}{ago}."),
    )
}

fn length(song: &TrackInfo, position_ms: u32) -> Answer {
    let left = song.duration_ms.saturating_sub(position_ms);
    answer(
        format!(
            "it's {} long, with **{}** left.",
            fmt_ms(song.duration_ms.into()),
            fmt_ms(left.into())
        ),
        format!(
            "It's {} long, with {} left.",
            spoken_time(song.duration_ms),
            spoken_time(left)
        ),
    )
}

fn next(now: &Snapshot) -> Answer {
    let Some(song) = now.up_next.first() else {
        return answer(
            "nothing's queued after this one.",
            "Nothing's queued after this one.",
        );
    };
    let (chat, say) = named(song);
    answer(format!("next up is {chat}."), format!("Next up is {say}."))
}

fn asked_by(song: &TrackInfo, friend: Option<&str>) -> Answer {
    if let Some(friend) = friend {
        return answer(
            format!("**{}** asked for it.", escape_md(friend)),
            format!("{friend} asked for it."),
        );
    }
    if song.is_filler() {
        return answer(
            "I did, to keep the music going.",
            "I did, to keep the music going.",
        );
    }
    match song.from.as_deref() {
        Some(from) => answer(
            format!("it's from {from}."),
            format!("It's from {}.", from.replace(['*', '\\'], "")),
        ),
        None => answer(
            "somebody played it by name; I didn't note who.",
            "Somebody played it by name. I didn't note who.",
        ),
    }
}

/// How often `user` heard the song: you, whenever you were in the call;
/// a friend, whenever they were.
fn heard(history: &[HistoryEntry], song: &TrackInfo, user: u64, you: bool) -> usize {
    let id = song.base62();
    history
        .iter()
        .filter(|play| play.track_id() == id)
        .filter(|play| {
            if you {
                !play.without_you
            } else {
                play.with.contains(&user)
            }
        })
        .count()
}

fn plays(song: &TrackInfo, times: usize) -> Answer {
    let title = escape_md(&song.title);
    let (chat, say) = match times {
        0 => (
            format!("this is your first time hearing **{title}** with me."),
            "This is your first time hearing it with me.".to_string(),
        ),
        1 => (
            format!("you've heard **{title}** with me once before."),
            "You've heard it with me once before.".to_string(),
        ),
        n => (
            format!("you've heard **{title}** with me {n} times before."),
            format!("You've heard it with me {n} times before."),
        ),
    };
    answer(chat, say)
}

fn queue(now: &Snapshot) -> Answer {
    match now.upcoming {
        0 => answer("the queue's empty.", "The queue's empty."),
        n => {
            let (are, songs) = if n == 1 {
                ("There's", "one song".to_string())
            } else {
                ("There are", format!("{n} songs"))
            };
            let time = spoken_time(u32::try_from(now.upcoming_ms).unwrap_or(u32::MAX));
            answer(
                format!(
                    "{songs} in the queue, {}.",
                    fmt_duration_words(now.upcoming_ms)
                ),
                format!("{are} {songs} in the queue, {time} of music."),
            )
        }
    }
}

/// "a", "a and b", "a, b and c".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [name] => name.clone(),
        [names @ .., last] => format!("{} and {last}", names.join(", ")),
    }
}

/// A stretch of time as it's said, to the second under ten minutes and to
/// the minute above: "3 minutes and 7 seconds", "an hour and 12 minutes".
fn spoken_time(ms: u32) -> String {
    let count = |n: u32, one: &str, many: &str| match n {
        1 => one.to_string(),
        n => format!("{n} {many}"),
    };
    let seconds = (ms + 500) / 1_000;
    let minutes = if seconds < 600 {
        seconds / 60
    } else {
        (seconds + 30) / 60
    };
    let (big, small) = if minutes >= 60 {
        (
            count(minutes / 60, "an hour", "hours"),
            (minutes % 60 > 0).then(|| count(minutes % 60, "a minute", "minutes")),
        )
    } else if minutes > 0 {
        let rest = if seconds < 600 { seconds % 60 } else { 0 };
        (
            count(minutes, "a minute", "minutes"),
            (rest > 0).then(|| count(rest, "a second", "seconds")),
        )
    } else {
        (count(seconds, "a second", "seconds"), None)
    };
    match small {
        Some(small) => format!("{big} and {small}"),
        None => big,
    }
}

#[cfg(test)]
mod tests {
    use librespot_core::SpotifyId;

    use super::*;

    fn song() -> TrackInfo {
        TrackInfo {
            id: SpotifyId::from_base62("2nLtzopw4rPReszdYBJU6h").unwrap(),
            title: "Numb (Live)".into(),
            artists: vec!["Linkin Park".into()],
            album: "Meteora (Bonus Edition)".into(),
            duration_ms: 187_000,
            cover_url: None,
            cover_thumb_url: None,
            explicit: false,
            year: Some(2003),
            from: None,
            requested_by: None,
        }
    }

    #[test]
    fn answers_questions_about_the_song() {
        let mut song = song();
        assert_eq!(artist(&song).say, "That's Linkin Park.");
        song.artists.extend(["Jay-Z".into(), "Queen".into()]);
        assert_eq!(
            artist(&song).say,
            "That's Linkin Park, with Jay-Z and Queen."
        );
        assert_eq!(album(&song).say, "It's on Meteora, from 2003.");
        assert_eq!(
            album(&song).chat,
            "it's on **Meteora (Bonus Edition)**, from 2003."
        );
        song.album = "Numb".into();
        assert_eq!(
            album(&song).say,
            "It's on a record named after the song, from 2003."
        );
        assert_eq!(year(&song, 2026).say, "It came out in 2003, 23 years ago.");
        assert_eq!(year(&song, 2004).say, "It came out in 2003, last year.");
        assert_eq!(year(&song, 2003).say, "It came out in 2003, this year.");
        assert_eq!(
            length(&song, 100_000).say,
            "It's 3 minutes and 7 seconds long, with a minute and 27 seconds left."
        );
        assert_eq!(
            length(&song, 100_000).chat,
            "it's 3:07 long, with **1:27** left."
        );
        song.year = None;
        assert_eq!(year(&song, 2026).say, "I don't know when it came out.");
    }

    #[test]
    fn says_who_asked_for_it() {
        let mut song = song();
        assert_eq!(asked_by(&song, Some("Ana")).say, "Ana asked for it.");
        song.from = Some("the album **Meteora**".into());
        assert_eq!(asked_by(&song, None).say, "It's from the album Meteora.");
        assert_eq!(
            asked_by(&song, None).chat,
            "it's from the album **Meteora**."
        );
        song.from = Some(crate::track::KEEPING_GOING.into());
        assert_eq!(asked_by(&song, None).say, "I did, to keep the music going.");
    }

    #[test]
    fn counts_what_each_person_heard() {
        let song = song();
        let play = |with: Vec<u64>, without_you: bool| HistoryEntry {
            played_at: 1_790_000_000,
            uri: song.spotify_uri(),
            title: song.title.clone(),
            artists: song.artists_joined(),
            artist_list: song.artists.clone(),
            cover: None,
            listened_ms: Some(187_000),
            with,
            requested_by: None,
            without_you,
            guild: None,
        };
        let mut other = play(vec![7], false);
        other.uri = "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into();
        let history = [
            play(vec![], false),
            play(vec![7], false),
            play(vec![7], true),
            other,
        ];
        assert_eq!(heard(&history, &song, 1, true), 2);
        assert_eq!(heard(&history, &song, 7, false), 2);
        assert_eq!(heard(&history, &song, 8, false), 0);
        assert_eq!(
            plays(&song, 0).say,
            "This is your first time hearing it with me."
        );
        assert_eq!(
            plays(&song, 2).say,
            "You've heard it with me 2 times before."
        );
    }

    #[test]
    fn says_stretches_of_time() {
        for (seconds, said) in [
            (1, "a second"),
            (45, "45 seconds"),
            (60, "a minute"),
            (61, "a minute and a second"),
            (200, "3 minutes and 20 seconds"),
            (3_120, "52 minutes"),
            (3_600, "an hour"),
            (7_260, "2 hours and a minute"),
        ] {
            assert_eq!(spoken_time(seconds * 1_000), said);
        }
    }
}

//! /profile: how long someone has listened with Loski, as a picture with a
//! badge for each kind of milestone: hours, plays, days in a row, artists
//! found, a song on repeat, and time with company. Everyone can see their
//! own; only you can look up someone else's.

use std::time::Duration;

use anyhow::Result;
use chrono_tz::Tz;
use twilight_interactions::command::{CommandModel, CreateCommand};
use twilight_model::{
    channel::message::Component,
    http::attachment::Attachment,
    id::{
        Id,
        marker::{GuildMarker, UserMarker},
    },
    util::ImageHash,
};

use super::{
    App, LONG_SECS, cards,
    icons::{Icon, Icons},
    interact::Ix,
    milestones, oops,
    stats::{fetch_cover, now, plural, thousands},
};
use crate::{
    genres::GenreMap,
    picture::{self, BadgeTile, ProfilePicture},
    stats::{self, Range, Stats},
    store::HistoryEntry,
    util::{escape_md, fmt_duration_words, truncate},
};

const ARTISTS: [u64; 8] = [10, 25, 50, 100, 250, 500, 1_000, 2_500];
/// Plays of one song.
const REPEATS: [u64; 7] = [5, 10, 25, 50, 100, 250, 500];
/// Hours with someone else in the call.
const COMPANY: [u64; 9] = [1, 5, 10, 25, 50, 100, 250, 500, 1_000];

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "profile",
    desc = "Your listening with Loski, and the badges you've earned"
)]
pub struct ProfileCmd {
    /// Whose profile (yours if you leave it out)
    pub person: Option<Id<UserMarker>>,
}

/// One kind of badge, and how far along it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    /// "HOURS"
    pub label: &'static str,
    /// "142 hours"
    pub value: String,
    pub count: u64,
    /// The highest milestone reached (0 for none yet), and the one after it.
    pub reached: u64,
    pub next: Option<u64>,
}

impl Badge {
    fn new(label: &'static str, thresholds: &[u64], count: u64, value: String) -> Self {
        Self {
            label,
            value,
            count,
            reached: milestones::highest(thresholds, count),
            next: thresholds.iter().copied().find(|t| *t > count),
        }
    }

    /// How far from the last milestone to the next one, from 0 to 1.
    fn progress(&self) -> f32 {
        match self.next {
            Some(next) => (self.count - self.reached) as f32 / (next - self.reached) as f32,
            None => 1.0,
        }
    }

    /// "108 more to reach 250"
    fn ahead(&self) -> String {
        match self.next {
            Some(next) if self.reached == 0 => format!("First badge at {}", thousands(next)),
            Some(next) => format!(
                "{} more to reach {}",
                thousands(next - self.count),
                thousands(next)
            ),
            None => "As high as it goes".to_string(),
        }
    }
}

/// Someone's listening, all of it.
pub struct Listening {
    pub stats: Stats,
    /// How long someone else was in the call too.
    pub company_ms: u64,
}

/// What `person` heard, out of everything that played.
pub fn listening(
    history: Vec<HistoryEntry>,
    person: u64,
    owner: u64,
    now: chrono::DateTime<Tz>,
    genres: &GenreMap,
) -> Listening {
    let heard: Vec<HistoryEntry> = history
        .into_iter()
        .filter(|e| {
            if person == owner {
                !e.without_you
            } else {
                e.with.contains(&person)
            }
        })
        .collect();
    let company_ms = heard
        .iter()
        .filter(|e| {
            // For a friend, you count as company.
            e.with.iter().any(|id| *id != person) || (person != owner && !e.without_you)
        })
        .map(stats::listened)
        .sum();
    Listening {
        stats: stats::compute(&heard, Range::AllTime, now, genres),
        company_ms,
    }
}

pub fn badges(listening: &Listening) -> Vec<Badge> {
    const HOUR: u64 = 3_600_000;
    let stats = &listening.stats;
    let hours = |ms: u64| match ms / HOUR {
        0 => fmt_duration_words(ms),
        hours => plural(hours, "hour", "hours"),
    };
    let on_repeat = stats.top_songs.first().map_or(0, |s| s.plays.into());
    vec![
        Badge::new(
            "HOURS",
            &milestones::HOURS,
            stats.listened_ms / HOUR,
            hours(stats.listened_ms),
        ),
        Badge::new(
            "SONGS",
            &milestones::SONGS,
            stats.plays.into(),
            plural(stats.plays, "play", "plays"),
        ),
        Badge::new(
            "STREAK",
            &milestones::STREAKS,
            stats.best_streak.into(),
            plural(stats.best_streak, "day", "days"),
        ),
        Badge::new(
            "ARTISTS",
            &ARTISTS,
            stats.artists as u64,
            plural(stats.artists as u64, "artist", "artists"),
        ),
        Badge::new(
            "ON REPEAT",
            &REPEATS,
            on_repeat,
            plural(on_repeat, "play", "plays"),
        ),
        Badge::new(
            "TOGETHER",
            &COMPANY,
            listening.company_ms / HOUR,
            hours(listening.company_ms),
        ),
    ]
}

fn avatar_url(user: Id<UserMarker>, avatar: Option<ImageHash>) -> String {
    match avatar {
        Some(hash) => format!("https://cdn.discordapp.com/avatars/{user}/{hash}.png?size=256"),
        None => format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (user.get() >> 22) % 6
        ),
    }
}

/// Someone's name and picture: their nickname in `guild`, if they have one.
pub(super) async fn who(
    app: &App,
    guild: Option<Id<GuildMarker>>,
    user: Id<UserMarker>,
) -> (String, String) {
    let nick = guild
        .and_then(|guild| app.cache.member(guild, user))
        .and_then(|m| m.nick().map(str::to_string));
    let cached = app.cache.user(user).map(|u| {
        let name = u.global_name.clone().unwrap_or_else(|| u.name.clone());
        (name, u.avatar)
    });
    let found = match cached {
        Some(found) => Some(found),
        // Someone who hasn't been in a call since Loski started.
        None => match app.http.user(user).await {
            Ok(response) => response
                .model()
                .await
                .ok()
                .map(|u| (u.global_name.unwrap_or(u.name), u.avatar)),
            Err(_) => None,
        },
    };
    let (name, avatar) = found
        .map(|(name, avatar)| (Some(name), avatar))
        .unwrap_or_default();
    let name = nick
        .or(name)
        .or_else(|| app.room.name_of(user.get()))
        .unwrap_or_else(|| "Someone".to_string());
    (name, avatar_url(user, avatar))
}

/// The profile, with `picture` as its image, or in words without one.
pub fn profile_card(
    icons: &Icons,
    name: &str,
    listening: &Listening,
    picture: Option<&str>,
) -> Component {
    let stats = &listening.stats;
    let title = escape_md(&truncate(name, 48));
    if stats.plays == 0 {
        return cards::card(
            Some(cards::color::BRAND),
            vec![cards::text(format!(
                "{} **{title}**\nNothing here yet. Songs count once you've been in the call with one for 30 seconds.",
                icons.md(Icon::Stats)
            ))],
        );
    }
    let badges = badges(listening);
    let mut parts = Vec::new();
    match picture {
        Some(url) => {
            // A name the picture's fonts can't write goes above it.
            if !picture::writes(name) {
                parts.push(cards::text(format!("**{title}**")));
            }
            let earned: Vec<String> = badges
                .iter()
                .filter(|b| b.reached > 0)
                .map(|b| format!("{} {}", b.label.to_lowercase(), thousands(b.reached)))
                .collect();
            let earned = if earned.is_empty() {
                "none yet".to_string()
            } else {
                earned.join(", ")
            };
            parts.push(cards::image(
                url,
                &truncate(
                    &format!(
                        "{name}'s listening: {}, {}. Badges: {earned}",
                        fmt_duration_words(stats.listened_ms),
                        plural(stats.plays, "play", "plays")
                    ),
                    1000,
                ),
            ));
        }
        None => {
            let lines: Vec<String> = badges
                .iter()
                .map(|b| {
                    let level = match b.reached {
                        0 => String::new(),
                        reached => format!(" · badge **{}**", thousands(reached)),
                    };
                    format!("**{}**{level}\n-# {}", b.value, b.ahead())
                })
                .collect();
            parts.push(cards::text(format!(
                "{} **{title}**\n{}",
                icons.md(Icon::Stats),
                lines.join("\n")
            )));
        }
    }
    let mut favourites = Vec::new();
    if let Some(song) = stats.top_songs.first() {
        favourites.push(format!(
            "-# MOST PLAYED\n[**{}**](https://open.spotify.com/track/{}) by {} · {}",
            escape_md(&truncate(&song.title, 80)),
            song.track_id(),
            escape_md(&truncate(&song.artists, 60)),
            plural(song.plays, "play", "plays")
        ));
    }
    if let Some(artist) = stats.top_artists.first() {
        favourites.push(format!(
            "-# TOP ARTIST\n**{}** · {}",
            escape_md(&truncate(&artist.name, 80)),
            fmt_duration_words(artist.listened_ms)
        ));
    }
    parts.push(cards::text(favourites.join("\n")));
    cards::card(Some(cards::color::BRAND), parts)
}

async fn draw(app: &App, name: &str, avatar: String, listening: &Listening) -> Option<Vec<u8>> {
    let stats = &listening.stats;
    let song = stats.top_songs.first()?;
    let (avatar, cover) = tokio::join!(
        fetch_cover(&app.web, Some(avatar)),
        fetch_cover(&app.web, song.cover.clone())
    );
    let mut aside = String::new();
    if let Some((genre, _)) = stats.top_genres.first() {
        aside = format!("MOSTLY {}", genre.to_uppercase());
    }
    let picture = ProfilePicture {
        kicker: format!(
            "LISTENING SINCE {}",
            stats
                .first_day
                .format("%B %-d, %Y")
                .to_string()
                .to_uppercase()
        ),
        mark: picture::signature(&app.name()),
        name: name.to_string(),
        subline: format!(
            "{} of music · {} · {}",
            fmt_duration_words(stats.listened_ms),
            plural(stats.songs as u64, "song", "songs"),
            plural(stats.artists as u64, "artist", "artists")
        ),
        aside,
        avatar,
        cover,
        badges: badges(listening)
            .into_iter()
            .map(|badge| BadgeTile {
                label: badge.label.to_string(),
                detail: badge.ahead(),
                progress: badge.progress(),
                reached: badge.reached,
                next: badge.next,
                value: badge.value,
            })
            .collect(),
    };
    tokio::task::spawn_blocking(move || picture::render_profile(&picture))
        .await
        .ok()
}

pub async fn profile(ix: &Ix, cmd: ProfileCmd) -> Result<()> {
    let app = &ix.app;
    let me = ix
        .user_id
        .ok_or_else(|| oops("I can't tell who you are."))?;
    let person = cmd.person.unwrap_or(me);
    if person != me && !ix.is_owner() {
        return Err(oops(
            "Everyone's listening is theirs to show. You can see your own with `/profile`.",
        ));
    }
    if person == app.bot_id {
        return Err(oops("I've heard every song you have. Try a person."));
    }
    ix.defer().await?;
    let owner = app.owner_id().get();
    let (store, now, known) = (app.store.clone(), now(app), app.genres.known());
    let (heard, (name, avatar)) = tokio::join!(
        tokio::task::spawn_blocking(move || {
            listening(store.all_history(), person.get(), owner, now, &known)
        }),
        who(app, ix.guild_id, person)
    );
    let heard = heard?;
    // A slow picture isn't worth waiting for; the card has it all in words.
    let jpeg = tokio::time::timeout(Duration::from_secs(10), draw(app, &name, avatar, &heard))
        .await
        .ok()
        .flatten();
    let reference = format!("attachment://{}", picture::PROFILE_FILENAME);
    let card = profile_card(
        &app.icons,
        &name,
        &heard,
        jpeg.as_ref().map(|_| reference.as_str()),
    );
    let files: Vec<Attachment> = jpeg
        .into_iter()
        .map(|bytes| Attachment::from_bytes(picture::PROFILE_FILENAME.to_string(), bytes, 1))
        .collect();
    ix.reply_files(vec![card], &files).await?;
    ix.delete_later(LONG_SECS * 2);
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn entry(n: i64, with: &[u64], without_you: bool) -> HistoryEntry {
        HistoryEntry {
            played_at: 1_790_000_000 + n * 600,
            uri: format!("spotify:track:{}", n % 3),
            title: format!("Song {}", n % 3),
            artists: format!("Artist {}", n % 3),
            artist_list: vec![format!("Artist {}", n % 3)],
            cover: None,
            listened_ms: Some(1_800_000),
            with: with.to_vec(),
            requested_by: None,
            without_you,
            guild: None,
        }
    }

    #[test]
    fn everyone_gets_what_they_were_there_for() {
        const OWNER: u64 = 1;
        let now = chrono_tz::Europe::Bucharest
            .with_ymd_and_hms(2026, 12, 23, 20, 0, 0)
            .unwrap();
        let history = vec![
            entry(0, &[], false),
            entry(1, &[7], false),
            // You were away: 7 alone, then 7 with 8.
            entry(2, &[7], true),
            entry(3, &[7, 8], true),
        ];
        let of = |person| {
            let heard = listening(history.clone(), person, OWNER, now, &GenreMap::new());
            (heard.stats.plays, heard.company_ms / 1_800_000)
        };
        assert_eq!(of(OWNER), (2, 1));
        assert_eq!(of(7), (3, 2));
        assert_eq!(of(8), (1, 1));
        assert_eq!(of(9), (0, 0));
    }

    #[test]
    fn badges_know_whats_next() {
        let badge = |count| Badge::new("HOURS", &[10, 25, 50], count, String::new());
        let first = badge(6);
        assert_eq!((first.reached, first.next), (0, Some(10)));
        assert_eq!(first.ahead(), "First badge at 10");
        assert!((first.progress() - 0.6).abs() < 1e-6);
        // On the dot, it's earned and the next one starts empty.
        let earned = badge(25);
        assert_eq!((earned.reached, earned.next), (25, Some(50)));
        assert_eq!(earned.progress(), 0.0);
        assert_eq!(earned.ahead(), "25 more to reach 50");
        let top = badge(80);
        assert_eq!((top.reached, top.next), (50, None));
        assert_eq!(top.progress(), 1.0);
    }
}

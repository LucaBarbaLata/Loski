//! What your listening says about a song: which ones you keep skipping
//! (radios leave those out), which you just heard (shuffles play those
//! last), and which you've played before (/play suggests those first).

use std::collections::{HashMap, HashSet};

use librespot_core::SpotifyId;
use serde::{Deserialize, Serialize};

use crate::{store::HistoryEntry, track::TrackInfo};

/// A song skipped this often, without being heard through in between, is
/// one you're tired of.
const TIRED_AFTER: u32 = 2;
/// Skips past this don't count, so a song always gets back in after being
/// heard through a few times.
const MOST_SKIPS: u32 = 4;
/// Skips are forgotten after this long without another.
const FORGET_AFTER_SECS: i64 = 90 * 24 * 3600;
/// A shuffle leaves songs from the last hour for later.
pub const JUST_HEARD_SECS: i64 = 3600;

/// How often a song was skipped lately, saved in `data/skips.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub times: u32,
    /// The last time, in Unix seconds.
    pub last: i64,
}

/// By Spotify id (base62).
pub type Skips = HashMap<String, Skipped>;

/// Someone skipped `id` early on.
pub fn skipped(skips: &mut Skips, id: &str, now: i64) {
    skips.retain(|_, s| now - s.last < FORGET_AFTER_SECS);
    let song = skips.entry(id.to_string()).or_default();
    song.times = (song.times + 1).min(MOST_SKIPS);
    song.last = now;
}

/// `id` played through, which takes one skip back. Returns whether that
/// changed anything.
pub fn heard_through(skips: &mut Skips, id: &str) -> bool {
    let Some(song) = skips.get_mut(id) else {
        return false;
    };
    song.times = song.times.saturating_sub(1);
    if song.times == 0 {
        skips.remove(id);
    }
    true
}

pub fn tired_of(skips: &Skips, id: &str, now: i64) -> bool {
    skips
        .get(id)
        .is_some_and(|s| s.times >= TIRED_AFTER && now - s.last < FORGET_AFTER_SECS)
}

/// Takes the songs you keep skipping out of a radio, and returns how many
/// that was. A radio that's nothing but those stays as it is.
pub fn leave_out_skipped(tracks: &mut Vec<TrackInfo>, skips: &Skips, now: i64) -> usize {
    let before = tracks.len();
    let kept: Vec<TrackInfo> = tracks
        .iter()
        .filter(|t| !tired_of(skips, &t.base62(), now))
        .cloned()
        .collect();
    if kept.is_empty() {
        return 0;
    }
    *tracks = kept;
    before - tracks.len()
}

/// The songs that played in the last hour; `history` is newest first.
pub fn just_heard(history: &[HistoryEntry], now: i64) -> HashSet<SpotifyId> {
    history
        .iter()
        .take_while(|e| now - e.played_at < JUST_HEARD_SECS)
        .filter_map(|e| SpotifyId::from_base62(e.track_id()).ok())
        .collect()
}

/// A song from your history, for suggestions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub uri: String,
    pub title: String,
    pub artists: String,
    pub plays: u32,
    last: i64,
    /// The words of the title and artists, to search in.
    words: Vec<String>,
}

/// Every song you've played, most played first.
pub fn known_songs(history: &[HistoryEntry]) -> Vec<Known> {
    let mut songs: HashMap<&str, Known> = HashMap::new();
    for entry in history {
        let song = songs.entry(&entry.uri).or_insert_with(|| Known {
            uri: entry.uri.clone(),
            title: entry.title.clone(),
            artists: entry.artists.clone(),
            plays: 0,
            last: 0,
            words: words(&format!("{} {}", entry.title, entry.artists)),
        });
        song.plays += 1;
        song.last = song.last.max(entry.played_at);
    }
    let mut songs: Vec<Known> = songs.into_values().collect();
    songs.sort_by(|a, b| (b.plays, b.last, &a.uri).cmp(&(a.plays, a.last, &b.uri)));
    songs
}

/// The songs among `known` that fit what's typed so far: each typed word
/// starts a word of the title or an artist.
pub fn matching<'a>(known: &'a [Known], typed: &str, limit: usize) -> Vec<&'a Known> {
    let typed = words(typed);
    if typed.is_empty() {
        return Vec::new();
    }
    known
        .iter()
        .filter(|song| {
            typed
                .iter()
                .all(|t| song.words.iter().any(|w| w.starts_with(t.as_str())))
        })
        .take(limit)
        .collect()
}

/// Lowercase words without accents or punctuation, so "Matase" finds
/// "Mătase" and "dont" finds "Don't".
pub fn words(text: &str) -> Vec<String> {
    let plain: String = text
        .chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            '\'' | '’' | '`' => None,
            // What's left of an accent once a letter is taken apart.
            '\u{300}'..='\u{36f}' => None,
            c => Some(without_accent(c)),
        })
        .collect();
    plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn without_accent(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì'..='ï' | 'ī' | 'į' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ț' => 't',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn id(n: u8) -> String {
        SpotifyId::from_raw(&[n; 16]).unwrap().to_base62().unwrap()
    }

    fn entry(n: u8, title: &str, artists: &str, ago: i64) -> HistoryEntry {
        HistoryEntry {
            played_at: NOW - ago,
            uri: format!("spotify:track:{}", id(n)),
            title: title.into(),
            artists: artists.into(),
            artist_list: Vec::new(),
            cover: None,
            listened_ms: None,
            with: Vec::new(),
            requested_by: None,
            without_you: false,
            guild: None,
        }
    }

    fn track(n: u8) -> TrackInfo {
        TrackInfo {
            id: SpotifyId::from_raw(&[n; 16]).unwrap(),
            title: format!("t{n}"),
            artists: Vec::new(),
            album: String::new(),
            duration_ms: 1000,
            cover_url: None,
            cover_thumb_url: None,
            explicit: false,
            year: None,
            from: None,
            requested_by: None,
        }
    }

    #[test]
    fn songs_skipped_twice_stay_out_until_heard_through() {
        let mut skips = Skips::new();
        skipped(&mut skips, &id(1), NOW);
        assert!(!tired_of(&skips, &id(1), NOW), "once can be a mood");
        skipped(&mut skips, &id(1), NOW);
        assert!(tired_of(&skips, &id(1), NOW));
        assert!(!tired_of(&skips, &id(1), NOW + FORGET_AFTER_SECS));

        let mut radio = vec![track(1), track(2)];
        assert_eq!(leave_out_skipped(&mut radio, &skips, NOW), 1);
        assert_eq!(radio[0].title, "t2");
        // Better a radio of skipped songs than silence.
        let mut radio = vec![track(1)];
        assert_eq!(leave_out_skipped(&mut radio, &skips, NOW), 0);
        assert_eq!(radio.len(), 1);

        assert!(heard_through(&mut skips, &id(1)));
        assert!(!tired_of(&skips, &id(1), NOW));
        assert!(heard_through(&mut skips, &id(1)));
        assert!(skips.is_empty());
        assert!(!heard_through(&mut skips, &id(1)));
    }

    #[test]
    fn old_skips_are_forgotten_and_dont_pile_up() {
        let mut skips = Skips::new();
        for _ in 0..20 {
            skipped(&mut skips, &id(1), NOW);
        }
        assert_eq!(skips[&id(1)].times, MOST_SKIPS);
        skipped(&mut skips, &id(2), NOW + FORGET_AFTER_SECS);
        assert_eq!(skips.len(), 1);
    }

    #[test]
    fn just_heard_is_the_last_hour() {
        let history = [
            entry(1, "a", "x", 60),
            entry(2, "b", "x", 3_500),
            entry(3, "c", "x", 3_700),
        ];
        let heard = just_heard(&history, NOW);
        assert_eq!(heard.len(), 2);
        assert!(!heard.contains(&SpotifyId::from_raw(&[3; 16]).unwrap()));
    }

    #[test]
    fn suggests_songs_you_know_most_played_first() {
        let history = [
            entry(1, "Numb", "Linkin Park", 900),
            entry(2, "Numb / Encore", "JAY-Z, Linkin Park", 800),
            entry(2, "Numb / Encore", "JAY-Z, Linkin Park", 700),
            entry(3, "Mătase Albă", "Iris", 600),
            entry(4, "Don't Stop Me Now", "Queen", 500),
        ];
        let known = known_songs(&history);
        let titles = |typed: &str| -> Vec<&str> {
            matching(&known, typed, 5)
                .iter()
                .map(|s| s.title.as_str())
                .collect()
        };
        assert_eq!(titles("numb"), ["Numb / Encore", "Numb"]);
        assert_eq!(titles("linkin nu"), ["Numb / Encore", "Numb"]);
        assert_eq!(titles("matase"), ["Mătase Albă"]);
        assert_eq!(titles("dont st"), ["Don't Stop Me Now"]);
        // Only the start of a word counts: "park" but not "ark".
        assert_eq!(titles("ark"), Vec::<&str>::new());
        assert_eq!(titles("  "), Vec::<&str>::new());
        assert_eq!(matching(&known, "n", 1).len(), 1);
        assert_eq!(known[0].plays, 2);
    }
}

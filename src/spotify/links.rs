//! Links to songs on YouTube, Apple Music, Deezer, SoundCloud and TikTok.
//!
//! Loski only plays from Spotify, so such a link is asked which song it is
//! (on the service it's from, which needs no account), and that song is then
//! searched for on Spotify. It's played right away only when the two are
//! clearly the same recording; otherwise you pick from the results.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use librespot_core::SpotifyId;
use serde::Deserialize;
use url::Url;

use super::{
    Spotify,
    web::{SearchKind, Target},
};
use crate::{taste::words, track::TrackInfo};

const TIMEOUT: Duration = Duration::from_secs(8);
/// TikTok's page is by far the biggest of these, at a few hundred kB.
const MOST_BYTES: usize = 4 << 20;
/// Two recordings of one song differ by less than this.
const SAME_LENGTH_MS: u32 = 12_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    YouTube,
    AppleMusic,
    Deezer,
    SoundCloud,
    TikTok,
}

impl Service {
    pub fn label(self) -> &'static str {
        match self {
            Service::YouTube => "YouTube",
            Service::AppleMusic => "Apple Music",
            Service::Deezer => "Deezer",
            Service::SoundCloud => "SoundCloud",
            Service::TikTok => "TikTok",
        }
    }
}

/// A link on one of the services, without its tracking parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub service: Service,
    pub url: String,
    points_to: PointsTo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PointsTo {
    Song,
    /// A song by the service's own number, and for Apple the country's store.
    SongId(String, String),
    AlbumId(String, String),
    /// A shortened link: where it leads says the rest.
    Short,
    /// A playlist, a profile and so on.
    Other,
}

impl Link {
    /// It goes to a song or an album, as far as the link itself shows.
    pub fn can_open(&self) -> bool {
        self.points_to != PointsTo::Other
    }
}

/// What a link turned out to be on Spotify.
pub enum Found {
    Song(Box<TrackInfo>),
    Album(SpotifyId),
    /// Nothing that's surely the same, but these came up for `query`.
    Maybe {
        query: String,
        results: Vec<TrackInfo>,
    },
}

/// A song or album as the other service describes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Described {
    title: String,
    artist: String,
    /// The recording's (or album's) worldwide number.
    code: Option<String>,
    duration_ms: Option<u32>,
}

/// Recognises a link to one of the services by its exact address.
pub fn parse(input: &str) -> Option<Link> {
    let url = Url::parse(input.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    let path: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let param = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    };
    let plain = || format!("https://{host}{}", url.path().trim_end_matches('/'));
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());

    let (service, url, points_to) = match host {
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be" => {
            let id = match path.as_slice() {
                [id] if host == "youtu.be" => Some((*id).to_string()),
                ["watch"] => param("v"),
                ["shorts" | "live" | "embed" | "v", id, ..] => Some((*id).to_string()),
                _ => None,
            };
            let valid = |id: &String| {
                id.len() == 11
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            };
            match id.filter(valid) {
                Some(id) => (
                    Service::YouTube,
                    format!("https://www.youtube.com/watch?v={id}"),
                    PointsTo::Song,
                ),
                None => (Service::YouTube, plain(), PointsTo::Other),
            }
        }
        "music.apple.com" | "geo.music.apple.com" | "itunes.apple.com" => {
            let country = path
                .first()
                .filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic()))
                .map_or("us".to_string(), |c| c.to_ascii_lowercase());
            let last = path
                .last()
                .map(|id| id.trim_start_matches("id"))
                .filter(|id| number(id));
            let song = param("i").filter(|id| number(id));
            match (song, last) {
                (Some(song), _) => (
                    Service::AppleMusic,
                    format!("{}?i={song}", plain()),
                    PointsTo::SongId(song, country),
                ),
                (None, Some(id)) if path.contains(&"song") => (
                    Service::AppleMusic,
                    plain(),
                    PointsTo::SongId(id.to_string(), country),
                ),
                (None, Some(id)) if path.contains(&"album") => (
                    Service::AppleMusic,
                    plain(),
                    PointsTo::AlbumId(id.to_string(), country),
                ),
                _ => (Service::AppleMusic, plain(), PointsTo::Other),
            }
        }
        "deezer.com" | "www.deezer.com" => {
            let points_to = match path.as_slice() {
                [.., "track", id] if number(id) => {
                    PointsTo::SongId((*id).to_string(), String::new())
                }
                [.., "album", id] if number(id) => {
                    PointsTo::AlbumId((*id).to_string(), String::new())
                }
                _ => PointsTo::Other,
            };
            (Service::Deezer, plain(), points_to)
        }
        "link.deezer.com" | "deezer.page.link" => (Service::Deezer, plain(), PointsTo::Short),
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" => {
            let points_to = match path.as_slice() {
                // Someone's own pages rather than a song.
                [
                    _,
                    "sets" | "tracks" | "likes" | "albums" | "popular-tracks" | "reposts",
                ]
                | ["discover" | "search" | "you" | "charts" | "stations", ..] => PointsTo::Other,
                // The third part is the key of a private song.
                [_, _] | [_, _, _] if !path.contains(&"sets") => PointsTo::Song,
                _ => PointsTo::Other,
            };
            (
                Service::SoundCloud,
                format!("https://soundcloud.com/{}", path.join("/")),
                points_to,
            )
        }
        "on.soundcloud.com" => (Service::SoundCloud, plain(), PointsTo::Short),
        "tiktok.com" | "www.tiktok.com" | "m.tiktok.com" => {
            let points_to = match path.as_slice() {
                [_, "video" | "photo", id] if number(id) => PointsTo::Song,
                ["t", _] => PointsTo::Short,
                _ => PointsTo::Other,
            };
            (Service::TikTok, plain(), points_to)
        }
        "vm.tiktok.com" | "vt.tiktok.com" => (Service::TikTok, plain(), PointsTo::Short),
        _ => return None,
    };
    Some(Link {
        service,
        url,
        points_to,
    })
}

impl Spotify {
    /// Finds the song or album another service's link is about on Spotify.
    pub async fn find_elsewhere(&self, link: &Link) -> Result<Found> {
        let service = link.service.label();
        let link = match link.points_to {
            PointsTo::Short => self.follow(link).await?,
            _ => link.clone(),
        };
        let (song, album) = match &link.points_to {
            PointsTo::Song | PointsTo::SongId(..) => (self.describe(&link).await?, false),
            PointsTo::AlbumId(..) => (self.describe(&link).await?, true),
            PointsTo::Short | PointsTo::Other => bail!(
                "I can only open links to one song from {service} (or an album from Apple Music \
                 and Deezer)"
            ),
        };
        tracing::debug!("{service} says that link is {song:?}");
        if album {
            return self.find_album(&song, service).await;
        }

        // The recording's own number leaves no doubt.
        if let Some(isrc) = &song.code {
            let hits = self
                .web
                .search_tracks(&format!("isrc:{isrc}"), 1)
                .await
                .unwrap_or_default();
            if let Some(hit) = hits.into_iter().next() {
                return Ok(Found::Song(Box::new(hit)));
            }
        }
        let query = song.query();
        if query.is_empty() {
            bail!("{service} doesn't say which song that is");
        }
        let mut results = self.web.search_tracks(&query, 5).await?;
        if let Some(at) = results.iter().position(|hit| song.is(hit)) {
            return Ok(Found::Song(Box::new(results.swap_remove(at))));
        }
        if results.is_empty() {
            bail!("I couldn't find “{query}” on Spotify");
        }
        Ok(Found::Maybe { query, results })
    }

    async fn find_album(&self, album: &Described, service: &str) -> Result<Found> {
        let query = album.query();
        let mut searches = vec![query.clone()];
        if let Some(upc) = &album.code {
            searches.insert(0, format!("upc:{upc}"));
        }
        for search in searches {
            let by_code = search.starts_with("upc:");
            let hits = self.web.search(&search, SearchKind::Albums, 5).await?;
            let found = hits.iter().find(|hit| {
                let by = words(&hit.subtitle);
                by_code
                    || (same_words(&album.title, &hit.title)
                        && words(&album.artist).iter().all(|w| by.contains(w)))
            });
            if let Some(Target::Album(id)) = found.map(|hit| &hit.target) {
                return Ok(Found::Album(*id));
            }
        }
        bail!("I couldn't find that {service} album, “{query}”, on Spotify")
    }

    /// Where a shortened link leads.
    async fn follow(&self, link: &Link) -> Result<Link> {
        // Only as far as the services' own addresses.
        let careful = reqwest::Client::builder()
            .user_agent(concat!("Loski/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::custom(|next| {
                if next.previous().len() < 6 && parse(next.url().as_str()).is_some() {
                    next.follow()
                } else {
                    next.stop()
                }
            }))
            .timeout(TIMEOUT)
            .build()?;
        let resp = careful
            .get(&link.url)
            .send()
            .await
            .map_err(|_| anyhow!("{} didn't answer", link.service.label()))?;
        parse(resp.url().as_str())
            .filter(|l| l.service == link.service && l.points_to != PointsTo::Short)
            .ok_or_else(|| anyhow!("I couldn't follow that short link"))
    }

    async fn describe(&self, link: &Link) -> Result<Described> {
        let oembed = |at: &str| {
            Url::parse_with_params(at, [("format", "json"), ("url", link.url.as_str())])
                .expect("a fixed address")
        };
        match (link.service, &link.points_to) {
            (Service::YouTube, _) => {
                let body = self
                    .fetch(link.service, oembed("https://www.youtube.com/oembed"))
                    .await?;
                let video: Embed = serde_json::from_str(&body).context("unexpected answer")?;
                Ok(from_video(&video.title, &video.author_name))
            }
            (Service::SoundCloud, _) => {
                let body = self
                    .fetch(link.service, oembed("https://soundcloud.com/oembed"))
                    .await?;
                let song: Embed = serde_json::from_str(&body).context("unexpected answer")?;
                let by = format!(" by {}", song.author_name);
                let title = song.title.strip_suffix(&by).unwrap_or(&song.title);
                Ok(from_video(title, &song.author_name))
            }
            (
                Service::AppleMusic,
                PointsTo::SongId(id, country) | PointsTo::AlbumId(id, country),
            ) => {
                let url = Url::parse_with_params(
                    "https://itunes.apple.com/lookup",
                    [("id", id), ("country", country)],
                )
                .expect("a fixed address");
                from_apple(&self.fetch(link.service, url).await?)
            }
            (Service::Deezer, PointsTo::SongId(id, _)) => {
                let url = format!("https://api.deezer.com/track/{id}");
                from_deezer(&self.fetch(link.service, url.parse()?).await?)
            }
            (Service::Deezer, PointsTo::AlbumId(id, _)) => {
                let url = format!("https://api.deezer.com/album/{id}");
                from_deezer(&self.fetch(link.service, url.parse()?).await?)
            }
            (Service::TikTok, _) => {
                from_tiktok(&self.fetch(link.service, link.url.parse()?).await?)
            }
            _ => bail!("that link doesn't point to a song"),
        }
    }

    /// A page from one of the services, cut off if it's unreasonably long.
    async fn fetch(&self, service: Service, url: Url) -> Result<String> {
        let service = service.label();
        let mut resp = self
            .http
            .get(url)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|_| anyhow!("{service} didn't answer, try again in a bit"))?;
        if !resp.status().is_success() {
            bail!("{service} doesn't know that link (it may be private or gone)");
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            body.extend_from_slice(&chunk);
            if body.len() > MOST_BYTES {
                break;
            }
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

#[derive(Deserialize)]
struct Embed {
    title: String,
    #[serde(default)]
    author_name: String,
}

/// Works out the song from a video's title and who put it up.
fn from_video(title: &str, author: &str) -> Described {
    // YouTube's own uploads of songs: the title is just the song's.
    if let Some(artist) = author.strip_suffix(" - Topic") {
        return Described {
            title: title.trim().to_string(),
            artist: artist.trim().to_string(),
            ..Default::default()
        };
    }
    let title = without_noise(title);
    for dash in [" - ", " – ", " — "] {
        if let Some((artist, song)) = title.split_once(dash) {
            return Described {
                title: song.trim().to_string(),
                artist: artist.trim().to_string(),
                ..Default::default()
            };
        }
    }
    let artist = author.trim().trim_end_matches("VEVO").trim();
    Described {
        title,
        artist: artist.to_string(),
        ..Default::default()
    }
}

fn from_apple(body: &str) -> Result<Described> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Item {
        track_name: Option<String>,
        collection_name: Option<String>,
        #[serde(default)]
        artist_name: String,
        track_time_millis: Option<u32>,
    }
    #[derive(Deserialize)]
    struct Answer {
        results: Vec<Item>,
    }
    let answer: Answer = serde_json::from_str(body).context("unexpected answer")?;
    let item =
        answer.results.into_iter().next().context(
            "Apple Music doesn't know that link (it may be gone, or not in that country)",
        )?;
    let title = item.track_name.or(item.collection_name).unwrap_or_default();
    Ok(Described {
        // Apple marks these in an album's name; Spotify doesn't.
        title: title
            .trim_end_matches(" - Single")
            .trim_end_matches(" - EP")
            .to_string(),
        artist: item.artist_name,
        code: None,
        duration_ms: item.track_time_millis,
    })
}

fn from_deezer(body: &str) -> Result<Described> {
    #[derive(Deserialize)]
    struct Artist {
        name: String,
    }
    // An answer without a title is Deezer's way of saying no.
    #[derive(Deserialize)]
    struct Item {
        title: Option<String>,
        artist: Option<Artist>,
        isrc: Option<String>,
        upc: Option<String>,
        duration: Option<u32>,
    }
    let item: Item = serde_json::from_str(body).context("unexpected answer")?;
    Ok(Described {
        title: item
            .title
            .context("Deezer doesn't know that link (it may be gone)")?,
        artist: item.artist.map(|a| a.name).unwrap_or_default(),
        code: item
            .isrc
            .or(item.upc)
            .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric())),
        duration_ms: item.duration.map(|secs| secs.saturating_mul(1000)),
    })
}

/// TikTok only says which song a video uses inside its page.
fn from_tiktok(page: &str) -> Result<Described> {
    const UNREADABLE: &str = "TikTok didn't say which song that video uses";
    let start = page
        .find("id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\"")
        .context(UNREADABLE)?;
    let data = &page[start..];
    let data = &data[data.find('>').context(UNREADABLE)? + 1..];
    let data = &data[..data.find("</script>").context(UNREADABLE)?];
    let json: serde_json::Value = serde_json::from_str(data).context(UNREADABLE)?;
    let music =
        &json["__DEFAULT_SCOPE__"]["webapp.video-detail"]["itemInfo"]["itemStruct"]["music"];
    let title = music["title"].as_str().unwrap_or_default().trim();
    if title.is_empty() {
        bail!(UNREADABLE);
    }
    if music["original"].as_bool().unwrap_or(false) {
        bail!("that TikTok uses its own sound, not a song I could find on Spotify");
    }
    Ok(Described {
        title: title.to_string(),
        artist: music["authorName"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string(),
        ..Default::default()
    })
}

/// Words that say what kind of video it is, not which song.
const NOISE: [&str; 19] = [
    "official",
    "oficial",
    "officiel",
    "video",
    "videoclip",
    "clip",
    "audio",
    "lyric",
    "lyrics",
    "versuri",
    "visualizer",
    "visualiser",
    "hd",
    "hq",
    "4k",
    "mv",
    "explicit",
    "music",
    "color",
];
/// Words that make it another recording.
const VERSIONS: [&str; 16] = [
    "live",
    "remix",
    "cover",
    "karaoke",
    "instrumental",
    "acoustic",
    "acustic",
    "sped",
    "slowed",
    "reverb",
    "nightcore",
    "8d",
    "mashup",
    "bootleg",
    "edit",
    "demo",
];

fn has_version(words: &[String]) -> bool {
    words.iter().any(|w| VERSIONS.contains(&w.as_str()))
}

/// Takes "(Official Video)", "[Lyrics]", "| Official Audio" and the like
/// out of a video's title.
fn without_noise(title: &str) -> String {
    let is_noise = |part: &str| {
        let words = words(part);
        words.iter().any(|w| NOISE.contains(&w.as_str())) && !has_version(&words)
    };
    let mut kept = String::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[', '【']) {
        let Some(close) = rest[open..].find([')', ']', '】']).map(|c| open + c) else {
            break;
        };
        let end = close + rest[close..].chars().next().map_or(1, char::len_utf8);
        kept.push_str(&rest[..open]);
        if !is_noise(&rest[open..end]) {
            kept.push_str(&rest[open..end]);
        }
        rest = &rest[end..];
    }
    kept.push_str(rest);

    let mut parts = kept.split(['|', '｜']);
    let mut title = parts.next().unwrap_or_default().trim().to_string();
    for part in parts.filter(|p| !is_noise(p)) {
        title.push_str(" | ");
        title.push_str(part.trim());
    }
    // Without brackets, only a whole phrase at the end is surely noise.
    let lower = title.to_lowercase();
    for ending in [
        "official music video",
        "official lyric video",
        "official video",
        "official audio",
        "official visualizer",
        "videoclip oficial",
        "lyric video",
        "lyrics video",
    ] {
        if lower.ends_with(ending) && lower.len() == title.len() && lower.len() > ending.len() {
            title.truncate(title.len() - ending.len());
            break;
        }
    }
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A title's words without the guests and what's in brackets.
fn main_words(title: &str) -> Vec<String> {
    let title = title.split(['(', '[']).next().unwrap_or(title);
    // Spotify writes "Song - Remastered 2011".
    let title = title.split(" - ").next().unwrap_or(title);
    let mut words = words(title);
    if let Some(at) = words
        .iter()
        .position(|w| matches!(w.as_str(), "feat" | "ft" | "featuring"))
        && at > 0
    {
        words.truncate(at);
    }
    words
}

fn same_words(a: &str, b: &str) -> bool {
    let (a, b) = (main_words(a), main_words(b));
    !a.is_empty() && a == b
}

impl Described {
    /// What to search Spotify for.
    fn query(&self) -> String {
        let title = without_noise(&self.title).replace(['(', ')', '[', ']', '|', '"', ':'], " ");
        format!("{title} {}", self.artist)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Whether `hit` is surely this song: the titles say the same (in either
    /// order, since "Artist - Song" is sometimes the other way round), an
    /// artist is right, and neither is a remix, a cover or live unless both are.
    fn is(&self, hit: &TrackInfo) -> bool {
        let mut all = words(&self.title);
        all.extend(words(&self.artist));
        let title = main_words(&self.title);
        let hit_title = main_words(&hit.title);
        let mut hit_all = words(&hit.title);
        hit_all.extend(hit.artists.iter().flat_map(|a| words(a)));
        if title.is_empty() || hit_title.is_empty() {
            return false;
        }
        // A word that's part of the artist's name says nothing.
        let versions = |text: &str, artists: &[String]| -> Vec<&'static str> {
            let words = words(text);
            VERSIONS
                .into_iter()
                .filter(|v| words.iter().any(|w| w == v) && !artists.iter().any(|a| a == v))
                .collect()
        };
        let hit_artists: Vec<String> = hit.artists.iter().flat_map(|a| words(a)).collect();
        let right_length = self
            .duration_ms
            .is_none_or(|ms| ms.abs_diff(hit.duration_ms) <= SAME_LENGTH_MS);
        // Names run together count too: the channel "LinkinPark".
        let joined = words(&self.artist).concat();
        let right_artist = hit.artists.iter().any(|artist| {
            let words = words(artist);
            !words.is_empty() && (words.iter().all(|w| all.contains(w)) || words.concat() == joined)
        });
        right_length
            && right_artist
            && hit_title.iter().all(|w| all.contains(w))
            && title.iter().all(|w| hit_all.contains(w))
            && versions(&self.title, &hit_artists) == versions(&hit.title, &hit_artists)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(title: &str, artists: &[&str], secs: u32) -> TrackInfo {
        TrackInfo {
            id: SpotifyId::from_raw(&[1; 16]).unwrap(),
            title: title.into(),
            artists: artists.iter().map(|a| a.to_string()).collect(),
            album: String::new(),
            duration_ms: secs * 1000,
            cover_url: None,
            cover_thumb_url: None,
            explicit: false,
            year: None,
            from: None,
            requested_by: None,
        }
    }

    #[test]
    fn recognises_and_tidies_links() {
        let tidy = |link: &str| parse(link).map(|l| (l.service, l.url));
        for link in [
            "https://www.youtube.com/watch?v=kXYiU_JCYtU&list=RDkXYiU_JCYtU&index=1",
            "https://youtu.be/kXYiU_JCYtU?si=abcdef",
            "https://m.youtube.com/shorts/kXYiU_JCYtU",
            "https://music.youtube.com/watch?si=x&v=kXYiU_JCYtU",
        ] {
            assert_eq!(
                tidy(link).unwrap(),
                (
                    Service::YouTube,
                    "https://www.youtube.com/watch?v=kXYiU_JCYtU".into()
                )
            );
        }
        let apple = parse("https://music.apple.com/RO/album/numb/528436018?i=528437613&l=ro");
        let apple = apple.unwrap();
        assert_eq!(
            apple.points_to,
            PointsTo::SongId("528437613".into(), "ro".into())
        );
        assert_eq!(
            apple.url,
            "https://music.apple.com/RO/album/numb/528436018?i=528437613"
        );
        assert_eq!(
            parse("https://music.apple.com/us/album/meteora/528436018")
                .unwrap()
                .points_to,
            PointsTo::AlbumId("528436018".into(), "us".into())
        );
        assert_eq!(
            parse("https://www.deezer.com/en/track/1109731?utm=x")
                .unwrap()
                .points_to,
            PointsTo::SongId("1109731".into(), String::new())
        );
        let points_to = |link: &str| parse(link).unwrap().points_to;
        assert_eq!(
            points_to("https://soundcloud.com/linkin_park/numb-official"),
            PointsTo::Song
        );
        assert_eq!(
            points_to("https://soundcloud.com/linkin_park/sets/meteora"),
            PointsTo::Other
        );
        assert_eq!(
            points_to("https://soundcloud.com/linkin_park"),
            PointsTo::Other
        );
        assert_eq!(points_to("https://vm.tiktok.com/ZMabc/"), PointsTo::Short);
        assert_eq!(
            points_to("https://www.tiktok.com/@a.b/video/7100000000000000000?lang=en"),
            PointsTo::Song
        );
        assert_eq!(
            points_to("https://www.youtube.com/playlist?list=PL123"),
            PointsTo::Other
        );
        // Only the services' own addresses, whatever the link looks like.
        for link in [
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://youtube.com.example.org/watch?v=kXYiU_JCYtU",
            "https://example.org/?u=https://youtu.be/kXYiU_JCYtU",
            "https://youtu.be@example.org/kXYiU_JCYtU",
            "ftp://youtu.be/kXYiU_JCYtU",
            "youtube",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
    }

    #[test]
    fn works_out_the_song_from_a_video() {
        let of = |title: &str, author: &str| {
            let d = from_video(title, author);
            (d.title.clone(), d.artist.clone(), d.query())
        };
        assert_eq!(
            of(
                "Numb (Official Music Video) [4K UPGRADE] – Linkin Park",
                "Linkin Park"
            )
            .2,
            "Linkin Park Numb"
        );
        assert_eq!(
            of(
                "Rick Astley - Never Gonna Give You Up (Official Video)",
                "x"
            ),
            (
                "Never Gonna Give You Up".into(),
                "Rick Astley".into(),
                "Never Gonna Give You Up Rick Astley".into()
            )
        );
        assert_eq!(of("Numb", "Linkin Park - Topic").1, "Linkin Park");
        assert_eq!(of("Hello [Official Audio]", "AdeleVEVO").1, "Adele");
        assert_eq!(
            of("INNA - Up | Official Music Video", "INNA").0,
            "Up".to_string()
        );
        assert_eq!(
            of("Carla's Dreams - Sub Pielea Mea Official Video", "x").0,
            "Sub Pielea Mea"
        );
        // What makes it another version stays.
        assert_eq!(
            of("Muse - Hysteria (Official Live Video)", "Muse").0,
            "Hysteria (Official Live Video)"
        );
        assert_eq!(of("Video Games", "Lana Del Rey").0, "Video Games");
    }

    #[test]
    fn is_only_sure_about_the_same_recording() {
        let video = |title: &str| from_video(title, "Some Channel");
        let numb = hit("Numb", &["Linkin Park"], 187);
        assert!(video("Linkin Park - Numb (Official Music Video)").is(&numb));
        assert!(video("Numb - Linkin Park").is(&numb), "either way round");
        assert!(!video("Linkin Park - Numb (Live in Texas)").is(&numb));
        assert!(!video("Linkin Park - Numb (slowed + reverb)").is(&numb));
        assert!(!video("Linkin Park - In The End").is(&numb));
        assert!(!video("Usher - Numb").is(&numb));
        assert!(!video("Linkin Park - Numb").is(&hit(
            "Numb / Encore",
            &["JAY-Z", "Linkin Park"],
            205
        )));
        assert!(!video("Linkin Park - Numb").is(&hit("Numb - Live", &["Linkin Park"], 190)));
        assert!(video("Queen - Bohemian Rhapsody (Remastered)").is(&hit(
            "Bohemian Rhapsody - Remastered 2011",
            &["Queen"],
            354
        )));
        assert!(video("Eminem ft. Rihanna - Love The Way You Lie").is(&hit(
            "Love The Way You Lie",
            &["Eminem", "Rihanna"],
            263
        )));
        // "Live" is part of the name here.
        assert!(from_video("Lightning Crashes", "Live - Topic").is(&hit(
            "Lightning Crashes",
            &["Live"],
            325
        )));
        let long = Described {
            title: "Numb".into(),
            artist: "Linkin Park".into(),
            code: None,
            duration_ms: Some(240_000),
        };
        assert!(!long.is(&numb), "the lengths are too far apart");
    }

    #[test]
    fn reads_what_the_services_answer() {
        let apple = from_apple(
            r#"{"resultCount":1,"results":[{"wrapperType":"track","kind":"song","artistName":"Linkin Park","collectionName":"Meteora","trackName":"Numb","trackTimeMillis":185586}]}"#,
        )
        .unwrap();
        assert_eq!(
            (apple.title.as_str(), apple.duration_ms),
            ("Numb", Some(185_586))
        );
        assert!(from_apple(r#"{"resultCount":0,"results":[]}"#).is_err());

        let deezer = from_deezer(
            r#"{"id":1,"title":"Numb","isrc":"USWB10300474","duration":185,"artist":{"name":"Linkin Park"}}"#,
        )
        .unwrap();
        assert_eq!(deezer.code.as_deref(), Some("USWB10300474"));
        assert!(from_deezer(r#"{"error":{"type":"DataException","code":800}}"#).is_err());

        let page = |music: &str| {
            format!(
                r#"<html><script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">{{"__DEFAULT_SCOPE__":{{"webapp.video-detail":{{"itemInfo":{{"itemStruct":{{"music":{music}}}}}}}}}}}</script></html>"#
            )
        };
        let song = r#"{"title":"Numb","authorName":"Linkin Park","original":false}"#;
        assert_eq!(from_tiktok(&page(song)).unwrap().artist, "Linkin Park");
        let own = r#"{"title":"original sound","authorName":"someone","original":true}"#;
        assert!(from_tiktok(&page(own)).is_err());
        assert!(from_tiktok("<html>please log in</html>").is_err());
    }
}

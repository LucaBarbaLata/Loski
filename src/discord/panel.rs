//! The live "now playing" card: one per session, kept at the bottom of the
//! channel you last used /play in (or the one picked in /settings), updated
//! as the song plays.

mod card;
mod lists;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use librespot_core::SpotifyId;
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::mpsc;
use twilight_model::{
    channel::message::Component,
    http::attachment::Attachment,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker},
    },
};

use super::{
    App, Core, ERROR_SECS,
    cards::{self, color},
    friends,
    icons::Icon,
    requests, voice,
};
use crate::{
    banner,
    color::cover_color,
    engine::{Notice, Snapshot, Status},
    personality,
    track::TrackInfo,
    util::{escape_md, fmt_ms, truncate},
};
pub use card::now_playing_card;
use card::progress_bar;
pub use lists::{HISTORY_SIZE, history_card, queue_card, queue_page_of};

/// How often the progress bar moves while a song plays.
const PROGRESS_EVERY: Duration = Duration::from_secs(10);
/// How often a lost panel is tried again.
const RETRY_LOST: Duration = Duration::from_secs(15);
/// Small changes (volume, repeat) are batched for this long.
const DEBOUNCE: Duration = Duration::from_millis(900);

pub(super) type PanelRef = (Id<ChannelMarker>, Id<MessageMarker>);

/// How the panel is drawn, from /settings.
#[derive(Debug, Clone, Copy, Default)]
pub struct Look {
    /// The slim panel: no artwork, one row of buttons.
    pub compact: bool,
    /// How the artwork looks, when there is some.
    pub style: banner::Style,
    /// 24/7 is on, so Loski isn't about to leave when the music ends.
    pub staying: bool,
}

struct UiState {
    /// The chat of the voice channel Loski is in: the panel's own place.
    home: Option<Id<ChannelMarker>>,
    /// The panel channel picked in /settings; it beats `home`.
    fixed: Option<Id<ChannelMarker>>,
    /// Where /panel brought it, until Loski leaves the call; it beats both.
    here: Option<Id<ChannelMarker>>,
    /// Where the last command was used, for when the voice channel's chat
    /// won't take the panel.
    asked: Option<Id<ChannelMarker>>,
    panel: Option<PanelRef>,
    /// The panel couldn't be updated or posted (a network blip, say): it's
    /// posted again shortly.
    lost: bool,
    /// The banner uploaded with the current panel, and the song it shows.
    banner: Option<(SpotifyId, String)>,
    color: u32,
    dirty: bool,
    last_edit: Instant,
    /// The goodbye recap left in chat, removed when the next session starts.
    recap: Option<PanelRef>,
    /// When the last session began and what played, for "Save as a mix".
    last_session: Option<(i64, Vec<Arc<TrackInfo>>)>,
}

pub struct Ui {
    state: Mutex<UiState>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            state: Mutex::new(UiState {
                home: None,
                fixed: None,
                here: None,
                asked: None,
                panel: None,
                lost: false,
                banner: None,
                color: color::BRAND,
                dirty: false,
                last_edit: Instant::now(),
                recap: None,
                last_session: None,
            }),
        }
    }
}

impl Ui {
    /// Loski joined a voice channel: the panel lives in its chat.
    pub fn set_home(&self, channel: Id<ChannelMarker>) {
        self.state.lock().home = Some(channel);
    }

    /// A command was used here: where the panel goes if the voice
    /// channel's chat won't take it.
    pub fn asked_from(&self, channel: Id<ChannelMarker>) {
        self.state.lock().asked = Some(channel);
    }

    /// /panel: the panel stays here until Loski leaves the call.
    pub fn put_here(&self, channel: Id<ChannelMarker>) {
        self.state.lock().here = Some(channel);
    }

    /// The call is over: the next one's panel goes back to its own place.
    pub fn call_over(&self) {
        self.state.lock().here = None;
    }

    /// Where the panel goes: where /panel brought it, the channel picked
    /// in /settings, or the voice channel's chat.
    pub fn home(&self) -> Option<Id<ChannelMarker>> {
        let st = self.state.lock();
        st.here.or(st.fixed).or(st.home).or(st.asked)
    }

    /// The voice channel's chat wouldn't take the panel (no permission to
    /// post there, say): where the last command was used instead.
    fn fall_back(&self, failed: Id<ChannelMarker>) -> Option<Id<ChannelMarker>> {
        let mut st = self.state.lock();
        if st.here.is_some() || st.fixed.is_some() || st.home != Some(failed) {
            return None;
        }
        let other = st.asked.filter(|a| *a != failed)?;
        st.home = Some(other);
        Some(other)
    }

    /// Keeps the panel in one channel (`None`: the voice channel's chat).
    pub fn set_fixed(&self, channel: Option<Id<ChannelMarker>>) {
        self.state.lock().fixed = channel;
    }

    pub fn has_panel(&self) -> bool {
        self.state.lock().panel.is_some()
    }

    pub fn color(&self) -> u32 {
        self.state.lock().color
    }

    pub(super) fn mark_dirty(&self) {
        self.state.lock().dirty = true;
    }

    /// Call after the panel was updated another way (a button reply).
    pub fn mark_fresh(&self, message: Id<MessageMarker>) {
        let mut st = self.state.lock();
        if st.panel.is_some_and(|(_, m)| m == message) {
            st.dirty = false;
            st.last_edit = Instant::now();
        }
    }

    pub(super) fn take_panel(&self) -> Option<PanelRef> {
        let mut st = self.state.lock();
        st.banner = None;
        st.lost = false;
        st.panel.take()
    }

    pub(super) fn set_recap(&self, message: PanelRef, started_at: i64, songs: Vec<Arc<TrackInfo>>) {
        let mut st = self.state.lock();
        st.recap = Some(message);
        st.last_session = Some((started_at, songs));
    }

    fn take_recap(&self) -> Option<PanelRef> {
        self.state.lock().recap.take()
    }

    pub fn last_session(&self) -> Option<(i64, Vec<Arc<TrackInfo>>)> {
        self.state.lock().last_session.clone()
    }

    /// The uploaded banner's address, if it shows the song in `snap`.
    pub fn banner_for(&self, snap: &Snapshot) -> Option<String> {
        let st = self.state.lock();
        match (&st.banner, &snap.track) {
            (Some((id, url)), Some(track)) if *id == track.id => Some(url.clone()),
            _ => None,
        }
    }
}

pub async fn run(app: Arc<App>, core: Arc<Core>, mut notices: mpsc::UnboundedReceiver<Notice>) {
    let mut ticker = tokio::time::interval(Duration::from_millis(500));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            notice = notices.recv() => {
                let Some(notice) = notice else { break };
                on_notice(&app, &core, notice).await;
            }
            _ = ticker.tick() => refresh_if_due(&app, &core).await,
        }
    }
}

async fn on_notice(app: &Arc<App>, core: &Core, notice: Notice) {
    match notice {
        Notice::TrackStarted(track) => {
            app.voice.cancel_idle();
            let accent = match &track.cover_thumb_url {
                Some(url) => cover_color(&app.web, url).await,
                None => color::BRAND,
            };
            app.ui.state.lock().color = accent;
            friends::song_changed(app, &track);
            app.set_listening(Some(&track.display()));
            if core.engine.is_connect() {
                super::refresh_connect_queue(core).await;
            }
            repost(app, core).await;
            voice::show_song(app, Some(&track)).await;
            requests::party_turn(app).await;
        }
        Notice::Changed => app.ui.mark_dirty(),
        Notice::QueueEnded => {
            // The panel itself turns into the "last song" card.
            app.ui.mark_dirty();
            app.set_listening(None);
            voice::show_song(app, None).await;
            voice::queue_ended(app);
            // Party mode keeps going while requests are waiting.
            requests::party_turn(app).await;
        }
        Notice::ConnectStarted => voice::join_for_connect(app, core).await,
        Notice::SleepReached => {
            voice::send_away(app, Some(personality::sleep_reached())).await;
        }
        Notice::ConnectEnded => {
            app.ui.mark_dirty();
            app.set_listening(None);
            voice::show_song(app, None).await;
            voice::schedule_idle_leave(app);
        }
        Notice::Unavailable(track) => {
            if let Some(home) = app.ui.home() {
                let text = format!(
                    "Skipped **{}** by {}. Spotify won't let me play it here (region or licensing).",
                    escape_md(&track.title),
                    escape_md(&track.artists_joined())
                );
                app.announce(home, cards::error(&app.icons, &text), ERROR_SECS)
                    .await;
            }
        }
    }
}

async fn refresh_if_due(app: &App, core: &Core) {
    let retry = {
        let mut st = app.ui.state.lock();
        let due = st.lost && st.panel.is_none() && st.last_edit.elapsed() >= RETRY_LOST;
        if due {
            st.last_edit = Instant::now();
        }
        due
    };
    if retry {
        tracing::info!("Putting the panel back up after it couldn't be updated");
        repost(app, core).await;
        return;
    }
    let panel = {
        let st = app.ui.state.lock();
        let since = st.last_edit.elapsed();
        let due = (st.dirty && since >= DEBOUNCE) || since >= PROGRESS_EVERY;
        match st.panel {
            Some(panel) if due => panel,
            _ => return,
        }
    };
    let snap = core.engine.snapshot();
    {
        let mut st = app.ui.state.lock();
        // Nothing moves while paused or stopped, so only edit for real changes.
        let changed = st.dirty;
        st.dirty = false;
        st.last_edit = Instant::now();
        if !changed && snap.status != Status::Playing {
            return;
        }
    }
    let (channel, message) = panel;
    let components = [current_card(app, &snap)];
    let edit = app
        .http
        .update_message(channel, message)
        .flags(cards::V2)
        .components(Some(&components))
        .await;
    if let Err(e) = edit {
        tracing::warn!("couldn't update the panel ({e}); it'll be put back up shortly");
        let mut st = app.ui.state.lock();
        if st.panel == Some(panel) {
            st.panel = None;
            st.lost = true;
        }
    }
}

/// What's playing, for /nowplaying: the song, where it's at and what's
/// next. Only whoever asked sees it.
pub fn now_card(app: &App, snap: &Snapshot) -> Component {
    let icons = &app.icons;
    let Some(track) = &snap.track else {
        return cards::info(icons, personality::nothing_playing());
    };
    let paused = snap.status == Status::Paused;
    let explicit = if track.explicit { "  `Explicit`" } else { "" };
    let mut about = Vec::new();
    if !track.album.is_empty() {
        about.push(escape_md(&track.album));
    }
    about.extend(track.year.map(|year| year.to_string()));
    about.extend(app.genres.top_of(&track.artists));
    let mut lines = vec![
        format!(
            "{} **[{}]({})**{explicit}",
            icons.md(if paused { Icon::Pause } else { Icon::Play }),
            escape_md(&track.title),
            track.url()
        ),
        escape_md(&track.artists_joined()),
    ];
    if !about.is_empty() {
        lines.push(format!("-# {}", about.join(" · ")));
    }
    lines.push(format!(
        "`{}` {} `{}`{}",
        fmt_ms(snap.position_ms as u64),
        progress_bar(icons, snap.position_ms, track.duration_ms),
        fmt_ms(track.duration_ms as u64),
        if paused { " · paused" } else { "" }
    ));
    let mut notes = Vec::new();
    match &track.from {
        Some(from) if !snap.following && !snap.connect => notes.push(format!("From {from}")),
        _ => {}
    }
    if let Some(friend) = track.requested_by {
        notes.push(format!("asked for by <@{friend}>"));
    }
    if let Some(next) = snap.up_next.first().filter(|_| !snap.following) {
        notes.push(format!(
            "up next: **{}** by {}",
            escape_md(&truncate(&next.title, 60)),
            escape_md(&truncate(&next.artists_joined(), 40))
        ));
    }
    let mut parts = vec![cards::text_with_cover(
        lines.join("\n"),
        track.cover_thumb_url.as_deref(),
    )];
    if !notes.is_empty() {
        parts.push(cards::text(format!("-# {}", notes.join(" · "))));
    }
    cards::card(Some(app.ui.color()), parts)
}

/// Puts a fresh panel at the bottom of the home channel. If the current
/// panel is already the last message there, it's edited instead (no flicker).
pub async fn repost(app: &App, core: &Core) {
    let Some(mut home) = app.ui.home() else {
        return;
    };
    // A new session is starting: the last one's recap makes way.
    if let Some((channel, message)) = app.ui.take_recap() {
        let _ = app.http.delete_message(channel, message).await;
    }
    let snap = core.engine.snapshot();
    let look = app.look();
    let banner = match &snap.track {
        Some(track) if !look.compact => {
            let genre = app.genres.top_of(&track.artists);
            // The songs coming up get theirs looked up ahead of time.
            app.genres.want(
                snap.up_next
                    .iter()
                    .flat_map(|t| t.artists.iter().map(String::as_str)),
            );
            banner::for_track(&app.web, track, look.style, genre).await
        }
        _ => None,
    };
    let attachments: Vec<Attachment> = banner
        .iter()
        .map(|jpeg| Attachment::from_bytes(banner::FILENAME.to_string(), jpeg.to_vec(), 1))
        .collect();
    let reference = format!("attachment://{}", banner::FILENAME);
    let room = friends::room_view(app, snap.track.as_deref());
    let components = [now_playing_card(
        &app.icons,
        app.ui.color(),
        &snap,
        banner.as_ref().map(|_| reference.as_str()),
        look,
        &room,
    )];

    let mut posted = None;
    if let Some((channel, message)) = app.ui.take_panel() {
        if channel == home && is_latest(app, channel, message).await {
            // Replacing the attachments swaps in the new song's banner.
            let edited = app
                .http
                .update_message(channel, message)
                .flags(cards::V2)
                .attachments(&attachments)
                .components(Some(&components))
                .await;
            if let Ok(response) = edited {
                posted = Posted::read(response).await;
            }
        }
        if posted.is_none() {
            let _ = app.http.delete_message(channel, message).await;
        }
    }
    if posted.is_none() {
        posted = post(app, home, &attachments, &components).await;
        if posted.is_none()
            && let Some(other) = app.ui.fall_back(home)
        {
            tracing::warn!(
                "Loski can't post in the voice channel's chat, so the panel goes where /play was used. Let its role send messages in voice channels to keep it there."
            );
            home = other;
            posted = post(app, home, &attachments, &components).await;
        }
    }

    let Some(posted) = posted else {
        tracing::warn!("the panel couldn't be posted; trying again shortly");
        let mut st = app.ui.state.lock();
        st.lost = true;
        st.last_edit = Instant::now();
        return;
    };
    let mut st = app.ui.state.lock();
    st.panel = Some((home, posted.id));
    st.lost = false;
    // Later edits point at the uploaded file instead of re-sending it. If
    // Discord doesn't say where it went, they refer to it by name.
    st.banner = match (&snap.track, banner.is_some()) {
        (Some(track), true) => Some((track.id, posted.banner_url.unwrap_or(reference))),
        _ => None,
    };
    st.dirty = false;
    st.last_edit = Instant::now();
}

/// Posts a new panel in `channel`.
async fn post(
    app: &App,
    channel: Id<ChannelMarker>,
    attachments: &[Attachment],
    components: &[Component],
) -> Option<Posted> {
    match app
        .http
        .create_message(channel)
        .flags(cards::V2)
        .attachments(attachments)
        .components(components)
        .await
    {
        Ok(response) => Posted::read(response).await,
        Err(e) => {
            tracing::warn!("could not post the now playing panel: {e}");
            None
        }
    }
}

/// What Loski keeps from a posted panel. Read from Discord's raw reply, so
/// a field twilight doesn't know yet can't lose track of the panel.
struct Posted {
    id: Id<MessageMarker>,
    /// Where Discord stored the banner, if its reply says.
    banner_url: Option<String>,
}

impl Posted {
    async fn read<T>(response: twilight_http::Response<T>) -> Option<Self> {
        let bytes = response.bytes().await.ok()?;
        let json: Value = serde_json::from_slice(&bytes).ok()?;
        let id = serde_json::from_value(json.get("id")?.clone()).ok()?;
        let banner_url = banner_url(&json);
        static REPORTED: AtomicBool = AtomicBool::new(false);
        if !REPORTED.swap(true, Ordering::Relaxed) {
            let found = match &banner_url {
                Some(_) if listed_banner(&json).is_some() => "with the message's files",
                Some(_) => "inside the card",
                None => "nowhere, so edits refer to it by name",
            };
            tracing::info!("Discord's reply listed the panel banner {found}");
        }
        Some(Self { id, banner_url })
    }
}

fn listed_banner(message: &Value) -> Option<&str> {
    message["attachments"]
        .as_array()?
        .iter()
        .find(|a| a["filename"] == banner::FILENAME)?["url"]
        .as_str()
}

/// Discord may list the upload with the message's files, or only inside the
/// card as the gallery's resolved media. Either link works for edits.
fn banner_url(message: &Value) -> Option<String> {
    listed_banner(message)
        .map(str::to_string)
        .or_else(|| gallery_url(&message["components"]))
}

fn gallery_url(value: &Value) -> Option<String> {
    match value {
        Value::Array(items) => items.iter().find_map(gallery_url),
        Value::Object(map) => {
            // 12 is a media gallery; the banner is the only one on the panel.
            if map.get("type").and_then(Value::as_u64) == Some(12) {
                let media = &map.get("items")?[0]["media"];
                return [&media["url"], &media["proxy_url"]]
                    .into_iter()
                    .filter_map(Value::as_str)
                    .find(|url| url.starts_with("https://"))
                    .map(str::to_string);
            }
            map.values().find_map(gallery_url)
        }
        _ => None,
    }
}

async fn is_latest(app: &App, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> bool {
    let Ok(response) = app.http.channel_messages(channel).limit(1).await else {
        return false;
    };
    response
        .models()
        .await
        .ok()
        .and_then(|m| m.first().map(|m| m.id))
        == Some(message)
}

pub async fn delete(app: &App) {
    if let Some((channel, message)) = app.ui.take_panel() {
        let _ = app.http.delete_message(channel, message).await;
    }
}

/// The panel as it should look right now, with this song's banner if one was uploaded.
pub fn current_card(app: &App, snap: &Snapshot) -> Component {
    let banner = app.ui.banner_for(snap);
    now_playing_card(
        &app.icons,
        app.ui.color(),
        snap,
        banner.as_deref(),
        app.look(),
        &friends::room_view(app, snap.track.as_deref()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_banner_wherever_discord_puts_it() {
        let listed = serde_json::json!({
            "id": "1",
            "attachments": [{"filename": "banner.jpg", "url": "https://cdn.discordapp.com/a/banner.jpg?ex=1"}],
            "components": []
        });
        assert_eq!(
            banner_url(&listed).as_deref(),
            Some("https://cdn.discordapp.com/a/banner.jpg?ex=1")
        );

        let in_card = serde_json::json!({
            "id": "1",
            "attachments": [],
            "components": [{"type": 17, "components": [
                {"type": 12, "items": [{"media": {
                    "url": "attachment://banner.jpg",
                    "proxy_url": "https://media.discordapp.net/a/banner.jpg",
                    "attachment_id": "9"
                }}]},
                {"type": 10, "content": "x"}
            ]}]
        });
        assert_eq!(
            banner_url(&in_card).as_deref(),
            Some("https://media.discordapp.net/a/banner.jpg")
        );

        let none = serde_json::json!({"id": "1", "components": [{"type": 10, "content": "x"}]});
        assert_eq!(banner_url(&none), None);
    }
}

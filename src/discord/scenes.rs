//! Scenes: some music, a sound and a volume under one name, started
//! together with one button. `/scene save` makes them; they live in
//! `data/scenes.json`.

use anyhow::Result;
use librespot_core::{SpotifyId, SpotifyUri};
use twilight_interactions::command::{CommandModel, CreateCommand};
use twilight_model::{
    application::{command::CommandOptionChoice, interaction::application_command::CommandData},
    channel::message::{Component, component::ButtonStyle},
};

use super::{
    App, Core, LONG_SECS, SHORT_SECS,
    cards::{self, Btn, color},
    commands::{self, Placement},
    icons::{Icon, Icons},
    interact::Ix,
    library, mixes, oops,
    sound::FilterChoice,
};
use crate::{
    dsp::Filter,
    spotify::{Lookup, Resolved, parse_lookup},
    store::{Scene, SceneMusic},
    util::{escape_md, truncate},
};

/// Discord keeps names in buttons' ids, so they stay short.
const NAME_MAX: usize = 40;
/// Two rows of Start buttons.
pub const MAX_SCENES: usize = 10;
/// What a scene plays, besides Spotify's own links.
const LIKED: &str = "liked";
const MIX: &str = "mix:";

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "scene",
    desc = "Music, sound and volume together, started with one button"
)]
pub enum SceneCmd {
    #[command(name = "start")]
    Start(SceneStartCmd),
    #[command(name = "save")]
    Save(SceneSaveCmd),
    #[command(name = "list")]
    List(SceneListCmd),
    #[command(name = "delete")]
    Delete(SceneDeleteCmd),
}

#[derive(CommandModel, CreateCommand)]
#[command(name = "start", desc = "Start one of your scenes")]
pub struct SceneStartCmd {
    /// Which scene
    #[command(autocomplete = true, max_length = 40)]
    name: String,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "save",
    desc = "Make a scene, like Gaming: a playlist, bass boost and volume 60"
)]
pub struct SceneSaveCmd {
    /// A name, like "Gaming" (a name you used before replaces that scene)
    #[command(min_length = 1, max_length = 40)]
    name: String,
    /// A playlist, a mix, your Liked Songs, or a Spotify link
    #[command(autocomplete = true, max_length = 300)]
    music: Option<String>,
    /// How it should sound
    sound: Option<FilterChoice>,
    /// The volume, 0 to 100
    #[command(min_value = 0, max_value = 100)]
    volume: Option<i64>,
    /// Shuffle the music each time
    shuffle: Option<bool>,
}

#[derive(CommandModel, CreateCommand)]
#[command(
    name = "list",
    desc = "See your scenes, each with a button to start it"
)]
pub struct SceneListCmd;

#[derive(CommandModel, CreateCommand)]
#[command(name = "delete", desc = "Delete one of your scenes")]
pub struct SceneDeleteCmd {
    /// Which scene
    #[command(autocomplete = true, max_length = 40)]
    name: String,
}

pub async fn scene(ix: &Ix, cmd: SceneCmd) -> Result<()> {
    match cmd {
        SceneCmd::Start(cmd) => {
            let scene = find(&ix.app, &cmd.name)?;
            ix.defer().await?;
            let card = start(ix, &scene).await?;
            ix.reply_temp(vec![card], SHORT_SECS).await
        }
        SceneCmd::Save(cmd) => save(ix, cmd).await,
        SceneCmd::List(_) => {
            let scenes = ix.app.store.load_scenes();
            ix.reply_temp(vec![list_card(&ix.app.icons, &scenes)], LONG_SECS)
                .await
        }
        SceneCmd::Delete(cmd) => {
            let gone = find(&ix.app, &cmd.name)?.name;
            let mut scenes = ix.app.store.load_scenes();
            scenes.retain(|s| s.name != gone);
            ix.app.store.save_scenes(&scenes)?;
            let text = format!("Deleted the scene **{}**.", escape_md(&gone));
            ix.reply_temp(vec![cards::info(&ix.app.icons, &text)], SHORT_SECS)
                .await
        }
    }
}

async fn save(ix: &Ix, cmd: SceneSaveCmd) -> Result<()> {
    let app = &ix.app;
    let name: String = cmd.name.trim().chars().take(NAME_MAX).collect();
    if name.is_empty() {
        return Err(oops("Give the scene a name."));
    }
    let music = cmd
        .music
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    if music.is_none() && cmd.sound.is_none() && cmd.volume.is_none() {
        return Err(oops(
            "A scene needs something to change: `music`, `sound` or `volume`, or all three.",
        ));
    }
    // Looking a playlist up can take a moment.
    ix.defer().await?;
    let music = match music {
        Some(wanted) => Some(find_music(app, &*app.core()?, wanted).await?),
        None => None,
    };
    let scene = Scene {
        name,
        shuffle: music.is_some() && cmd.shuffle.unwrap_or(false),
        music,
        // "My sound" is kept by name, so it follows your EQ when that changes.
        sound: cmd
            .sound
            .map(|s| s.filter(app.prefs().eq).key().to_string()),
        volume: cmd.volume.map(|v| v.clamp(0, 100) as u8),
    };

    let mut scenes = app.store.load_scenes();
    let replaced = scenes
        .iter()
        .position(|s| s.name.to_lowercase() == scene.name.to_lowercase());
    let verb = match replaced {
        Some(at) => {
            scenes[at] = scene.clone();
            "Updated"
        }
        None if scenes.len() >= MAX_SCENES => {
            return Err(oops(format!(
                "You have {MAX_SCENES} scenes, the most I keep. Delete one with `/scene delete` first."
            )));
        }
        None => {
            scenes.push(scene.clone());
            "Saved"
        }
    };
    app.store.save_scenes(&scenes)?;
    let text = format!(
        "{verb} the scene **{}**: {}.\n-# Start it here, with `/scene start`, or from the panel's \
         More menu.",
        escape_md(&scene.name),
        summary(&scene)
    );
    let icons = &app.icons;
    let card = cards::card(
        Some(color::SUCCESS),
        vec![
            cards::text(format!("{} {text}", icons.md(Icon::Done))),
            start_buttons(icons, std::slice::from_ref(&scene)),
        ],
    );
    ix.reply_temp(vec![card], LONG_SECS).await
}

/// What `music:` means: what was picked from the suggestions, a Spotify link,
/// or the name of a playlist.
async fn find_music(app: &App, core: &Core, wanted: &str) -> Result<SceneMusic> {
    if wanted == LIKED || wanted.eq_ignore_ascii_case("liked songs") {
        return Ok(SceneMusic {
            uri: LIKED.into(),
            name: "your **Liked Songs**".into(),
        });
    }
    if let Some(name) = wanted.strip_prefix(MIX) {
        let mix = mixes::find(app, name)?;
        return Ok(SceneMusic {
            uri: format!("{MIX}{}", mix.name),
            name: format!("your mix **{}**", escape_md(&mix.name)),
        });
    }
    let (kind, id) = match parse_lookup(wanted) {
        Lookup::Text(name) => {
            let (id, _) = library::playlist_named(core, &name).await?;
            ("playlist", id)
        }
        Lookup::Playlist(id) => ("playlist", id),
        Lookup::Album(id) => ("album", id),
        Lookup::Artist(id) => ("artist", id),
        Lookup::Track(id) => ("track", id),
        Lookup::ShortLink(_) | Lookup::Elsewhere(_) => {
            return Err(oops(
                "A scene plays a playlist, a mix, your Liked Songs, or a full `open.spotify.com` \
                 link.",
            ));
        }
    };
    let uri = format!("spotify:{kind}:{}", id.to_base62()?);
    // Loading it now shows whether it can be played, and what it's called.
    let found = songs_of(app, core, &uri).await?;
    let name = found
        .source
        .or_else(|| {
            let song = found.tracks.first()?;
            Some(format!("**{}**", escape_md(&song.title)))
        })
        .ok_or_else(|| oops("Nothing in there can be played here, sorry."))?;
    Ok(SceneMusic { uri, name })
}

async fn songs_of(app: &App, core: &Core, uri: &str) -> Result<Resolved> {
    if uri == LIKED {
        return core
            .spotify
            .liked_songs(false)
            .await
            .map_err(|e| oops(format!("Hmm, {e}")));
    }
    if let Some(name) = uri.strip_prefix(MIX) {
        let mix = mixes::find(app, name)?;
        let uris = mix
            .tracks
            .iter()
            .filter_map(|t| SpotifyId::from_base62(&t.id).ok())
            .map(|id| SpotifyUri::Track { id })
            .collect();
        let source = format!("your mix **{}**", escape_md(&mix.name));
        return Ok(core.spotify.load_tracks(uris, source).await);
    }
    core.spotify
        .resolve(parse_lookup(uri))
        .await
        .map_err(|e| oops(format!("Hmm, {e}")))?
        .ok_or_else(|| oops("I couldn't open this scene's music. Save it again."))
}

/// Starts a scene: its music right away instead of what was coming up, then
/// its sound and volume. What it doesn't say stays as it is.
async fn start(ix: &Ix, scene: &Scene) -> Result<Component> {
    let app = &ix.app;
    let core = app.core()?;
    let engine = &core.engine;
    if let Some(channel) = ix.channel_id {
        app.ui.asked_from(channel);
    }
    if let Some(music) = &scene.music {
        let target = commands::require_voice(ix)?;
        let mut songs = songs_of(app, &core, &music.uri).await?;
        if songs.tracks.is_empty() {
            return Err(oops(
                "None of this scene's songs can be played here, sorry.",
            ));
        }
        if scene.shuffle {
            engine.shuffle_tracks(&mut songs.tracks);
        }
        commands::join_target(app, &core, target).await?;
        engine.clear();
        commands::enqueue(
            app,
            &core,
            target,
            songs.tracks,
            Placement::Now,
            songs.source,
            None,
        )
        .await?;
    }
    if let Some(filter) = scene.sound.as_deref().and_then(|key| sound_of(app, key)) {
        engine.set_filter(filter).map_err(oops)?;
    }
    if let Some(volume) = scene.volume {
        engine.set_volume(volume);
    }
    let text = format!("**{}** is on: {}.", escape_md(&scene.name), summary(scene));
    Ok(cards::toast(&app.icons, &text, None, color::SUCCESS))
}

fn sound_of(app: &App, key: &str) -> Option<Filter> {
    let mine = Filter::Mine(app.prefs().eq);
    if key == mine.key() {
        Some(mine)
    } else {
        Filter::from_key(key)
    }
}

/// "the playlist **Gym**, shuffled · Bass boost · volume 60%"
fn summary(scene: &Scene) -> String {
    let mut parts = Vec::new();
    if let Some(music) = &scene.music {
        let shuffled = if scene.shuffle { ", shuffled" } else { "" };
        parts.push(format!("{}{shuffled}", truncate(&music.name, 120)));
    }
    if let Some(key) = &scene.sound {
        parts.push(
            Filter::from_key(key)
                .unwrap_or(Filter::Mine([0; 5]))
                .label()
                .to_string(),
        );
    }
    if let Some(volume) = scene.volume {
        parts.push(format!("volume {volume}%"));
    }
    parts.join(" · ")
}

fn start_buttons(icons: &Icons, scenes: &[Scene]) -> Component {
    cards::row(
        scenes
            .iter()
            .map(|scene| {
                let (id, label) = (
                    format!("loski:scene:{}", scene.name),
                    truncate(&scene.name, 80),
                );
                Btn::icon(&id, Icon::Play)
                    .with_label(&label)
                    .style(ButtonStyle::Primary)
                    .build(icons)
            })
            .collect(),
    )
}

/// Every scene, with a button each to start it.
pub fn list_card(icons: &Icons, scenes: &[Scene]) -> Component {
    if scenes.is_empty() {
        return cards::info(
            icons,
            "No scenes yet. `/scene save` makes one, like **Gaming**: a playlist, bass boost and \
             volume 60, started with one button.",
        );
    }
    let mut parts = vec![
        cards::text(format!("{} **Scenes**", icons.md(Icon::Play))),
        cards::divider(),
    ];
    parts.extend(cards::text_blocks(scenes.iter().map(|scene| {
        format!("**{}**\n-# {}", escape_md(&scene.name), summary(scene))
    })));
    parts.extend(scenes.chunks(5).map(|five| start_buttons(icons, five)));
    cards::card(Some(color::BRAND), parts)
}

/// A Start button.
pub async fn start_from_card(ix: &Ix, name: &str) -> Result<()> {
    let scene = ix
        .app
        .store
        .load_scenes()
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| not_found(name))?;
    ix.ack().await?;
    let card = start(ix, &scene).await?;
    ix.followup_temp(vec![card], SHORT_SECS).await
}

fn not_found(name: &str) -> anyhow::Error {
    oops(format!(
        "There's no scene called **{}**. `/scene list` shows them all.",
        escape_md(name)
    ))
}

/// An exact name first, then one that contains what you typed.
fn find(app: &App, name: &str) -> Result<Scene> {
    let scenes = app.store.load_scenes();
    let wanted = name.trim().to_lowercase();
    scenes
        .iter()
        .find(|s| s.name.to_lowercase() == wanted)
        .or_else(|| {
            scenes
                .iter()
                .find(|s| s.name.to_lowercase().contains(&wanted))
        })
        .cloned()
        .ok_or_else(|| not_found(name))
}

pub async fn autocomplete(app: &App, data: &CommandData) -> Vec<CommandOptionChoice> {
    let Some((option, typed)) = mixes::focused(&data.options) else {
        return Vec::new();
    };
    let wanted = typed.trim().to_lowercase();
    if option == "name" {
        return app
            .store
            .load_scenes()
            .into_iter()
            .filter(|s| s.name.to_lowercase().contains(&wanted))
            .map(|s| commands::choice(s.name.clone(), s.name))
            .collect();
    }
    // Your Liked Songs, then your mixes, then your playlists.
    let mut choices = Vec::new();
    if "liked songs".contains(&wanted) {
        choices.push(commands::choice("Liked Songs".into(), LIKED.into()));
    }
    choices.extend(
        app.store
            .load_mixes()
            .into_iter()
            .filter(|m| m.name.to_lowercase().contains(&wanted))
            .take(8)
            .map(|m| commands::choice(format!("Mix: {}", m.name), format!("{MIX}{}", m.name))),
    );
    choices.extend(library::playlist_suggestions(app, typed).await);
    choices.truncate(25);
    choices
}

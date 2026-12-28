//! `loski selftest`: checks the Spotify features against your real account
//! without Discord. Prints counts and a few names, nothing else.

use std::sync::Arc;

use anyhow::{Context, Result};

use crate::{
    config::Config,
    speech,
    spotify::{
        self, Lookup, Spotify,
        links::Found,
        web::{SearchKind, WebApi},
    },
    talk,
};

pub async fn run(cfg: Arc<Config>) -> Result<()> {
    let http = reqwest::Client::new();
    let credentials = spotify::cached_credentials(&cfg)
        .context("no stored Spotify login; start Loski once first")?;
    let token = WebApi::load_token(&cfg).context("no stored Web API token")?;
    let spotify = Spotify::connect(cfg.clone(), http, credentials, token).await?;
    println!("✓ connected");

    for kind in SearchKind::ALL {
        let items = spotify.web.search("midnight city", kind, 5).await?;
        let first = items
            .first()
            .map(|i| format!("{} ({})", i.title, i.subtitle));
        println!(
            "✓ search {}: {} results, first: {}",
            kind.label(),
            items.len(),
            first.unwrap_or_default()
        );
    }

    let seed = spotify
        .web
        .search_tracks("midnight city m83", 1)
        .await?
        .into_iter()
        .next()
        .context("no seed song found")?;
    spotify.check_playback(seed.id).await?;
    println!(
        "✓ playback: {} has audio, its key and a place to download it",
        seed.title
    );

    let radio = spotify.radio(&seed).await?;
    let sample: Vec<_> = radio.tracks.iter().take(3).map(|t| t.display()).collect();
    println!(
        "✓ radio for {}: {} songs, e.g. {}",
        seed.title,
        radio.tracks.len(),
        sample.join(" | ")
    );

    // The same song everywhere, so what each service answers can be checked.
    for link in [
        "https://www.youtube.com/watch?v=kXYiU_JCYtU",
        "https://music.apple.com/us/album/numb/528435845?i=528437514",
        "https://www.deezer.com/track/677232",
        "https://soundcloud.com/linkinpark/numb",
    ] {
        let Lookup::Elsewhere(link) = spotify::parse_lookup(link) else {
            continue;
        };
        let service = link.service.label();
        match spotify.find_elsewhere(&link).await {
            Ok(Found::Song(track)) => println!("✓ {service} link: {}", track.display()),
            Ok(Found::Album(_)) => println!("✓ {service} link: an album"),
            Ok(Found::Maybe { query, results }) => println!(
                "✓ {service} link: not sure, {} results for “{query}”",
                results.len()
            ),
            Err(e) => println!("✗ {service} link: {e:#}"),
        }
    }

    match spotify.liked_songs(false).await {
        Ok(liked) => println!(
            "✓ liked songs: loaded {} (more available: {}), first: {}",
            liked.tracks.len(),
            liked.truncated,
            liked
                .tracks
                .first()
                .map(|t| t.display())
                .unwrap_or_default()
        ),
        Err(e) => println!("✗ liked songs: {e:#}"),
    }

    let name = bot_name(&cfg).await;
    let devices = spotify.web.device_names().await?;
    let loski = devices.contains(&name);
    println!(
        "{} Spotify Connect devices online: {} ({} listed)",
        if loski { "✓" } else { "✗" },
        devices.join(", "),
        name
    );

    let playlists = spotify.my_playlists().await?;
    let names: Vec<_> = playlists.iter().take(3).map(|p| p.name.as_str()).collect();
    println!(
        "✓ your playlists: {}, first: {}",
        playlists.len(),
        names.join(", ")
    );

    for model in &speech::MODELS {
        let path = model.path(&cfg.data_dir);
        if !path.exists() {
            continue;
        }
        let tried = tokio::task::spawn_blocking(move || speech::try_out(&path)).await?;
        match tried {
            Ok(tried) => println!(
                "✓ voice commands: the {} speech model and Silero run, {} ms to try",
                model.label,
                tried.as_millis()
            ),
            Err(e) => println!("✗ voice commands, the {} speech model: {e:#}", model.label),
        }
    }
    for voice in &talk::VOICES {
        if !voice.available() || voice.download_mb(&cfg.data_dir) > 0 {
            continue;
        }
        let data_dir = cfg.data_dir.clone();
        let tried = tokio::task::spawn_blocking(move || talk::try_out(voice, &data_dir)).await?;
        match tried {
            Ok((loaded, said, speech)) => println!(
                "✓ talking back, as {}: {:.1} s of speech in {} ms, after {} ms to load",
                voice.label,
                speech.samples.len() as f32 / speech.rate as f32,
                said.as_millis(),
                loaded.as_millis()
            ),
            Err(e) => println!("✗ talking back, as {}: {e:#}", voice.label),
        }
    }
    Ok(())
}

/// The bot's Discord name, which the Spotify Connect device goes by.
async fn bot_name(cfg: &Config) -> String {
    let http = twilight_http::Client::new(cfg.discord_token.clone());
    let discord = match http.current_user().await {
        Ok(response) => response.model().await.ok().map(|me| me.name),
        Err(_) => None,
    };
    discord
        .or_else(|| cfg.bot_name.clone())
        .unwrap_or_else(|| "Loski".to_string())
}

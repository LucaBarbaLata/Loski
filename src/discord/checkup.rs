//! The daily checkup: once a day Loski tries what music needs from Spotify
//! (search, a song's audio and a radio) without playing anything. When
//! Spotify changes something that breaks Loski, you hear about it from Loski
//! before your friends find out at /play. A problem has to show up twice in
//! a row, 15 minutes apart, before you get a DM; another follows once it's
//! gone.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};

use super::{App, Core, updates};
use crate::clock;

const FIRST_AFTER: Duration = Duration::from_secs(10 * 60);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(15 * 60);
/// While something's broken, how often to look whether it's back.
const WHILE_BROKEN: Duration = Duration::from_secs(60 * 60);
/// Two well-known songs: a single song can be missing in some countries.
const SONGS: [&str; 2] = ["midnight city m83", "blinding lights the weeknd"];

pub async fn checkup_loop(app: Arc<App>, core: Arc<Core>) {
    tokio::time::sleep(FIRST_AFTER).await;
    let mut failures = 0u32;
    loop {
        // Spotify down or Loski signed out of search have their own DMs
        // (see the watchdogs in mod.rs), so the checkup waits those out.
        if core.spotify.session().is_invalid() || core.spotify.web.is_signed_out() {
            tokio::time::sleep(WHILE_BROKEN).await;
            continue;
        }
        let wait = match checkup(&core).await {
            Ok(()) => {
                tracing::info!("Daily checkup passed: search, playback and radio work");
                failures = 0;
                app.all_clear(
                    "checkup",
                    "My daily checkup passes again: search, playing songs and radio all work.",
                )
                .await;
                EVERY
            }
            Err(e) => {
                failures += 1;
                tracing::warn!("Daily checkup failed: {e:#}");
                if failures == 1 {
                    RETRY_AFTER
                } else {
                    app.alert("checkup", &problem_text(&app, &e)).await;
                    WHILE_BROKEN
                }
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// Watches whether the computer's clock runs at the right speed, since the
/// music's speed goes by it (see `clock.rs`).
pub async fn clock_loop(app: Arc<App>) {
    let mut watch = clock::Watch::new();
    let mut every = tokio::time::interval(clock::SAMPLE_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        match watch.sample() {
            Some(off) => app.alert("clock", &clock_text(off)).await,
            None if clock::off_by().is_none() && watch.is_sure() => {
                app.all_clear(
                    "clock",
                    "This computer's clock runs at the right speed again, and so does the music.",
                )
                .await;
            }
            None => {}
        }
    }
}

fn clock_text(off: f64) -> String {
    format!(
        "This computer's clock runs {}, so the music speeds up and slows down by itself. In \
         Docker on Windows or a Mac it's usually Docker's virtual machine: two programs that \
         keep its time disagree. Restarting the computer helps for a while; the INSTALLATION \
         guide says how to fix it for good.",
        clock::in_words(off)
    )
}

fn problem_text(app: &App, e: &anyhow::Error) -> String {
    let update = match updates::newer_release(app) {
        Some(release) => format!(
            "Loski {} is out and may fix it: `.\\loski update` brings it in.",
            release.version()
        ),
        None => "Spotify may have changed something; a Loski update may be needed.".to_string(),
    };
    format!("My daily checkup found a problem: {e:#}. Music may not play. {update}")
}

async fn checkup(core: &Core) -> Result<()> {
    let mut songs = Vec::new();
    for query in SONGS {
        let found = core
            .spotify
            .web
            .search_tracks(query, 1)
            .await
            .context("searching failed")?;
        songs.extend(found.into_iter().next());
    }
    let Some(seed) = songs.first() else {
        bail!("searching found nothing");
    };

    let mut problem = None;
    for song in &songs {
        match core.spotify.check_playback(song.id).await {
            Ok(()) => {
                problem = None;
                break;
            }
            Err(e) => problem = Some(e),
        }
    }
    if let Some(e) = problem {
        return Err(e.context("a song couldn't be played"));
    }

    let radio = core.spotify.radio(seed).await.context("radio failed")?;
    if radio.tracks.is_empty() {
        bail!("radio came back empty");
    }
    Ok(())
}

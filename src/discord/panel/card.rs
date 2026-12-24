//! What the panel looks like: the song, its progress, who's in the call,
//! what's next, and the controls.

use twilight_model::channel::message::{Component, component::ButtonStyle};

use super::Look;
use crate::{
    discord::{
        cards::{self, Btn},
        friends::{self, RoomView},
        icons::{Icon, Icons},
    },
    dsp::Filter,
    engine::{Repeat, SleepState, Snapshot, Status},
    store::Crossfade,
    track::TrackInfo,
    util::{escape_md, fmt_duration_words, fmt_ms, truncate},
};

/// Songs shown under "up next" on the panel.
const UP_NEXT_SHOWN: usize = 2;

const BAR_SEGMENTS: usize = 12;

pub(super) fn progress_bar(icons: &Icons, position_ms: u32, duration_ms: u32) -> String {
    let knob = if duration_ms == 0 {
        0
    } else {
        ((position_ms as f64 / duration_ms as f64) * (BAR_SEGMENTS - 1) as f64).round() as usize
    }
    .min(BAR_SEGMENTS - 1);

    if !icons.is_ready() {
        return format!(
            "{}●{}",
            "━".repeat(knob),
            "─".repeat(BAR_SEGMENTS - 1 - knob)
        );
    }
    (0..BAR_SEGMENTS)
        .map(|i| {
            let icon = match i {
                i if i == knob => Icon::BarKnob,
                0 => Icon::BarStartOn,
                i if i < knob => Icon::BarMidOn,
                i if i == BAR_SEGMENTS - 1 => Icon::BarEndOff,
                _ => Icon::BarMidOff,
            };
            icons.md(icon)
        })
        .collect()
}

pub fn now_playing_card(
    icons: &Icons,
    accent: u32,
    snap: &Snapshot,
    banner: Option<&str>,
    look: Look,
    room: &RoomView,
) -> Component {
    let Some(track) = &snap.track else {
        let text = if snap.following {
            "**Following your Spotify.** Play something there and it'll play here."
        } else {
            "Nothing playing. Use `/play` to start."
        };
        return cards::card(Some(accent), vec![cards::text(text)]);
    };
    let finished = snap.status == Status::Idle && !snap.following && !snap.connect;
    let kicker = match (snap.following, snap.connect, snap.status) {
        (_, _, Status::Paused) => "PAUSED",
        (true, _, _) => "FOLLOWING YOUR SPOTIFY",
        (_, true, Status::Idle) => "WAITING FOR YOUR SPOTIFY APP",
        (_, true, _) => "PLAYING FROM YOUR SPOTIFY APP",
        (false, false, Status::Loading) => "STARTING",
        (false, false, Status::Playing) => "NOW PLAYING",
        (false, false, Status::Idle) => "THAT WAS THE LAST SONG",
    };

    let mut parts = Vec::new();
    match banner.filter(|_| !look.compact) {
        Some(url) => {
            let alt = format!("{} by {}", track.title, track.artists_joined());
            parts.push(cards::image(url, &alt));
        }
        None => {
            let explicit = if track.explicit { "  `Explicit`" } else { "" };
            let mut heading = format!(
                "### [{}]({}){explicit}\n**{}**",
                escape_md(&truncate(&track.title, 90)),
                track.url(),
                escape_md(&truncate(&track.artists_joined(), 100))
            );
            if !track.album.is_empty() {
                heading.push_str(&format!(" · *{}*", escape_md(&truncate(&track.album, 60))));
            }
            parts.push(cards::text_with_cover(heading, track.cover_url.as_deref()));
        }
    }

    if finished {
        let plan = if look.staying {
            "24/7 is on, so I'm staying. `/play` something, or start a radio."
        } else {
            "I'll head out in a few minutes unless you `/play` something."
        };
        parts.push(cards::text(format!("-# {kicker}\n{plan}")));
        parts.push(cards::row(vec![
            Btn::icon("loski:radio", Icon::Radio)
                .with_label("Radio from this song")
                .style(ButtonStyle::Primary)
                .build(icons),
            Btn::icon("loski:replay", Icon::Repeat)
                .with_label("Replay queue")
                .build(icons),
            Btn::icon("loski:stop", Icon::Stop)
                .with_label("Leave")
                .style(ButtonStyle::Danger)
                .build(icons),
            cards::link(&track.url(), "Open in Spotify"),
        ]));
        return cards::card(Some(accent), parts);
    }

    // Like Spotify's "playing from", for anything queued as a group.
    let from = match &track.from {
        Some(from) if !snap.following && !snap.connect => format!(" · from {from}"),
        _ => String::new(),
    };
    let mut progress = format!(
        "-# {kicker}{from}\n`{}` {} `{}`",
        fmt_ms(snap.position_ms as u64),
        progress_bar(icons, snap.position_ms, track.duration_ms),
        fmt_ms(track.duration_ms as u64)
    );
    if look.compact {
        // Up next as one line instead of a list with covers.
        if let Some(next) = snap.up_next.first().filter(|_| !snap.following) {
            progress.push_str(&format!(
                "\n-# Next: **{}** · {}",
                escape_md(&truncate(&next.title, 60)),
                escape_md(&truncate(&next.artists_joined(), 40))
            ));
        }
        parts.push(cards::text(progress));
        parts.extend(room_line(icons, room));
    } else {
        parts.push(cards::text(progress));
        parts.extend(room_line(icons, room));
        parts.push(cards::gap());
        parts.extend(up_next(snap));
        parts.push(cards::gap());
    }

    let playing = matches!(snap.status, Status::Playing | Status::Loading);
    let idle = snap.status == Status::Idle;
    // The queue's own controls only make sense for the Discord queue;
    // previous/next also work for Spotify Connect.
    let queue_mode = !snap.following && !snap.connect;
    let transport = !snap.following;
    let repeat_icon = if snap.repeat == Repeat::Track {
        Icon::RepeatOne
    } else {
        Icon::Repeat
    };
    let repeat_style = if snap.repeat == Repeat::Off {
        ButtonStyle::Secondary
    } else {
        ButtonStyle::Success
    };

    let prev = Btn::icon("loski:prev", Icon::Prev)
        .disabled(!transport)
        .build(icons);
    let toggle = Btn::icon(
        "loski:toggle",
        if playing { Icon::Pause } else { Icon::Play },
    )
    .with_label(if playing { "Pause" } else { "Play" })
    .style(ButtonStyle::Primary)
    .disabled(idle)
    .build(icons);
    let skip = Btn::icon("loski:skip", Icon::Next)
        .disabled(!transport || idle)
        .build(icons);
    let stop = Btn::icon("loski:stop", Icon::Stop)
        .style(ButtonStyle::Danger)
        .build(icons);
    let footer = footer(snap, track);
    if look.compact {
        parts.extend([
            cards::row(vec![
                prev,
                toggle,
                skip,
                Btn::icon("loski:queue", Icon::Queue)
                    .disabled(!queue_mode)
                    .build(icons),
                stop,
            ]),
            cards::row(vec![more_menu(icons, snap, true)]),
            cards::text(footer),
        ]);
        return cards::card(Some(accent), parts);
    }

    let controls = cards::row(vec![
        prev,
        toggle,
        skip,
        Btn::icon("loski:shuffle", Icon::Shuffle)
            .disabled(!queue_mode || snap.upcoming < 2)
            .build(icons),
        Btn::icon("loski:repeat", repeat_icon)
            .style(repeat_style)
            .disabled(!queue_mode)
            .build(icons),
    ]);
    let second_row = cards::row(vec![
        Btn::icon("loski:voldown", Icon::VolDown)
            .disabled(snap.volume == 0)
            .build(icons),
        Btn::icon("loski:volup", Icon::VolUp)
            .disabled(snap.volume >= 100)
            .build(icons),
        Btn::icon("loski:queue", Icon::Queue)
            .with_label("Queue")
            .disabled(!queue_mode)
            .build(icons),
        Btn::icon("loski:lyrics", Icon::Lyrics)
            .with_label("Lyrics")
            .build(icons),
        stop,
    ]);
    parts.extend([
        controls,
        second_row,
        cards::row(vec![more_menu(icons, snap, false)]),
        cards::text(footer),
    ]);
    cards::card(Some(accent), parts)
}

/// The small print under the buttons: volume, what's left, the modes that are on.
pub(super) fn footer(snap: &Snapshot, track: &TrackInfo) -> String {
    let mut footer = vec![format!("{}% volume", snap.volume)];
    if snap.upcoming > 0 {
        footer.push(format!(
            "{} in queue · {} left",
            snap.upcoming,
            fmt_duration_words(snap.upcoming_ms)
        ));
    }
    if snap.repeat != Repeat::Off {
        footer.push(format!("Repeat {}", snap.repeat.label()));
    }
    match snap.crossfade {
        Crossfade::Off => {}
        Crossfade::Secs(secs) => footer.push(format!("Crossfade {secs}s")),
        Crossfade::Auto => footer.push("Crossfade auto".to_string()),
    }
    if snap.filter != Filter::Off {
        footer.push(snap.filter.label().to_string());
    }
    match snap.sleep {
        Some(SleepState::AfterSong) => footer.push("Sleep after this song".to_string()),
        Some(SleepState::In(left)) => footer.push(format!(
            "Sleep in {} min",
            left.as_secs().div_ceil(60).max(1)
        )),
        None => {}
    }
    if snap.connect {
        footer.push("Spotify Connect".to_string());
    }
    footer.push(format!("[Open in Spotify]({})", track.url()));
    format!("-# {}", footer.join("  ·  "))
}

/// Who's listening and who liked this song, with the heart anyone in the
/// call can press. Nothing while Loski isn't in voice.
fn room_line(icons: &Icons, room: &RoomView) -> Option<Component> {
    if room.listeners.is_empty() {
        return None;
    }
    // A mic by the names of the people I listen to for voice commands.
    let mut text = format!(
        "-# LISTENING\n{}",
        friends::marked_names_list(&room.listeners, 4, &room.heard, &icons.md(Icon::Lyrics))
    );
    if !room.liked_by.is_empty() {
        text.push_str(&format!(
            "  ·  {} {}",
            icons.md(Icon::Liked),
            friends::names_list(&room.liked_by, 3)
        ));
    }
    if let Some((votes, needed)) = room.votes {
        text.push_str(&format!("  ·  skip votes {votes} of {needed}"));
    }
    let label = match room.liked_by.len() {
        0 => "Like".to_string(),
        n => n.to_string(),
    };
    let heart = Btn::icon("loski:like", Icon::Liked)
        .with_label(&label)
        .build(icons);
    Some(cards::section(text, heart))
}

/// Up next, each song with its cover, the way the Spotify app lists it.
fn up_next(snap: &Snapshot) -> Vec<Component> {
    if snap.following {
        return vec![cards::text("-# UP NEXT\nWhatever you play next on Spotify")];
    }
    if snap.up_next.is_empty() {
        return vec![cards::text(if snap.connect {
            "-# UP NEXT\nYour Spotify app is in charge. Pick another device there to go back to the queue."
        } else {
            "-# UP NEXT\nNothing yet. `/play` to add more"
        })];
    }
    let heading = if snap.connect {
        "-# UP NEXT IN YOUR SPOTIFY APP"
    } else {
        "-# UP NEXT"
    };
    let mut parts = vec![cards::text(heading)];
    for t in snap.up_next.iter().take(UP_NEXT_SHOWN) {
        let repeat = if snap.repeat == Repeat::Track && !snap.connect {
            " · on repeat"
        } else {
            ""
        };
        let line = format!(
            "**{}**\n-# {} · {}{repeat}",
            escape_md(&truncate(&t.title, 60)),
            escape_md(&truncate(&t.artists_joined(), 48)),
            fmt_ms(t.duration_ms as u64)
        );
        parts.push(cards::text_with_cover(line, t.cover_thumb_url.as_deref()));
    }
    parts
}

/// One menu for everything that doesn't need its own button: jumping
/// around, radio, the sound filters and moving the panel. The compact panel
/// also keeps the buttons it has no room for here.
fn more_menu(icons: &Icons, snap: &Snapshot, compact: bool) -> Component {
    let mut options = Vec::new();
    if compact {
        let queue_mode = !snap.following && !snap.connect;
        options.extend([
            cards::option(
                "Volume up",
                "volup",
                Some(format!("Now {}%", snap.volume)),
                Some(icons.emoji(Icon::VolUp)),
            ),
            cards::option(
                "Volume down",
                "voldown",
                None,
                Some(icons.emoji(Icon::VolDown)),
            ),
            cards::option("Lyrics", "lyrics", None, Some(icons.emoji(Icon::Lyrics))),
        ]);
        if queue_mode {
            options.extend([
                cards::option(
                    "Shuffle what's coming up",
                    "shuffle",
                    None,
                    Some(icons.emoji(Icon::Shuffle)),
                ),
                cards::option(
                    format!("Repeat: {} (change)", snap.repeat.label()),
                    "repeat",
                    Some("Off → the queue → this song".to_string()),
                    Some(icons.emoji(Icon::Repeat)),
                ),
            ]);
        }
    }
    if !snap.following {
        options.extend([
            cards::option(
                "Back 15 seconds",
                "back15",
                None,
                Some(icons.emoji(Icon::Back15)),
            ),
            cards::option(
                "Forward 15 seconds",
                "fwd15",
                None,
                Some(icons.emoji(Icon::Fwd15)),
            ),
            cards::option(
                "Jump to a time…",
                "seek",
                Some("Like 1:23, or +30 from here".to_string()),
                Some(icons.emoji(Icon::Search)),
            ),
            cards::option(
                "Start radio from this song",
                "radio",
                Some("Replaces what's coming up".to_string()),
                Some(icons.emoji(Icon::Radio)),
            ),
        ]);
    }
    // Discord shows 25 options at most, and ⏮ restarts the song too.
    if !snap.following && !compact {
        options.push(cards::option(
            "Restart this song",
            "restart",
            None,
            Some(icons.emoji(Icon::Prev)),
        ));
    }
    options.push(cards::option(
        "Scenes…",
        "scenes",
        Some("Music, sound and volume with one button".to_string()),
        Some(icons.emoji(Icon::Play)),
    ));
    for filter in Filter::ALL {
        // Speed filters would drift away from your Spotify in follow mode.
        if snap.following && filter.speed() != 1.0 {
            continue;
        }
        let current = if filter == snap.filter { " (on)" } else { "" };
        options.push(cards::option(
            format!("Sound: {}{current}", filter.label()),
            format!("filter:{}", filter.key()),
            Some(filter.description().to_string()),
            Some(icons.emoji(Icon::Filters)),
        ));
    }
    let mine_on = matches!(snap.filter, Filter::Mine(_));
    options.extend([
        cards::option(
            format!("Sound: My sound{}", if mine_on { " (on)" } else { "" }),
            "filter:mine",
            Some("Your own EQ".to_string()),
            Some(icons.emoji(Icon::Filters)),
        ),
        cards::option(
            "Change My sound…",
            "eq",
            Some("Bass, mids and treble, each up or down".to_string()),
            Some(icons.emoji(Icon::Settings)),
        ),
    ]);
    options.push(cards::option(
        "Move this panel to the bottom",
        "repost",
        Some("Handy after a busy chat".to_string()),
        Some(icons.emoji(Icon::Music)),
    ));
    let placeholder = match snap.filter {
        Filter::Off => "More: sound, jump, radio…".to_string(),
        filter => format!("Sound: {} · more…", filter.label()),
    };
    cards::select(
        "loski:more",
        &placeholder,
        snap.status == Status::Idle,
        options,
    )
}

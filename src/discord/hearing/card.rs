//! The /voice card.

use std::sync::atomic::Ordering;

use twilight_model::channel::message::{Component, component::ButtonStyle};

use super::{Note, model::picked};
use crate::{
    discord::{
        App,
        cards::{self, Btn, color},
        friends,
        icons::{Icon, Icons},
        interact::Ix,
    },
    speech, talk,
    util::{escape_md, truncate},
};

/// Slower than this, a command keeps you waiting: /voice suggests the Quick
/// speech model.
const SLOW_MS: u64 = 1500;

/// What the /voice card shows.
pub struct VoiceView {
    pub bot: String,
    pub owner: bool,
    pub on: bool,
    pub busy: bool,
    pub cpu_ok: bool,
    /// This person said yes.
    pub me: bool,
    /// Who said yes, of the people in the call.
    pub heard_here: Vec<String>,
    /// What I heard lately that this person may see.
    pub last_heard: Vec<Note>,
    /// Talking back: the voice I answer in, when it's on.
    pub talk: Option<String>,
    /// A voice for talking back is on its way: the MB it downloads.
    pub getting_voice: Option<u32>,
    /// The voices that can run on this computer, and the MB each would still
    /// download.
    pub voices: Vec<(&'static talk::Voice, u32)>,
    /// The graphics-card voice is up.
    pub server_ok: bool,
    /// Other names I answer to.
    pub names: Vec<String>,
    /// I'm in a call.
    pub in_call: bool,
    /// The speech model in use.
    pub model: &'static speech::Model,
    /// It was left to me which one.
    pub automatic: bool,
    /// The model is out of memory, with nobody to listen to.
    pub resting: bool,
    /// How long understanding a command usually takes here (ms).
    pub typical_ms: Option<u64>,
}

impl VoiceView {
    pub(super) fn read(app: &App, ix: &Ix) -> Self {
        let prefs = app.prefs();
        let me = ix.user_id.map_or(0, |u| u.get());
        let owner = ix.is_owner();
        Self {
            bot: app.name(),
            owner,
            on: app.ears.listening(),
            busy: app.ears.busy.load(Ordering::Relaxed),
            cpu_ok: speech::cpu_supported(),
            me: prefs.voice_people.contains(&me),
            heard_here: friends::listeners(app)
                .into_iter()
                .filter(|l| prefs.voice_people.contains(&l.id))
                .map(|l| l.name)
                .collect(),
            last_heard: app.ears.last_heard(me, owner),
            talk: app
                .ears
                .talker()
                .and(prefs.talk_voice.clone())
                .filter(|_| prefs.talk),
            getting_voice: *app.ears.getting_voice.lock(),
            voices: talk::VOICES
                .iter()
                .filter(|v| v.available())
                .map(|v| (v, v.download_mb(&app.cfg.data_dir)))
                .collect(),
            server_ok: app.ears.server_up.load(Ordering::Relaxed),
            names: prefs.voice_names.clone(),
            in_call: app.voice.channel().is_some(),
            model: picked(&prefs),
            automatic: prefs.voice_model.is_none(),
            resting: app.ears.listening() && app.ears.recognizer().is_none(),
            typical_ms: app.ears.typical_ms(),
        }
    }
}

/// The owner's part of the card for talking back: a menu of voices, or why
/// there's none.
fn talk_parts(view: &VoiceView) -> Vec<Component> {
    if let Some(mb) = view.getting_voice {
        let download = match mb {
            0 => String::new(),
            mb => format!(" ({mb} MB to download, once)"),
        };
        return vec![cards::text(format!(
            "-# TALKING BACK\nGetting the voice ready{download}…"
        ))];
    }
    let mut options = vec![cards::option(
        "Talking back: off",
        "off",
        Some("Answers in the chat only".to_string()),
        None,
    )];
    if view.server_ok {
        options.push(cards::option(
            "Talking back: Chatterbox",
            talk::SERVER_VOICE,
            Some("The most natural voice, on your graphics card".to_string()),
            None,
        ));
    }
    options.extend(view.voices.iter().map(|(v, mb)| {
        let mut about = v.about.to_string();
        if v.simple() {
            about.push_str("; simpler, for a slow computer");
        }
        if *mb > 0 {
            about.push_str(&format!(" · {mb} MB"));
        }
        cards::option(
            format!("Talking back: {}", v.label),
            v.key,
            Some(about),
            None,
        )
    }));
    if options.len() == 1 {
        return vec![cards::text(
            "-# TALKING BACK\nMy voices need Linux (Loski's Docker image has it) on an Intel, AMD or 64-bit ARM processor, or the graphics-card voice (see INSTALLATION.md).",
        )];
    }
    let current = view.talk.as_deref().unwrap_or("off");
    for option in &mut options {
        option.default = option.value == current;
    }
    let about = if view.server_ok {
        "I answer out loud in the call, and the music fades down while I talk."
    } else {
        "I answer out loud in the call, and the music fades down while I talk. **Heart** is the one to try first. The most natural voice, Chatterbox, needs an NVIDIA graphics card: see INSTALLATION.md."
    };
    vec![
        cards::text(format!("-# TALKING BACK\n{about}")),
        cards::row(vec![cards::select(
            "loski:voice:talk",
            "Talking back",
            false,
            options,
        )]),
    ]
}

/// The menu's choice for leaving the speech model to me.
pub(super) const AUTOMATIC: &str = "auto";

/// The owner's part of the card for the speech model: how quick it is
/// here, and a menu to pick another.
fn model_parts(view: &VoiceView) -> Vec<Component> {
    let mut text = "-# SPEECH MODEL".to_string();
    if let Some(ms) = view.typical_ms.filter(|_| view.on) {
        text.push_str(&format!(
            "\n**{}** takes about {:.1} s to understand a command on this computer.",
            view.model.label,
            ms as f32 / 1000.0
        ));
        if ms > SLOW_MS {
            text.push_str(if view.model.key == speech::MODELS[0].key {
                " That's slow: **Quick** is about 2× faster, and a little less sure of what it hears."
            } else {
                " That's slow even for this model, so expect to wait a moment after each command."
            });
        }
    }
    if view.resting {
        text.push_str(
            "\nIt's out of memory while nobody I listen to is in my call, and back within a second or two when someone is.",
        );
    }
    let mut options = vec![cards::option(
        "Speech model: Automatic",
        AUTOMATIC,
        Some("Accurate, or Quick if this computer is slow".to_string()),
        None,
    )];
    options.extend(speech::MODELS.iter().map(|m| {
        cards::option(
            format!("Speech model: {}", m.label),
            m.key,
            Some(format!("{} MB · {}", m.mb, m.about)),
            None,
        )
    }));
    let current = if view.automatic {
        AUTOMATIC
    } else {
        view.model.key
    };
    for option in &mut options {
        option.default = option.value == current;
    }
    vec![
        cards::text(text),
        cards::row(vec![cards::select(
            "loski:voice:model",
            "Speech model",
            false,
            options,
        )]),
    ]
}

/// "Last heard" lines: when, who, what I made of it and what happened.
fn last_heard_lines(notes: &[Note]) -> String {
    let lines: Vec<String> = notes
        .iter()
        .map(|n| {
            format!(
                "<t:{}:R> **{}** \"{}\" → {} · {:.1} s",
                n.at,
                escape_md(&truncate(&n.who, 32)),
                escape_md(&truncate(&n.text, 80)),
                escape_md(&truncate(n.outcome.trim_end_matches('.'), 80)),
                n.took_ms as f32 / 1000.0
            )
        })
        .collect();
    format!("-# LAST HEARD · only you see this\n{}", lines.join("\n"))
}

pub fn voice_card(icons: &Icons, view: &VoiceView) -> Component {
    let bot = escape_md(&view.bot);
    let status = if !view.cpu_ok {
        "Can't run on this computer".to_string()
    } else if view.busy {
        "Getting ready…".to_string()
    } else if !view.on {
        "Off".to_string()
    } else if !view.in_call {
        "On · I'm not in a call right now".to_string()
    } else if view.heard_here.is_empty() {
        "On · nobody in my call said yes yet".to_string()
    } else {
        format!(
            "On · in my call I listen to {}",
            friends::names_list(&view.heard_here, 6)
        )
    };
    let mut parts = vec![cards::text(format!(
        "{} **Voice commands** · beta\n-# {status}",
        icons.md(Icon::Lyrics)
    ))];
    let close = Btn::label("loski:voice:close", "Close").build(icons);
    if !view.cpu_ok {
        parts.push(cards::text(
            "This computer's processor can't run the speech model: it needs AVX2, which Intel and AMD processors from the last ten years or so have.",
        ));
        parts.push(cards::row(vec![close]));
        return cards::card(Some(color::BRAND), parts);
    }
    if view.busy {
        parts.push(cards::text(format!(
            "Getting the {} speech model ready ({} MB, once)…",
            view.model.label, view.model.mb
        )));
        return cards::card(Some(color::BRAND), parts);
    }
    if !view.on {
        if view.owner {
            parts.push(cards::text(format!(
                "Say **{bot}, skip** in the call, or pause, play *a song*, volume up…\n\nTurning them on downloads a {} MB speech model to this computer, once{}, and I stop deafening myself in calls so I can hear. I only listen to people who say yes here. What they say is turned into text on this computer and never saved or sent anywhere, though while this is a beta, what's said to me goes in my log so the commands can be tuned. Commands are in English.",
                view.model.mb,
                if view.automatic && view.model.key == speech::MODELS[0].key {
                    format!(
                        " (and a {} MB one if this computer turns out slow)",
                        speech::MODELS[1].mb
                    )
                } else {
                    String::new()
                }
            )));
            parts.extend(model_parts(view));
            parts.push(cards::row(vec![
                Btn::label("loski:voice:on", "Turn on")
                    .style(ButtonStyle::Success)
                    .build(icons),
                close,
            ]));
        } else {
            parts.push(cards::text(
                "They're off right now; whoever runs me can turn them on.",
            ));
            parts.push(cards::row(vec![close]));
        }
        return cards::card(Some(color::BRAND), parts);
    }

    parts.push(cards::divider());
    parts.push(if view.me {
        cards::section(
            "**I'm listening to you.**\n-# Short bits of what you say are turned into text on this computer and forgotten (while this is a beta, what's said to me goes in my log). A mic by your name on the panel shows it.",
            Btn::label("loski:voice:notme", "Stop listening").build(icons),
        )
    } else {
        cards::section(
            "**I'm not listening to you.**\n-# Say yes, and I'll hear commands from you in the call.",
            Btn::icon("loski:voice:me", Icon::Done)
                .with_label("Listen to me")
                .style(ButtonStyle::Success)
                .build(icons),
        )
    });
    parts.push(cards::divider());
    let mut tips = format!(
        "-# TRY SAYING \"{bot}, …\"\n\
        **Playing** pause · resume · skip · go back · stop after this song\n\
        **Volume** volume 50 · louder · quieter\n\
        **Songs** play *a song* · play *a song* next · add *a song* · something like *a song*\n\
        **Questions** what's playing · who sings this · what album is this · what's next · how long is left\n\
        **Your music** like · unlike · play my liked songs · play my playlist *name* · more like this\n\
        **Modes** shuffle · repeat this song · forward 30 seconds · sleep in 30 minutes · leave\n\
        -# Or say just \"{bot}\", then the command after my \"yes?\"."
    );
    if !view.names.is_empty() {
        tips.push_str(&format!(
            " I answer to {} too.",
            friends::names_list(&view.names, 5)
        ));
    }
    parts.push(cards::text(tips));
    if !view.last_heard.is_empty() {
        parts.push(cards::text(last_heard_lines(&view.last_heard)));
    }
    if view.owner {
        parts.push(cards::divider());
        parts.extend(talk_parts(view));
        parts.extend(model_parts(view));
        parts.push(cards::row(vec![
            Btn::label("loski:voice:names", "Other names").build(icons),
            Btn::label("loski:voice:off", "Turn off for everyone")
                .style(ButtonStyle::Danger)
                .build(icons),
        ]));
    } else if view.talk.is_some() {
        parts.push(cards::text("-# I answer out loud in the call."));
    }
    parts.push(cards::row(vec![
        Btn::icon("loski:voice:refresh", Icon::Repeat)
            .with_label("Refresh")
            .build(icons),
        close,
    ]));
    cards::card(Some(color::BRAND), parts)
}

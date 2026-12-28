//! The stats picture: a Wrapped-style card for /stats and the monthly recap,
//! drawn with the same pieces as the artwork banner, and the highlights
//! picture of Loski Wrapped. Your top song's cover sets the backdrop and the
//! colour of the chart.

use ab_glyph::{Font, GlyphId};
use image::{RgbImage, imageops::FilterType};

use crate::{
    banner::{self, Canvas, FONTS, Face, Pen, Rect, WHITE},
    color,
    stats::Moved,
};

pub const WIDTH: u32 = 1200;
pub const HEIGHT: u32 = 675;
pub const FILENAME: &str = "stats.jpg";
pub const WRAPPED_FILENAME: &str = "wrapped.jpg";
pub const PROFILE_FILENAME: &str = "profile.jpg";
pub const BOARD_FILENAME: &str = "leaderboard.jpg";

const LEFT: f32 = 64.0;
const LEFT_WIDTH: f32 = 580.0;
const RIGHT: f32 = 708.0;
const RIGHT_END: f32 = 1136.0;
const CHART_TOP: f32 = 372.0;
const CHART_BOTTOM: f32 = 590.0;

pub struct Song {
    pub title: String,
    pub artist: String,
    /// "23 plays"
    pub plays: String,
    pub cover: Option<RgbImage>,
    /// How it moved in the chart since last time.
    pub moved: Option<Moved>,
}

pub struct Artist {
    pub name: String,
    pub detail: String,
    pub moved: Option<Moved>,
}

pub struct Bar {
    pub value: u64,
    /// Written under the bar, when there's room for it.
    pub label: Option<String>,
}

/// One highlight on the Wrapped picture.
pub struct Tile {
    /// "TOP SONG"
    pub label: String,
    /// "The Diary of Jane"
    pub value: String,
    /// "Breaking Benjamin · 182 plays"
    pub detail: String,
}

/// Loski Wrapped's highlights: the year's minutes, and up to six tiles.
pub struct WrappedPicture {
    /// "LOSKI WRAPPED · 2026"
    pub kicker: String,
    /// The bot's name in the corner, from `signature`.
    pub mark: String,
    /// "41,230 minutes"
    pub headline: String,
    pub subline: String,
    pub tiles: Vec<Tile>,
    /// "LOSKI PLAYED 1,240 HOURS IN ALL", across from the kicker.
    pub aside: Option<String>,
    /// The top song's cover, for the backdrop.
    pub cover: Option<RgbImage>,
}

/// One badge on the profile picture.
pub struct BadgeTile {
    /// "HOURS"
    pub label: String,
    /// "142 hours"
    pub value: String,
    /// "108 more to reach 250"
    pub detail: String,
    /// The milestone reached (0 for none yet), and the next one.
    pub reached: u64,
    pub next: Option<u64>,
    /// How far along to the next one, from 0 to 1.
    pub progress: f32,
}

/// Someone's profile: who they are, and their badges.
pub struct ProfilePicture {
    /// "LISTENING SINCE OCTOBER 28, 2026"
    pub kicker: String,
    pub mark: String,
    pub name: String,
    pub subline: String,
    /// "MOSTLY HIP HOP", across from the kicker.
    pub aside: String,
    pub avatar: Option<RgbImage>,
    /// Their top song's cover, for the backdrop.
    pub cover: Option<RgbImage>,
    pub badges: Vec<BadgeTile>,
}

/// Someone on the leaderboard.
pub struct BoardPerson {
    pub name: String,
    /// "12h 3m"
    pub time: String,
    /// Their time next to the first one's, from 0 to 1.
    pub share: f32,
    pub avatar: Option<RgbImage>,
    pub moved: Option<Moved>,
}

/// A server's week: who listened most, and to what.
pub struct BoardPicture {
    /// "LAST WEEK · DEC 14–20"
    pub kicker: String,
    pub mark: String,
    /// Everyone's music together: "31h 12m"
    pub headline: String,
    pub subline: String,
    pub chips: Vec<String>,
    pub people: Vec<BoardPerson>,
    pub songs: Vec<Song>,
    pub artists: Vec<Artist>,
}

pub struct StatsPicture {
    /// "OCTOBER SO FAR"
    pub kicker: String,
    /// The bot's name in the corner, from `signature`.
    pub mark: String,
    /// "31h 12m"
    pub headline: String,
    /// "of music · 412 plays · 96 songs · 41 artists"
    pub subline: String,
    pub chips: Vec<String>,
    pub bars: Vec<Bar>,
    pub songs: Vec<Song>,
    pub artists: Vec<Artist>,
}

/// The face that can draw `text`, and the text without anything neither
/// bundled font has (rather than empty boxes).
fn printable(text: &str) -> (&'static Face, String) {
    if let Some(face) = banner::face_for(text) {
        return (face, text.to_string());
    }
    let face = &FONTS.noto;
    let kept: String = text
        .chars()
        .filter(|c| c.is_whitespace() || face.display.glyph_id(*c) != GlyphId(0))
        .collect();
    (face, kept.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Whether the pictures' fonts can write any of `text`.
pub fn writes(text: &str) -> bool {
    !printable(text).1.is_empty()
}

fn rgb(color: u32) -> [f32; 3] {
    [
        ((color >> 16) & 0xFF) as f32,
        ((color >> 8) & 0xFF) as f32,
        (color & 0xFF) as f32,
    ]
}

/// Lifts a dark colour so it reads on the dark backdrop.
fn readable(color: [f32; 3]) -> [f32; 3] {
    let luma = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
    if luma >= 120.0 {
        return color;
    }
    let lift = ((120.0 - luma) / 120.0).min(0.7);
    color.map(|c| c + (255.0 - c) * lift)
}

fn kicker_pen(alpha: f32) -> Pen<'static> {
    Pen {
        tracking: 2.0,
        ..Pen::white(&FONTS.bricolage.medium, 20.0, alpha)
    }
}

/// The biggest size (of `sizes`) at which `text` fits in `width`.
fn fitting(face: &'static Face, text: &str, width: f32, sizes: &[f32]) -> (f32, String) {
    for &size in sizes {
        if banner::text_width(&face.display, size, text, 0.0) <= width {
            return (size, text.to_string());
        }
    }
    let size = sizes[sizes.len() - 1];
    (size, banner::ellipsize(&face.display, size, text, width))
}

/// The cover blurred and darkened (or Loski's amber without one), with a
/// frosted panel's shadow and glass for each of `panels`.
fn backdrop(cover: Option<&RgbImage>, panels: &[Rect]) -> Canvas {
    let mut canvas = match cover {
        Some(cover) => Canvas::blurred(cover, WIDTH, HEIGHT),
        None => Canvas::from_image(&RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
            // Loski's amber, deep and dark, when there's no cover to use.
            let t = (x as f32 / WIDTH as f32 + y as f32 / HEIGHT as f32) / 2.0;
            image::Rgb([
                (120.0 - 70.0 * t) as u8,
                (64.0 - 40.0 * t) as u8,
                (40.0 + 10.0 * t) as u8,
            ])
        })),
    };
    // Like the player's artwork: vivid, darkened towards the edges, with
    // frosted panels holding the numbers and the lists.
    for (i, px) in canvas.pixels.iter_mut().enumerate() {
        let (x, y) = (i as u32 % WIDTH, i as u32 / WIDTH);
        let (u, v) = (
            x as f32 / WIDTH as f32 - 0.5,
            y as f32 / HEIGHT as f32 - 0.5,
        );
        let shade = 0.5 - 0.24 * (u * u + v * v).sqrt();
        let luma = 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
        for c in px.iter_mut() {
            let vivid = luma + (*c - luma) * 1.3;
            *c = (vivid * shade + 6.0).clamp(0.0, 255.0);
        }
    }
    for panel in panels {
        canvas.rounded_rect(
            Rect {
                y: panel.y + 14.0,
                ..*panel
            },
            [0.0; 3],
            0.18,
            24.0,
        );
        canvas.glass(*panel);
    }
    canvas
}

/// How the pictures sign the bot's name: in capitals, or LOSKI when the
/// font can't draw it.
pub fn signature(name: &str) -> String {
    let upper = name.trim().to_uppercase();
    if !upper.is_empty() && banner::covers(kicker_pen(1.0).font, &upper) {
        upper
    } else {
        "LOSKI".to_string()
    }
}

/// The bot's name in the bottom right corner.
fn sign(canvas: &mut Canvas, mark: &str) {
    let pen = kicker_pen(0.45);
    let mark = banner::ellipsize(pen.font, pen.size, mark, 360.0);
    let width = banner::text_width(pen.font, pen.size, &mark, pen.tracking);
    canvas.text(&pen, &mark, RIGHT_END - width, 664.0);
}

/// The backdrop with two panels, for the numbers and for the lists, and the
/// colour the top song's cover gives them.
fn two_panels(cover: Option<&RgbImage>) -> (Canvas, [f32; 3]) {
    let canvas = backdrop(
        cover,
        &[
            Rect {
                x: LEFT - 28.0,
                y: 40.0,
                w: LEFT_WIDTH + 56.0,
                h: 600.0,
                radius: 32.0,
            },
            Rect {
                x: RIGHT - 24.0,
                y: 40.0,
                w: RIGHT_END - RIGHT + 48.0,
                h: 600.0,
                radius: 32.0,
            },
        ],
    );
    let accent = readable(cover.map_or(rgb(0xF2A33A), |c| rgb(color::dominant_of(c))));
    (canvas, accent)
}

/// The weekly leaderboard: everyone's time together and the top listeners
/// on the left, the songs and artists on the right.
pub fn render_board(picture: &BoardPicture) -> Vec<u8> {
    let cover = picture.songs.iter().find_map(|s| s.cover.as_ref());
    let (mut canvas, accent) = two_panels(cover);
    draw_summary(
        &mut canvas,
        &picture.kicker,
        &picture.headline,
        &picture.subline,
        &picture.chips,
    );
    draw_people(&mut canvas, &picture.people, accent);
    draw_lists(&mut canvas, &picture.songs, &picture.artists, accent);
    sign(&mut canvas, &picture.mark);
    canvas.into_jpeg()
}

/// The top five listeners, each with a bar as long as their time next to
/// the first one's.
fn draw_people(canvas: &mut Canvas, people: &[BoardPerson], accent: [f32; 3]) {
    const HEIGHT: f32 = 42.0;
    const AVATAR: f32 = 32.0;
    canvas.text(&kicker_pen(0.72), "TOP LISTENERS", LEFT, 370.0);
    let end = LEFT + LEFT_WIDTH;
    for (i, person) in people.iter().take(5).enumerate() {
        let top = 386.0 + i as f32 * (HEIGHT + 6.0);
        let baseline = top + 28.5;
        let rank = Pen::white(&FONTS.bricolage.display, 22.0, 0.45);
        canvas.text(&rank, &(i + 1).to_string(), LEFT, baseline);

        let bar = Rect {
            x: LEFT + 30.0,
            y: top,
            w: LEFT_WIDTH - 30.0,
            h: HEIGHT,
            radius: HEIGHT / 2.0,
        };
        canvas.rounded_rect(bar, WHITE, 0.07, 0.0);
        let filled = Rect {
            w: (bar.w * person.share.clamp(0.0, 1.0)).max(HEIGHT),
            ..bar
        };
        canvas.rounded_rect(filled, accent, 0.45, 0.0);

        let spot = Rect {
            x: bar.x + 5.0,
            y: top + 5.0,
            w: AVATAR,
            h: AVATAR,
            radius: AVATAR / 2.0,
        };
        match &person.avatar {
            Some(img) => {
                let side = AVATAR as u32;
                let img = image::imageops::resize(img, side, side, FilterType::Lanczos3);
                canvas.image_rounded(&img, spot.x, spot.y, spot.radius);
            }
            None => canvas.rounded_rect(spot, WHITE, 0.2, 0.0),
        }

        let time = Pen::white(&FONTS.bricolage.medium, 21.0, 0.95);
        let time_width = banner::text_width(time.font, time.size, &person.time, 0.0);
        canvas.text(&time, &person.time, end - 16.0 - time_width, baseline);
        // Every time gets the same room, so the moves line up.
        draw_move(canvas, person.moved, end - 134.0, baseline - 1.5);

        let (face, name) = printable(&person.name);
        let name = if name.is_empty() {
            "Someone".to_string()
        } else {
            name
        };
        let pen = Pen::white(&face.medium, 22.0, 1.0);
        let text_x = spot.x + AVATAR + 12.0;
        let name = banner::ellipsize(pen.font, pen.size, &name, end - 164.0 - text_x);
        canvas.text(&pen, &name, text_x, baseline);
    }
}

pub fn render(picture: &StatsPicture) -> Vec<u8> {
    let cover = picture.songs.iter().find_map(|s| s.cover.as_ref());
    let (mut canvas, accent) = two_panels(cover);
    draw_summary(
        &mut canvas,
        &picture.kicker,
        &picture.headline,
        &picture.subline,
        &picture.chips,
    );
    draw_chart(&mut canvas, &picture.bars, accent);
    draw_lists(&mut canvas, &picture.songs, &picture.artists, accent);
    sign(&mut canvas, &picture.mark);
    canvas.into_jpeg()
}

/// Loski Wrapped's highlights picture: the minutes up top, then a grid of
/// tiles (top song, top artist, biggest day, longest streak…).
pub fn render_wrapped(picture: &WrappedPicture) -> Vec<u8> {
    const X: f32 = 84.0;
    const INNER: f32 = 1032.0;
    let mut canvas = backdrop(
        picture.cover.as_ref(),
        &[Rect {
            x: 40.0,
            y: 40.0,
            w: 1120.0,
            h: 600.0,
            radius: 32.0,
        }],
    );
    canvas.text(&kicker_pen(0.72), &picture.kicker, X, 100.0);
    if let Some(aside) = &picture.aside {
        let pen = kicker_pen(0.62);
        let width = banner::text_width(pen.font, pen.size, aside, pen.tracking);
        canvas.text(&pen, aside, X + INNER - width, 100.0);
    }
    let (size, headline) = fitting(
        &FONTS.bricolage,
        &picture.headline,
        INNER,
        &[104.0, 92.0, 80.0],
    );
    canvas.text(
        &Pen::white(&FONTS.bricolage.display, size, 1.0),
        &headline,
        X - 4.0,
        206.0,
    );
    let sub_pen = Pen::white(&FONTS.bricolage.regular, 26.0, 0.86);
    let subline = banner::ellipsize(sub_pen.font, sub_pen.size, &picture.subline, INNER);
    canvas.text(&sub_pen, &subline, X, 254.0);

    let (gap, width, height) = (20.0, (INNER - 40.0) / 3.0, 150.0);
    for (i, tile) in picture.tiles.iter().take(6).enumerate() {
        let (col, row) = ((i % 3) as f32, (i / 3) as f32);
        let rect = Rect {
            x: X + col * (width + gap),
            y: 290.0 + row * (height + 18.0),
            w: width,
            h: height,
            radius: 22.0,
        };
        canvas.rounded_rect(rect, WHITE, 0.09, 0.0);
        let text_x = rect.x + 24.0;
        let room = rect.w - 48.0;
        let label = kicker_pen(0.62);
        let label_text = banner::ellipsize(label.font, label.size, &tile.label, room);
        canvas.text(&label, &label_text, text_x, rect.y + 42.0);

        // A title in a script the fonts don't have gives its place to the detail.
        let (value, detail) = if printable(&tile.value).1.is_empty() {
            (tile.detail.as_str(), "")
        } else {
            (tile.value.as_str(), tile.detail.as_str())
        };
        let (face, value) = printable(value);
        let (size, value) = fitting(face, &value, room, &[34.0, 30.0, 26.0]);
        canvas.text(
            &Pen::white(&face.display, size, 1.0),
            &value,
            text_x - 2.0,
            rect.y + 92.0,
        );
        let (face, detail) = printable(detail);
        let detail_pen = Pen::white(&face.regular, 20.0, 0.72);
        let detail = banner::ellipsize(detail_pen.font, detail_pen.size, &detail, room);
        canvas.text(&detail_pen, &detail, text_x, rect.y + 128.0);
    }
    sign(&mut canvas, &picture.mark);
    canvas.into_jpeg()
}

/// "50", "1K", "2.5K": a milestone, short enough for its ring.
fn short_count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        _ if n.is_multiple_of(1_000) => format!("{}K", n / 1_000),
        _ => format!("{:.1}K", n as f64 / 1_000.0),
    }
}

/// A ring around (cx, cy), `share` of it (from the top, clockwise) drawn.
fn ring(
    canvas: &mut Canvas,
    (cx, cy): (f32, f32),
    radius: f32,
    share: f32,
    color: [f32; 3],
    alpha: f32,
) {
    const HALF: f32 = 4.0;
    let turn = share.clamp(0.0, 1.0) * std::f32::consts::TAU;
    let reach = (radius + HALF + 1.0) as i32;
    // Where the drawn part ends, for its round cap.
    let end = (cx + radius * turn.sin(), cy - radius * turn.cos());
    for py in (cy as i32 - reach)..=(cy as i32 + reach) {
        for px in (cx as i32 - reach)..=(cx as i32 + reach) {
            let (dx, dy) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
            let angle = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
            let distance = if angle <= turn {
                ((dx * dx + dy * dy).sqrt() - radius).abs()
            } else {
                let to = |(x, y): (f32, f32)| {
                    ((px as f32 + 0.5 - x).powi(2) + (py as f32 + 0.5 - y).powi(2)).sqrt()
                };
                to(end).min(to((cx, cy - radius)))
            };
            canvas.blend(
                px,
                py,
                color,
                alpha * (HALF + 0.5 - distance).clamp(0.0, 1.0),
            );
        }
    }
}

/// Someone's profile: their picture, name and numbers, then a badge for
/// each kind of milestone, with a ring that fills up towards the next.
pub fn render_profile(picture: &ProfilePicture) -> Vec<u8> {
    const X: f32 = 84.0;
    const INNER: f32 = 1032.0;
    const AVATAR: f32 = 132.0;
    let mut canvas = backdrop(
        picture.cover.as_ref(),
        &[Rect {
            x: 40.0,
            y: 40.0,
            w: 1120.0,
            h: 600.0,
            radius: 32.0,
        }],
    );
    let accent = readable(
        picture
            .cover
            .as_ref()
            .map_or(rgb(0xF2A33A), |c| rgb(color::dominant_of(c))),
    );

    let spot = Rect {
        x: X,
        y: 88.0,
        w: AVATAR,
        h: AVATAR,
        radius: AVATAR / 2.0,
    };
    let (face, mut name) = printable(&picture.name);
    if name.is_empty() {
        name = "Someone".to_string();
    }
    match &picture.avatar {
        Some(img) => {
            let side = AVATAR as u32;
            let img = image::imageops::resize(img, side, side, FilterType::Lanczos3);
            canvas.image_rounded(&img, spot.x, spot.y, spot.radius);
        }
        None => {
            canvas.rounded_rect(spot, accent, 0.45, 0.0);
            if let Some(initial) = name.chars().next() {
                let initial = initial.to_uppercase().to_string();
                let pen = Pen::white(&face.display, 64.0, 0.95);
                let width = banner::text_width(pen.font, pen.size, &initial, 0.0);
                canvas.text(&pen, &initial, X + (AVATAR - width) / 2.0, 176.0);
            }
        }
    }

    let text_x = X + AVATAR + 32.0;
    let room = X + INNER - text_x;
    let small = kicker_pen(0.72);
    let kicker_width = banner::text_width(small.font, small.size, &picture.kicker, small.tracking);
    canvas.text(&small, &picture.kicker, text_x, 110.0);
    if !picture.aside.is_empty() {
        let pen = kicker_pen(0.62);
        let width = banner::text_width(pen.font, pen.size, &picture.aside, pen.tracking);
        if kicker_width + 40.0 + width <= room {
            canvas.text(&pen, &picture.aside, X + INNER - width, 110.0);
        }
    }
    let (size, name) = fitting(face, &name, room, &[72.0, 62.0, 52.0]);
    canvas.text(
        &Pen::white(&face.display, size, 1.0),
        &name,
        text_x - 3.0,
        176.0,
    );
    let sub_pen = Pen::white(&FONTS.bricolage.regular, 26.0, 0.86);
    let subline = banner::ellipsize(sub_pen.font, sub_pen.size, &picture.subline, room);
    canvas.text(&sub_pen, &subline, text_x, 216.0);

    let (gap, width, height) = (20.0, (INNER - 40.0) / 3.0, 164.0);
    for (i, badge) in picture.badges.iter().take(6).enumerate() {
        let (col, row) = ((i % 3) as f32, (i / 3) as f32);
        let rect = Rect {
            x: X + col * (width + gap),
            y: 262.0 + row * (height + 18.0),
            w: width,
            h: height,
            radius: 22.0,
        };
        let earned = badge.reached > 0;
        canvas.rounded_rect(rect, WHITE, if earned { 0.11 } else { 0.06 }, 0.0);

        // The ring: the milestone reached inside, the way to the next around.
        let radius = 44.0;
        let center = (rect.x + 24.0 + radius, rect.y + height / 2.0);
        if earned {
            canvas.rounded_rect(
                Rect {
                    x: center.0 - 34.0,
                    y: center.1 - 34.0,
                    w: 68.0,
                    h: 68.0,
                    radius: 34.0,
                },
                accent,
                0.32,
                0.0,
            );
        }
        ring(&mut canvas, center, radius, 1.0, WHITE, 0.14);
        if badge.progress > 0.0 {
            ring(&mut canvas, center, radius, badge.progress, accent, 1.0);
        }
        let inside = short_count(if earned {
            badge.reached
        } else {
            badge.next.unwrap_or(0)
        });
        let font = &FONTS.bricolage.display;
        let (size, inside) = fitting(&FONTS.bricolage, &inside, 58.0, &[32.0, 28.0, 24.0]);
        let inside_width = banner::text_width(font, size, &inside, 0.0);
        canvas.text(
            &Pen::white(font, size, if earned { 1.0 } else { 0.4 }),
            &inside,
            center.0 - inside_width / 2.0,
            center.1 + size * 0.35,
        );

        let text_x = center.0 + radius + 22.0;
        let room = rect.x + rect.w - 18.0 - text_x;
        let label = Pen {
            size: 17.0,
            tracking: 1.6,
            ..kicker_pen(0.62)
        };
        canvas.text(&label, &badge.label, text_x, rect.y + 58.0);
        let (size, value) = fitting(&FONTS.bricolage, &badge.value, room, &[30.0, 26.0, 22.0]);
        canvas.text(
            &Pen::white(font, size, if earned { 1.0 } else { 0.8 }),
            &value,
            text_x - 1.0,
            rect.y + 94.0,
        );
        let detail = Pen::white(&FONTS.bricolage.regular, 19.0, 0.7);
        let text = banner::ellipsize(detail.font, detail.size, &badge.detail, room);
        canvas.text(&detail, &text, text_x, rect.y + 122.0);
    }
    sign(&mut canvas, &picture.mark);
    canvas.into_jpeg()
}

const UP: [f32; 3] = [132.0, 224.0, 156.0];
const DOWN: [f32; 3] = [246.0, 148.0, 132.0];

/// A small triangle, pointing up or down.
fn triangle(canvas: &mut Canvas, x: f32, y: f32, (w, h): (f32, f32), up: bool, color: [f32; 3]) {
    for py in (y as i32 - 1)..=((y + h) as i32 + 1) {
        for px in (x as i32 - 1)..=((x + w) as i32 + 1) {
            // Sixteen samples a pixel, for smooth sides.
            let inside = (0..16)
                .filter(|s| {
                    let sx = px as f32 + ((s % 4) as f32 + 0.5) / 4.0;
                    let sy = py as f32 + ((s / 4) as f32 + 0.5) / 4.0;
                    let t = (sy - y) / h;
                    let half = if up { t } else { 1.0 - t } * w / 2.0;
                    (0.0..=1.0).contains(&t) && (sx - (x + w / 2.0)).abs() <= half
                })
                .count();
            canvas.blend(px, py, color, inside as f32 / 16.0 * 0.95);
        }
    }
}

/// How something moved in the chart, centred on `center`: a triangle with
/// the number of places, or NEW. A place kept shows nothing.
fn draw_move(canvas: &mut Canvas, moved: Option<Moved>, center: f32, baseline: f32) {
    let (places, up) = match moved {
        Some(Moved::Up(n)) => (n, true),
        Some(Moved::Down(n)) => (n, false),
        Some(Moved::New) => {
            let pen = Pen {
                tracking: 0.6,
                ..Pen::white(&FONTS.bricolage.medium, 13.0, 0.75)
            };
            let width = banner::text_width(pen.font, pen.size, "NEW", pen.tracking);
            canvas.text(&pen, "NEW", center - width / 2.0, baseline - 1.0);
            return;
        }
        Some(Moved::Same) | None => return,
    };
    let color = if up { UP } else { DOWN };
    let pen = Pen {
        color,
        ..Pen::white(&FONTS.bricolage.medium, 17.0, 1.0)
    };
    let text = places.min(99).to_string();
    let width = 14.0 + banner::text_width(pen.font, pen.size, &text, 0.0);
    let left = center - width / 2.0;
    triangle(canvas, left, baseline - 10.5, (11.0, 9.0), up, color);
    canvas.text(&pen, &text, left + 14.0, baseline);
}

fn draw_summary(
    canvas: &mut Canvas,
    kicker: &str,
    headline: &str,
    subline: &str,
    chips: &[String],
) {
    canvas.text(&kicker_pen(0.72), kicker, LEFT, 92.0);

    let (size, headline) = fitting(
        &FONTS.bricolage,
        headline,
        LEFT_WIDTH,
        &[128.0, 108.0, 92.0],
    );
    canvas.text(
        &Pen::white(&FONTS.bricolage.display, size, 1.0),
        &headline,
        LEFT - 4.0,
        212.0,
    );

    let sub_pen = Pen::white(&FONTS.bricolage.regular, 26.0, 0.86);
    let subline = banner::ellipsize(sub_pen.font, sub_pen.size, subline, LEFT_WIDTH);
    canvas.text(&sub_pen, &subline, LEFT, 262.0);

    // Chips, as many as fit on one row.
    let chip_pen = Pen {
        tracking: 0.3,
        ..Pen::white(&FONTS.bricolage.medium, 20.0, 0.95)
    };
    let (height, mut x, y) = (40.0, LEFT, 292.0);
    for chip in chips {
        let width =
            banner::text_width(chip_pen.font, chip_pen.size, chip, chip_pen.tracking) + 32.0;
        if x + width > LEFT + LEFT_WIDTH {
            break;
        }
        let pill = Rect {
            x,
            y,
            w: width,
            h: height,
            radius: height / 2.0,
        };
        canvas.rounded_rect(pill, WHITE, 0.15, 0.0);
        canvas.text(&chip_pen, chip, x + 16.0, y + height * 0.68);
        x += width + 10.0;
    }
}

fn draw_chart(canvas: &mut Canvas, bars: &[Bar], accent: [f32; 3]) {
    let n = bars.len().max(1) as f32;
    let gap = match bars.len() {
        0..=7 => 18.0,
        8..=12 => 12.0,
        _ => 5.0,
    };
    let width = ((LEFT_WIDTH - gap * (n - 1.0)) / n).min(72.0);
    let max = bars.iter().map(|b| b.value).max().unwrap_or(0).max(1);
    let best = bars
        .iter()
        .enumerate()
        .filter(|(_, b)| b.value > 0)
        .max_by_key(|(_, b)| b.value)
        .map(|(i, _)| i);
    let label_pen = Pen::white(&FONTS.bricolage.regular, 18.0, 0.62);
    let full = CHART_BOTTOM - CHART_TOP;

    for (i, bar) in bars.iter().enumerate() {
        let x = LEFT + i as f32 * (width + gap);
        let (height, color, alpha) = match bar.value {
            0 => (5.0, accent, 0.28),
            v => (
                (v as f32 / max as f32 * full).max(10.0),
                if Some(i) == best { WHITE } else { accent },
                0.95,
            ),
        };
        let column = Rect {
            x,
            y: CHART_BOTTOM - height,
            w: width,
            h: height,
            radius: (width / 2.0).min(9.0),
        };
        canvas.rounded_rect(column, color, alpha, 0.0);
        if let Some(label) = &bar.label {
            let label_width = banner::text_width(label_pen.font, label_pen.size, label, 0.0);
            let lx =
                (x + width / 2.0 - label_width / 2.0).clamp(LEFT, LEFT + LEFT_WIDTH - label_width);
            canvas.text(&label_pen, label, lx, CHART_BOTTOM + 32.0);
        }
    }
}

fn draw_lists(canvas: &mut Canvas, songs: &[Song], artists: &[Artist], accent: [f32; 3]) {
    let text_x = RIGHT + 108.0;
    let text_width = RIGHT_END - text_x;
    canvas.text(&kicker_pen(0.72), "TOP SONGS", RIGHT, 92.0);
    for (i, song) in songs.iter().take(5).enumerate() {
        let top = 114.0 + i as f32 * 72.0;
        let rank = Pen::white(&FONTS.bricolage.display, 26.0, 0.45);
        // A song that moved makes room for how far under its place.
        let moving = song.moved.is_some_and(|m| m != Moved::Same);
        let baseline = if moving { top + 32.0 } else { top + 40.0 };
        canvas.text(&rank, &(i + 1).to_string(), RIGHT, baseline);
        draw_move(canvas, song.moved, RIGHT + 11.0, top + 54.0);

        let cover = Rect {
            x: RIGHT + 36.0,
            y: top + 4.0,
            w: 56.0,
            h: 56.0,
            radius: 10.0,
        };
        match &song.cover {
            Some(img) => {
                let shadow = Rect {
                    y: cover.y + 4.0,
                    ..cover
                };
                canvas.rounded_rect(shadow, [0.0; 3], 0.45, 8.0);
                let small = image::imageops::resize(img, 56, 56, FilterType::Lanczos3);
                canvas.image_rounded(&small, cover.x, cover.y, cover.radius);
            }
            None => canvas.rounded_rect(cover, accent, 0.35, 0.0),
        }

        // A title the fonts can't draw at all gives its line to the artist.
        let (title_face, title) = printable(&song.title);
        let (artist_face, artist) = printable(&song.artist);
        let (face, title, detail) = match (title.is_empty(), artist.is_empty()) {
            (false, false) => (title_face, title, format!("{artist} · {}", song.plays)),
            (false, true) => (title_face, title, song.plays.clone()),
            (true, false) => (artist_face, artist, song.plays.clone()),
            (true, true) => (
                &FONTS.bricolage,
                format!("Song {}", i + 1),
                song.plays.clone(),
            ),
        };
        let title_pen = Pen::white(&face.medium, 24.0, 1.0);
        let title = banner::ellipsize(title_pen.font, title_pen.size, &title, text_width);
        canvas.text(&title_pen, &title, text_x, top + 27.0);
        let (face, detail) = printable(&detail);
        let detail_pen = Pen::white(&face.regular, 19.0, 0.7);
        let detail = banner::ellipsize(detail_pen.font, detail_pen.size, &detail, text_width);
        canvas.text(&detail_pen, &detail, text_x, top + 53.0);
    }

    if artists.is_empty() {
        return;
    }
    canvas.text(&kicker_pen(0.72), "TOP ARTISTS", RIGHT, 506.0);
    for (i, artist) in artists.iter().take(3).enumerate() {
        let baseline = 542.0 + i as f32 * 34.0;
        let rank = Pen::white(&FONTS.bricolage.display, 22.0, 0.45);
        canvas.text(&rank, &(i + 1).to_string(), RIGHT, baseline);

        let (face, name) = printable(&artist.name);
        let name_pen = Pen::white(&face.medium, 22.0, 1.0);
        let name = banner::ellipsize(name_pen.font, name_pen.size, &name, 230.0);
        canvas.text(&name_pen, &name, RIGHT + 36.0, baseline);
        let name_width = banner::text_width(name_pen.font, name_pen.size, &name, 0.0);
        let detail_pen = Pen::white(&FONTS.bricolage.regular, 19.0, 0.7);
        let moving = artist.moved.is_some_and(|m| m != Moved::Same);
        let end = if moving {
            draw_move(canvas, artist.moved, RIGHT_END - 14.0, baseline);
            RIGHT_END - 40.0
        } else {
            RIGHT_END
        };
        let room = end - (RIGHT + 36.0 + name_width + 14.0);
        let detail = banner::ellipsize(detail_pen.font, detail_pen.size, &artist.detail, room);
        canvas.text(
            &detail_pen,
            &detail,
            RIGHT + 36.0 + name_width + 14.0,
            baseline,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(seed: u8) -> RgbImage {
        RgbImage::from_fn(64, 64, |x, y| {
            image::Rgb([
                (x as u8).wrapping_mul(3).wrapping_add(seed),
                (y as u8).wrapping_mul(2).wrapping_add(seed / 2),
                120u8.wrapping_add(seed),
            ])
        })
    }

    fn sample(days: usize, with_covers: bool) -> StatsPicture {
        StatsPicture {
            kicker: "OCTOBER SO FAR".into(),
            mark: "LOSKI".into(),
            headline: "31h 12m".into(),
            subline: "of music · 412 plays · 96 songs · 41 artists".into(),
            chips: vec![
                "9-day streak".into(),
                "+4 hr vs Sep 1–21".into(),
                "Night owl".into(),
                "This one does not fit on the row".into(),
            ],
            bars: (0..days)
                .map(|i| Bar {
                    value: [0, 40, 90, 20, 130, 75, 0, 60][i % 8] * 60_000,
                    label: (i == 0 || i + 1 == days).then(|| format!("Oct {}", i + 1)),
                })
                .collect(),
            songs: [
                "The Diary of Jane - Single Version",
                "Lost in You",
                "夜に駆ける",
                "Șapte Nopți (feat. Someone With A Long Name) - Extended Mix",
                "Always",
            ]
            .iter()
            .enumerate()
            .map(|(i, title)| Song {
                title: title.to_string(),
                artist: "Breaking Benjamin".into(),
                plays: format!("{} plays", 23 - i),
                cover: with_covers.then(|| cover(i as u8 * 40)),
                moved: [
                    Some(Moved::Up(2)),
                    None,
                    Some(Moved::New),
                    Some(Moved::Down(12)),
                    Some(Moved::Same),
                ][i],
            })
            .collect(),
            artists: vec![
                Artist {
                    name: "Breaking Benjamin".into(),
                    detail: "41 plays · 2 hr 3 min".into(),
                    moved: Some(Moved::Up(1)),
                },
                Artist {
                    name: "Three Days Grace And A Much Longer Name Than Fits".into(),
                    detail: "18 plays · 58 min".into(),
                    moved: Some(Moved::Down(1)),
                },
                Artist {
                    name: "Saliva".into(),
                    detail: "9 plays · 31 min".into(),
                    moved: None,
                },
            ],
        }
    }

    #[test]
    fn signs_with_the_bot_name() {
        assert_eq!(signature("DJ Bob"), "DJ BOB");
        assert_eq!(signature("  "), "LOSKI");
        // Names the font can't draw keep Loski's.
        assert_eq!(signature("夜に駆ける"), "LOSKI");
    }

    #[test]
    fn draws_a_picture_of_the_right_size() {
        for (name, picture) in [
            ("month", sample(21, true)),
            ("week", sample(7, false)),
            ("one", sample(1, true)),
            (
                "named",
                StatsPicture {
                    mark: signature("Thirty Two Characters Long Name!"),
                    ..sample(21, true)
                },
            ),
        ] {
            let jpeg = render(&picture);
            let img = image::load_from_memory(&jpeg).unwrap();
            assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
            if let Ok(dir) = std::env::var("LOSKI_BANNER_OUT") {
                std::fs::write(format!("{dir}/stats-{name}.jpg"), &jpeg).unwrap();
            }
        }
    }

    #[test]
    fn draws_a_wrapped_picture() {
        let tile = |label: &str, value: &str, detail: &str| Tile {
            label: label.into(),
            value: value.into(),
            detail: detail.into(),
        };
        for (name, cover, tiles) in [
            (
                "wrapped",
                Some(cover(90)),
                vec![
                    tile(
                        "TOP SONG",
                        "The Diary of Jane - Single Version",
                        "Breaking Benjamin · 182 plays",
                    ),
                    tile("TOP ARTIST", "Breaking Benjamin", "912 plays · 61 hours"),
                    tile("BIGGEST DAY", "Saturday, March 14", "5 hours 12 minutes"),
                    tile("LONGEST STREAK", "23 days", "Feb 2 – Feb 24"),
                    tile(
                        "LISTENED WITH MOST",
                        "Ana With A Very Long Nickname Indeed",
                        "41 hours together",
                    ),
                    tile(
                        "TOP GENRE",
                        "Alternative metal",
                        "then post-grunge and nu metal",
                    ),
                ],
            ),
            (
                "wrapped-few",
                None,
                vec![tile("TOP SONG", "夜に駆ける", "YOASOBI · 3 plays")],
            ),
        ] {
            let jpeg = render_wrapped(&WrappedPicture {
                kicker: "LOSKI WRAPPED · 2026".into(),
                mark: "LOSKI".into(),
                headline: "41,230 minutes".into(),
                subline: "of music · 9,812 plays · 1,204 songs · 380 artists".into(),
                tiles,
                aside: Some("LOSKI PLAYED 1,240 HOURS IN ALL".into()),
                cover,
            });
            let img = image::load_from_memory(&jpeg).unwrap();
            assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
            if let Ok(dir) = std::env::var("LOSKI_BANNER_OUT") {
                std::fs::write(format!("{dir}/{name}.jpg"), &jpeg).unwrap();
            }
        }
    }

    fn badge(label: &str, value: &str, detail: &str, reached: u64, progress: f32) -> BadgeTile {
        BadgeTile {
            label: label.into(),
            value: value.into(),
            detail: detail.into(),
            reached,
            next: Some(10),
            progress,
        }
    }

    #[test]
    fn draws_a_leaderboard() {
        let people = [
            ("Ana", "12h 3m", 1.0, Some(Moved::Up(2))),
            ("Vlad", "9h 41m", 0.8, Some(Moved::Same)),
            (
                "Someone With A Very Long Nickname Indeed",
                "4h 2m",
                0.33,
                Some(Moved::New),
            ),
            ("夜に駆ける", "58m", 0.08, Some(Moved::Down(12))),
            ("Ioana", "31s", 0.0, None),
        ];
        for (name, count) in [("board", 5), ("board-one", 1)] {
            let stats = sample(7, true);
            let jpeg = render_board(&BoardPicture {
                kicker: "LAST WEEK · DEC 14–20".into(),
                mark: "LOSKI".into(),
                headline: "31h 12m".into(),
                subline: "of music · 412 plays · 96 songs · 5 listeners".into(),
                chips: vec!["+4 hr vs Dec 7–13".into(), "Best day: Saturday".into()],
                people: people
                    .iter()
                    .take(count)
                    .enumerate()
                    .map(|(i, (name, time, share, moved))| BoardPerson {
                        name: name.to_string(),
                        time: time.to_string(),
                        share: *share,
                        avatar: (i != 1).then(|| cover(i as u8 * 60)),
                        moved: *moved,
                    })
                    .collect(),
                songs: stats.songs,
                artists: stats.artists,
            });
            let img = image::load_from_memory(&jpeg).unwrap();
            assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
            if let Ok(dir) = std::env::var("LOSKI_BANNER_OUT") {
                std::fs::write(format!("{dir}/{name}.jpg"), &jpeg).unwrap();
            }
        }
    }

    #[test]
    fn draws_a_profile() {
        for (name, who, avatar, cover) in [
            ("profile", "Ana", Some(cover(200)), Some(cover(90))),
            (
                "profile-long",
                "夜 Someone With A Very Long Nickname Indeed",
                None,
                None,
            ),
            ("profile-unprintable", "夜に駆ける", None, Some(art(2))),
        ] {
            let jpeg = render_profile(&ProfilePicture {
                kicker: "LISTENING SINCE OCTOBER 28, 2026".into(),
                mark: "LOSKI".into(),
                name: who.into(),
                subline: "142 hours 12 minutes of music · 380 songs · 96 artists".into(),
                aside: "MOSTLY ALTERNATIVE METAL".into(),
                avatar,
                cover,
                badges: vec![
                    badge("HOURS", "142 hours", "108 more to reach 250", 100, 0.28),
                    badge(
                        "SONGS",
                        "2,604 plays",
                        "2,396 more to reach 5,000",
                        2_500,
                        0.04,
                    ),
                    badge("STREAK", "23 days", "7 more to reach 30", 14, 0.56),
                    badge("ARTISTS", "96 artists", "4 more to reach 100", 50, 0.92),
                    badge("ON REPEAT", "612 plays", "As high as it goes", 500, 1.0),
                    badge("TOGETHER", "25 min", "First badge at 1", 0, 0.0),
                ],
            });
            let img = image::load_from_memory(&jpeg).unwrap();
            assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
            if let Ok(dir) = std::env::var("LOSKI_BANNER_OUT") {
                std::fs::write(format!("{dir}/{name}.jpg"), &jpeg).unwrap();
            }
        }
        assert_eq!(short_count(2_500), "2.5K");
        assert_eq!(short_count(10_000), "10K");
    }

    /// Made-up album art: a two-colour gradient with two soft blobs of light.
    fn art(seed: usize) -> RgbImage {
        const PALETTES: [[[f32; 3]; 4]; 5] = [
            [
                [16.0, 40.0, 79.0],
                [240.0, 138.0, 60.0],
                [255.0, 210.0, 90.0],
                [255.0, 95.0, 162.0],
            ],
            [
                [58.0, 13.0, 46.0],
                [176.0, 48.0, 106.0],
                [255.0, 224.0, 138.0],
                [120.0, 60.0, 200.0],
            ],
            [
                [37.0, 28.0, 92.0],
                [123.0, 224.0, 214.0],
                [58.0, 134.0, 200.0],
                [240.0, 240.0, 255.0],
            ],
            [
                [59.0, 35.0, 51.0],
                [242.0, 184.0, 165.0],
                [255.0, 241.0, 214.0],
                [181.0, 84.0, 107.0],
            ],
            [
                [31.0, 61.0, 26.0],
                [232.0, 211.0, 107.0],
                [106.0, 168.0, 79.0],
                [255.0, 250.0, 220.0],
            ],
        ];
        let [from, to, glow, spark] = PALETTES[seed % PALETTES.len()];
        RgbImage::from_fn(640, 640, |x, y| {
            let (u, v) = (x as f32 / 640.0, y as f32 / 640.0);
            let t = (u * 0.4 + v * 0.6).clamp(0.0, 1.0);
            let blob = |cx: f32, cy: f32, r: f32| {
                let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() / r;
                (1.0 - d).clamp(0.0, 1.0).powf(1.6)
            };
            let (a, b) = (blob(0.3, 0.68, 0.42), blob(0.72, 0.3, 0.36));
            let px = |i: usize| {
                let base = from[i] + (to[i] - from[i]) * t;
                let lit = base + (glow[i] - base) * a * 0.85;
                (lit + (spark[i] - lit) * b * 0.7).clamp(0.0, 255.0) as u8
            };
            image::Rgb([px(0), px(1), px(2)])
        })
    }

    /// The pictures in the README. The artwork shows The Diary of Jane, with
    /// its real cover when LOSKI_README_COVER points at it, and the stats'
    /// top songs (and Wrapped's top song) have theirs when LOSKI_README_COVERS
    /// is a folder with 1.jpg to 5.jpg (drawn ones otherwise). Run
    /// with LOSKI_README_OUT set to a folder:
    /// `cargo test readme_pictures -- --ignored`.
    #[test]
    #[ignore]
    fn readme_pictures() {
        let Ok(dir) = std::env::var("LOSKI_README_OUT") else {
            return;
        };
        let songs = [
            ("Crawl", "Breaking Benjamin"),
            ("Gherila PTM", "B.U.G. Mafia"),
            ("Zi de zi", "B.U.G. Mafia"),
            ("Rein Raus", "Rammstein"),
            ("Inis Mona", "Eluveitie"),
        ];
        let covers = std::env::var("LOSKI_README_COVERS").ok();
        let cover = |i: usize| {
            covers
                .as_ref()
                .and_then(|dir| image::open(format!("{dir}/{}.jpg", i + 1)).ok())
                .map_or_else(|| art(i), |cover| cover.to_rgb8())
        };
        let jane = std::env::var("LOSKI_README_COVER")
            .ok()
            .and_then(|path| image::open(path).ok())
            .map_or_else(|| art(0), |cover| cover.to_rgb8());
        let banner = crate::banner::render(
            &jane,
            &crate::banner::BannerText {
                title: "The Diary of Jane".into(),
                artists: "Breaking Benjamin".into(),
                album: "Phobia".into(),
                year: Some(2006),
                duration_ms: 200_000,
                explicit: false,
                genre: Some("Alternative metal".into()),
            },
            crate::banner::Style::Glass,
        )
        .expect("banner");
        std::fs::write(format!("{dir}/banner.jpg"), banner).unwrap();

        let minutes = [
            42, 65, 0, 38, 120, 95, 30, 0, 55, 80, 140, 160, 72, 0, 45, 90, 110, 64, 35, 20, 75,
            130, 185, 98, 60,
        ];
        let stats = StatsPicture {
            kicker: "OCTOBER SO FAR".into(),
            mark: "LOSKI".into(),
            headline: "31h 12m".into(),
            subline: "of music · 412 plays · 96 songs · 41 artists".into(),
            chips: vec![
                "Loski played 52h 40m".into(),
                "9-day streak".into(),
                "Mostly hip hop".into(),
            ],
            bars: minutes
                .iter()
                .enumerate()
                .map(|(i, m)| Bar {
                    value: m * 60_000,
                    label: match i {
                        0 => Some("Oct 1".into()),
                        24 => Some("Oct 25".into()),
                        _ => None,
                    },
                })
                .collect(),
            songs: songs
                .iter()
                .enumerate()
                .map(|(i, (title, artist))| Song {
                    title: title.to_string(),
                    artist: artist.to_string(),
                    plays: format!("{} plays", 23 - i * 3),
                    cover: Some(cover(i)),
                    moved: [
                        Some(Moved::Up(2)),
                        Some(Moved::Same),
                        Some(Moved::New),
                        Some(Moved::Down(1)),
                        Some(Moved::New),
                    ][i],
                })
                .collect(),
            artists: vec![
                Artist {
                    name: "B.U.G. Mafia".into(),
                    detail: "37 plays · 2 hr 26 min".into(),
                    moved: Some(Moved::Up(1)),
                },
                Artist {
                    name: "Breaking Benjamin".into(),
                    detail: "23 plays · 1 hr 32 min".into(),
                    moved: Some(Moved::Down(1)),
                },
                Artist {
                    name: "Rammstein".into(),
                    detail: "14 plays · 45 min".into(),
                    moved: None,
                },
            ],
        };
        std::fs::write(format!("{dir}/stats.jpg"), render(&stats)).unwrap();

        let tile = |label: &str, value: &str, detail: &str| Tile {
            label: label.into(),
            value: value.into(),
            detail: detail.into(),
        };
        let wrapped = WrappedPicture {
            kicker: "LOSKI WRAPPED · 2026".into(),
            mark: "LOSKI".into(),
            headline: "41,230 minutes".into(),
            subline: "of music · 9,812 plays · 1,204 songs · 380 artists".into(),
            tiles: vec![
                tile("TOP SONG", "Crawl", "Breaking Benjamin · 182 plays"),
                tile("TOP ARTIST", "B.U.G. Mafia", "912 plays · 61 hours"),
                tile("BIGGEST DAY", "Saturday, March 14", "5 hours 12 minutes"),
                tile("LONGEST STREAK", "23 days", "in a row with music"),
                tile("LISTENED WITH MOST", "David", "41 hours together"),
                tile("TOP GENRE", "Hip hop", "then alternative and folk metal"),
            ],
            aside: Some("LOSKI PLAYED 1,240 HOURS IN ALL".into()),
            cover: Some(cover(0)),
        };
        std::fs::write(format!("{dir}/wrapped.jpg"), render_wrapped(&wrapped)).unwrap();
    }

    #[test]
    fn leaves_out_what_the_fonts_cant_draw() {
        let (_, text) = printable("夜に駆ける YOASOBI");
        assert_eq!(text, "YOASOBI");
        assert_eq!(printable("Șapte Nopți").1, "Șapte Nopți");
    }
}

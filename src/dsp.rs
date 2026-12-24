//! Sound filters applied to the mixed stream before it goes to Discord:
//! EQ (biquads), speed changes (nightcore / slowed), 8D auto-panning, a
//! Freeverb-style reverb, and the wobble, crackle and warmth of old tapes and
//! records. Everything works on interleaved stereo f32 at 44.1 kHz.

use std::{collections::VecDeque, f32::consts::PI};

use crate::audio::{CHANNELS, SAMPLE_RATE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    Off,
    BassBoost,
    TrebleBoost,
    VocalBoost,
    Nightcore,
    Slowed,
    EightD,
    LoFi,
    Vaporwave,
    Underwater,
    Phone,
    ConcertHall,
    /// "My sound": your own EQ, in decibels per band (see `EQ_BANDS`).
    Mine([i8; 5]),
}

/// The bands of "My sound": name and centre frequency. The outer two are
/// shelves (everything below the bass, everything above the treble).
pub const EQ_BANDS: [(&str, f32); 5] = [
    ("Bass", 90.0),
    ("Low-mid", 300.0),
    ("Mid", 1_000.0),
    ("High-mid", 3_200.0),
    ("Treble", 9_000.0),
];
/// How far each band of "My sound" goes either way, in decibels.
pub const EQ_RANGE: i8 = 8;

impl Filter {
    pub const ALL: [Filter; 12] = [
        Filter::Off,
        Filter::BassBoost,
        Filter::TrebleBoost,
        Filter::VocalBoost,
        Filter::Nightcore,
        Filter::Slowed,
        Filter::EightD,
        Filter::LoFi,
        Filter::Vaporwave,
        Filter::Underwater,
        Filter::Phone,
        Filter::ConcertHall,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Filter::Off => "No filter",
            Filter::BassBoost => "Bass boost",
            Filter::TrebleBoost => "Treble boost",
            Filter::VocalBoost => "Vocal boost",
            Filter::Nightcore => "Nightcore",
            Filter::Slowed => "Slowed + reverb",
            Filter::EightD => "8D",
            Filter::LoFi => "Lo-fi",
            Filter::Vaporwave => "Vaporwave",
            Filter::Underwater => "Underwater",
            Filter::Phone => "Phone",
            Filter::ConcertHall => "Concert hall",
            Filter::Mine(_) => "My sound",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Filter::Off => "The song as Spotify sends it",
            Filter::BassBoost => "More low end",
            Filter::TrebleBoost => "Brighter highs",
            Filter::VocalBoost => "Voices forward, mud cut",
            Filter::Nightcore => "25% faster and higher",
            Filter::Slowed => "15% slower and lower, with a room",
            Filter::EightD => "Sound circles around your head (use headphones)",
            Filter::LoFi => "A worn record: soft highs, a wobble, some crackle",
            Filter::Vaporwave => "20% slower and lower, hazy and echoing",
            Filter::Underwater => "Muffled, as if you'd dived in",
            Filter::Phone => "Through a phone's tiny speaker",
            Filter::ConcertHall => "From the middle of a big hall",
            Filter::Mine(_) => "Your own EQ, set in /settings",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Filter::Off => "off",
            Filter::BassBoost => "bass",
            Filter::TrebleBoost => "treble",
            Filter::VocalBoost => "vocal",
            Filter::Nightcore => "nightcore",
            Filter::Slowed => "slowed",
            Filter::EightD => "8d",
            Filter::LoFi => "lofi",
            Filter::Vaporwave => "vaporwave",
            Filter::Underwater => "underwater",
            Filter::Phone => "phone",
            Filter::ConcertHall => "hall",
            Filter::Mine(_) => "mine",
        }
    }

    /// The presets; "My sound" needs your EQ, so it isn't one of them.
    pub fn from_key(key: &str) -> Option<Filter> {
        Filter::ALL.into_iter().find(|f| f.key() == key)
    }

    /// Playback speed; also shifts pitch, like a record played faster.
    pub fn speed(self) -> f64 {
        match self {
            Filter::Nightcore => 1.25,
            Filter::Slowed => 0.85,
            Filter::Vaporwave => 0.8,
            _ => 1.0,
        }
    }

    /// How far the speed sways either way, like a worn tape. It evens out,
    /// so the song keeps its time.
    fn wobble(self) -> f64 {
        match self {
            Filter::LoFi => 0.003,
            Filter::Vaporwave => 0.004,
            Filter::Underwater => 0.006,
            _ => 0.0,
        }
    }
}

/// RBJ "audio EQ cookbook" biquad, transposed direct form II, one per channel.
#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; CHANNELS],
    z2: [f32; CHANNELS],
}

enum Shape {
    LowShelf,
    HighShelf,
    Peak,
    HighPass,
    LowPass,
}

impl Biquad {
    fn new(shape: Shape, freq: f32, gain_db: f32, q: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / SAMPLE_RATE as f32;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            Shape::LowShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + k),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - k),
                    (a + 1.0) + (a - 1.0) * cos + k,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - k,
                )
            }
            Shape::HighShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + k),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - k),
                    (a + 1.0) - (a - 1.0) * cos + k,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - k,
                )
            }
            Shape::HighPass => (
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            Shape::LowPass => (
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            ..Default::default()
        }
    }

    fn process(&mut self, frame: &mut [f32]) {
        for (c, x) in frame.iter_mut().enumerate() {
            let y = self.b0 * *x + self.z1[c];
            self.z1[c] = self.b1 * *x - self.a1 * y + self.z2[c];
            self.z2[c] = self.b2 * *x - self.a2 * y;
            *x = y;
        }
    }
}

/// Feedback comb with a one-pole low-pass in the loop (Freeverb's comb).
struct Comb {
    buffer: Vec<f32>,
    index: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Self {
            buffer: vec![0.0; len],
            index: 0,
            store: 0.0,
        }
    }

    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buffer[self.index];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buffer[self.index] = input + self.store * feedback;
        self.index = (self.index + 1) % self.buffer.len();
        out
    }
}

struct Allpass {
    buffer: Vec<f32>,
    index: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Self {
            buffer: vec![0.0; len],
            index: 0,
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.buffer[self.index];
        let out = delayed - input;
        self.buffer[self.index] = input + delayed * 0.5;
        self.index = (self.index + 1) % self.buffer.len();
        out
    }
}

/// Freeverb's tunings, with the right channel's delays slightly longer for
/// width.
struct Reverb {
    combs: [Vec<Comb>; CHANNELS],
    allpasses: [Vec<Allpass>; CHANNELS],
    /// How long it rings (0 to 1), and how fast its highs die away.
    feedback: f32,
    damp: f32,
    /// How loud the music goes in: a longer ring adds up to more.
    drive: f32,
}

impl Reverb {
    fn room() -> Self {
        Self::new(1.0, 0.82, 0.25, 0.15)
    }

    /// Bigger and longer than the room, and darker, like a full hall.
    fn hall() -> Self {
        Self::new(1.9, 0.89, 0.4, 0.1)
    }

    /// `size` stretches the delays: 1 is a room.
    fn new(size: f32, feedback: f32, damp: f32, drive: f32) -> Self {
        let sized = |n: usize| (n as f32 * size) as usize;
        const COMBS: [usize; 4] = [1116, 1188, 1277, 1356];
        const ALLPASSES: [usize; 2] = [556, 441];
        const SPREAD: usize = 23;
        let channel = |offset: usize| {
            (
                COMBS
                    .iter()
                    .map(|&n| Comb::new(sized(n) + offset))
                    .collect::<Vec<_>>(),
                ALLPASSES
                    .iter()
                    .map(|&n| Allpass::new(sized(n) + offset))
                    .collect::<Vec<_>>(),
            )
        };
        let (left_combs, left_allpasses) = channel(0);
        let (right_combs, right_allpasses) = channel(SPREAD);
        Self {
            combs: [left_combs, right_combs],
            allpasses: [left_allpasses, right_allpasses],
            feedback,
            damp,
            drive,
        }
    }

    fn process(&mut self, frame: &mut [f32], wet: f32) {
        let input = (frame[0] + frame[1]) * 0.5 * self.drive;
        let (feedback, damp) = (self.feedback, self.damp);
        for (c, sample) in frame.iter_mut().enumerate() {
            let mut out: f32 = self.combs[c]
                .iter_mut()
                .map(|comb| comb.process(input, feedback, damp))
                .sum();
            for allpass in &mut self.allpasses[c] {
                out = allpass.process(out);
            }
            *sample = *sample * (1.0 - wet * 0.5) + out * wet;
        }
    }
}

/// Changes speed (and with it pitch) by reading the input at `rate` input
/// frames per output frame, with Catmull-Rom interpolation.
struct Speed {
    input: VecDeque<[f32; CHANNELS]>,
    position: f64,
}

impl Speed {
    fn new() -> Self {
        Self {
            input: VecDeque::new(),
            position: 1.0,
        }
    }

    /// Fills `out` (interleaved stereo); `pull` supplies more input frames.
    fn process(&mut self, out: &mut [f32], rate: f64, mut pull: impl FnMut(&mut Vec<f32>)) {
        let frames = out.len() / CHANNELS;
        let needed = (self.position + frames as f64 * rate).ceil() as usize + 3;
        let mut chunk = Vec::new();
        while self.input.len() < needed {
            chunk.clear();
            pull(&mut chunk);
            if chunk.is_empty() {
                break;
            }
            self.input
                .extend(chunk.as_chunks::<CHANNELS>().0.iter().map(|f| [f[0], f[1]]));
        }
        for frame in out.as_chunks_mut::<CHANNELS>().0 {
            let i = self.position.floor() as usize;
            let t = (self.position - i as f64) as f32;
            for (c, sample) in frame.iter_mut().enumerate() {
                let at = |k: usize| self.input.get(k).map_or(0.0, |f| f[c]);
                let (p0, p1, p2, p3) = (at(i.saturating_sub(1)), at(i), at(i + 1), at(i + 2));
                *sample = p1
                    + 0.5
                        * t
                        * (p2 - p0
                            + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3
                                + t * (3.0 * (p1 - p2) + p3 - p0)));
            }
            self.position += rate;
        }
        // Keep one frame of history for the next call's interpolation.
        let consumed = (self.position.floor() as usize)
            .saturating_sub(1)
            .min(self.input.len());
        self.input.drain(..consumed);
        self.position -= consumed as f64;
    }
}

/// The dust on a worn record: a soft hiss, and a crackle now and then. It
/// comes and goes with the music, so silence stays silent.
struct Dust {
    level: f32,
    /// How loud the music has been just now.
    music: f32,
    /// What's left of the last crackle, and which way it leans.
    crackle: f32,
    lean: f32,
    random: u32,
}

impl Dust {
    fn new(level: f32) -> Self {
        Self {
            level,
            music: 0.0,
            crackle: 0.0,
            lean: 0.5,
            random: 0x9e37_79b9,
        }
    }

    /// Xorshift: plenty random for noise, and cheap enough for every sample.
    fn random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random as f32 / u32::MAX as f32
    }

    fn process(&mut self, frame: &mut [f32]) {
        let loud = frame[0].abs().max(frame[1].abs());
        // Up at once, down over about a second.
        self.music = loud.max(self.music * 0.999_95);
        // Seven crackles a second or so, each its own size.
        if self.random() < 7.0 / SAMPLE_RATE as f32 {
            self.crackle = 0.3 + 0.7 * self.random();
            self.lean = self.random();
        }
        let amount = self.level * self.music.min(0.3);
        let pop = self.crackle * (self.random() * 2.0 - 1.0) * amount;
        self.crackle *= 0.96;
        let hiss = (self.random() * 2.0 - 1.0) * amount * 0.12;
        frame[0] += hiss + pop * (1.0 - self.lean) * 2.0;
        frame[1] += hiss + pop * self.lean * 2.0;
    }
}

/// Everything a filter needs, rebuilt when the filter changes.
pub struct Dsp {
    filter: Filter,
    eq: Vec<Biquad>,
    pre_gain: f32,
    speed: Speed,
    reverb: Option<(Reverb, f32)>,
    pan_phase: f32,
    wobble_phase: f64,
    /// How hard the sound is squashed, the way tape and small speakers do.
    warmth: Option<f32>,
    /// How much of the stereo is left: 0 is mono.
    width: f32,
    dust: Option<Dust>,
}

impl Dsp {
    pub fn new(filter: Filter) -> Self {
        let mut eq = Vec::new();
        let mut pre_gain = 1.0;
        let mut reverb = None;
        let mut warmth = None;
        let mut width = 1.0;
        let mut dust = None;
        match filter {
            Filter::Off | Filter::EightD => {}
            Filter::BassBoost => {
                eq.push(Biquad::new(Shape::LowShelf, 110.0, 8.0, 0.7));
                pre_gain = 0.7;
            }
            Filter::TrebleBoost => {
                eq.push(Biquad::new(Shape::HighShelf, 5_000.0, 6.0, 0.7));
                pre_gain = 0.8;
            }
            Filter::VocalBoost => {
                eq.push(Biquad::new(Shape::HighPass, 110.0, 0.0, 0.7));
                eq.push(Biquad::new(Shape::Peak, 2_800.0, 5.0, 0.9));
                pre_gain = 0.8;
            }
            Filter::Nightcore => {
                eq.push(Biquad::new(Shape::HighShelf, 6_000.0, 2.0, 0.7));
                pre_gain = 0.9;
            }
            Filter::Slowed => reverb = Some((Reverb::room(), 0.32)),
            Filter::LoFi => {
                eq.push(Biquad::new(Shape::HighPass, 90.0, 0.0, 0.7));
                eq.push(Biquad::new(Shape::LowPass, 3_800.0, 0.0, 0.7));
                eq.push(Biquad::new(Shape::Peak, 350.0, 3.0, 0.8));
                pre_gain = 0.85;
                warmth = Some(1.6);
                width = 0.6;
                dust = Some(Dust::new(0.25));
            }
            Filter::Vaporwave => {
                eq.push(Biquad::new(Shape::LowPass, 6_500.0, 0.0, 0.7));
                eq.push(Biquad::new(Shape::LowShelf, 140.0, 3.0, 0.7));
                pre_gain = 0.75;
                reverb = Some((Reverb::hall(), 0.4));
            }
            Filter::Underwater => {
                // Two in a row, for a steep drop.
                eq.push(Biquad::new(Shape::LowPass, 520.0, 0.0, 0.8));
                eq.push(Biquad::new(Shape::LowPass, 620.0, 0.0, 0.7));
                pre_gain = 0.95;
                width = 0.5;
                reverb = Some((Reverb::room(), 0.25));
            }
            Filter::Phone => {
                eq.push(Biquad::new(Shape::HighPass, 420.0, 0.0, 0.8));
                eq.push(Biquad::new(Shape::HighPass, 420.0, 0.0, 0.7));
                eq.push(Biquad::new(Shape::LowPass, 3_300.0, 0.0, 0.8));
                eq.push(Biquad::new(Shape::Peak, 1_700.0, 5.0, 1.0));
                pre_gain = 0.9;
                warmth = Some(3.0);
                width = 0.0;
            }
            Filter::ConcertHall => {
                eq.push(Biquad::new(Shape::HighShelf, 7_000.0, -2.5, 0.7));
                pre_gain = 0.85;
                reverb = Some((Reverb::hall(), 0.45));
            }
            Filter::Mine(gains) => {
                for (i, (&(_, freq), &gain)) in EQ_BANDS.iter().zip(&gains).enumerate() {
                    let gain = gain.clamp(-EQ_RANGE, EQ_RANGE) as f32;
                    let shape = match i {
                        0 => Shape::LowShelf,
                        4 => Shape::HighShelf,
                        _ => Shape::Peak,
                    };
                    eq.push(Biquad::new(
                        shape,
                        freq,
                        gain,
                        if i % 4 == 0 { 0.7 } else { 1.0 },
                    ));
                }
                // Room for the loudest boost, so it doesn't lean on the limiter.
                let boost = gains.iter().copied().max().unwrap_or(0).max(0) as f32;
                pre_gain = 10f32.powf(-boost / 20.0);
            }
        }
        if filter == Filter::EightD {
            reverb = Some((Reverb::room(), 0.12));
        }
        Self {
            filter,
            eq,
            pre_gain,
            speed: Speed::new(),
            reverb,
            pan_phase: 0.0,
            wobble_phase: 0.0,
            warmth,
            width,
            dust,
        }
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    /// Fills `out`; `pull` renders more of the mixed stream on demand.
    pub fn render(&mut self, out: &mut [f32], pull: impl FnMut(&mut Vec<f32>)) {
        let mut rate = self.filter.speed();
        let wobble = self.filter.wobble();
        if wobble > 0.0 {
            // A slow sway with a quicker, smaller one on top; both even out.
            let seconds = (out.len() / CHANNELS) as f64 / SAMPLE_RATE as f64;
            let turn = 2.0 * std::f64::consts::PI * self.wobble_phase;
            rate *= 1.0 + wobble * (0.75 * (turn * 0.5).sin() + 0.25 * (turn * 3.0).sin());
            self.wobble_phase = (self.wobble_phase + seconds) % 2.0;
        }
        if rate == 1.0 && wobble == 0.0 {
            let mut pull = pull;
            let mut chunk = Vec::with_capacity(out.len());
            while chunk.len() < out.len() {
                let before = chunk.len();
                let mut more = Vec::new();
                pull(&mut more);
                chunk.extend(more);
                if chunk.len() == before {
                    break;
                }
            }
            chunk.resize(out.len(), 0.0);
            out.copy_from_slice(&chunk[..out.len()]);
        } else {
            self.speed.process(out, rate, pull);
        }

        if self.filter == Filter::Off {
            return;
        }
        let pan_step = 2.0 * PI * 0.12 / SAMPLE_RATE as f32;
        for frame in out.as_chunks_mut::<CHANNELS>().0 {
            if self.pre_gain != 1.0 {
                frame.iter_mut().for_each(|s| *s *= self.pre_gain);
            }
            for biquad in &mut self.eq {
                biquad.process(frame);
            }
            if self.filter == Filter::EightD {
                // Equal-power pan swinging slowly between the ears.
                let pan = 0.5 + 0.42 * self.pan_phase.sin();
                let (l, r) = ((1.0 - pan).sqrt(), pan.sqrt());
                let mono = (frame[0] + frame[1]) * 0.5;
                let side = (frame[0] - frame[1]) * 0.5;
                frame[0] = (mono * l + side * 0.5) * std::f32::consts::SQRT_2;
                frame[1] = (mono * r - side * 0.5) * std::f32::consts::SQRT_2;
                self.pan_phase = (self.pan_phase + pan_step) % (2.0 * PI);
            }
            if self.width != 1.0 {
                let mono = (frame[0] + frame[1]) * 0.5;
                let side = (frame[0] - frame[1]) * 0.5 * self.width;
                frame[0] = mono + side;
                frame[1] = mono - side;
            }
            if let Some(drive) = self.warmth {
                // Quiet sounds keep their level; loud ones round off.
                frame
                    .iter_mut()
                    .for_each(|s| *s = (*s * drive).tanh() / drive.sqrt());
            }
            if let Some(dust) = &mut self.dust {
                dust.process(frame);
            }
            if let Some((reverb, wet)) = &mut self.reverb {
                reverb.process(frame, *wet);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (2.0 * PI * freq * i as f32 / SAMPLE_RATE as f32).sin() * 0.5;
                [s, s]
            })
            .collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    /// Runs a whole buffer through a filter, feeding it as input.
    fn run(filter: Filter, input: &[f32], out_frames: usize) -> Vec<f32> {
        let mut dsp = Dsp::new(filter);
        let mut source = input.chunks(882 * CHANNELS).map(<[f32]>::to_vec);
        let mut out = vec![0.0; out_frames * CHANNELS];
        for chunk in out.chunks_mut(882 * CHANNELS) {
            dsp.render(chunk, |buf| {
                if let Some(next) = source.next() {
                    buf.extend(next);
                }
            });
        }
        out
    }

    #[test]
    fn off_passes_audio_through_untouched() {
        let input = sine(440.0, 44_100);
        assert_eq!(run(Filter::Off, &input, 44_100), input);
    }

    #[test]
    fn bass_boost_raises_lows_more_than_highs() {
        let low = rms(&run(Filter::BassBoost, &sine(60.0, 44_100), 44_100)[20_000..]);
        let high = rms(&run(Filter::BassBoost, &sine(4_000.0, 44_100), 44_100)[20_000..]);
        assert!(low > high * 1.8, "low {low} high {high}");
    }

    #[test]
    fn nightcore_plays_faster_and_slowed_slower() {
        // A tone at 440 Hz should come out near 550 Hz / 374 Hz: count zero crossings.
        let crossings = |s: &[f32]| {
            s.as_chunks::<2>()
                .0
                .iter()
                .map(|f| f[0])
                .collect::<Vec<_>>()
                .windows(2)
                .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
                .count()
        };
        let input = sine(440.0, 3 * 44_100);
        let fast = crossings(&run(Filter::Nightcore, &input, 44_100)[4_000..]);
        let slow = crossings(&run(Filter::Slowed, &input, 44_100)[4_000..]);
        assert!((520..=580).contains(&fast), "nightcore pitch {fast}");
        assert!((350..=400).contains(&slow), "slowed pitch {slow}");
    }

    #[test]
    fn effects_stay_stable_and_in_range() {
        // Something low and something high: a phone plays only the high one.
        let input: Vec<f32> = sine(220.0, 3 * 44_100)
            .iter()
            .zip(sine(1_000.0, 3 * 44_100))
            .map(|(low, high)| (low + high) * 0.5)
            .collect();
        for filter in Filter::ALL {
            let out = run(filter, &input, 2 * 44_100);
            assert!(out.iter().all(|s| s.is_finite()), "{filter:?} produced NaN");
            let peak = out.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!(peak < 1.2, "{filter:?} peaked at {peak}");
            if filter != Filter::Off {
                assert!(rms(&out) > 0.05, "{filter:?} went silent");
            }
        }
    }

    #[test]
    fn eight_d_moves_sound_between_ears() {
        let out = run(Filter::EightD, &sine(440.0, 5 * 44_100), 5 * 44_100);
        let left: Vec<f32> = out.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
        let right: Vec<f32> = out.as_chunks::<2>().0.iter().map(|f| f[1]).collect();
        let window = 22_050;
        let balance: Vec<f32> = left
            .chunks(window)
            .zip(right.chunks(window))
            .map(|(l, r)| rms(l) / (rms(r) + 1e-6))
            .collect();
        let (min, max) = balance
            .iter()
            .fold((f32::MAX, 0f32), |(a, b), x| (a.min(*x), b.max(*x)));
        assert!(max / min > 2.0, "pan barely moved: {balance:?}");
    }

    #[test]
    fn muffled_and_tinny_filters_cut_what_they_should() {
        let level = |filter, freq| rms(&run(filter, &sine(freq, 44_100), 44_100)[20_000..]);
        for (filter, kept, cut) in [
            (Filter::Underwater, 200.0, 3_000.0),
            (Filter::Phone, 1_500.0, 100.0),
            (Filter::Phone, 1_500.0, 9_000.0),
            (Filter::LoFi, 500.0, 12_000.0),
            (Filter::Vaporwave, 500.0, 16_000.0),
        ] {
            let (kept, cut) = (level(filter, kept), level(filter, cut));
            assert!(kept > cut * 4.0, "{filter:?}: kept {kept}, cut {cut}");
        }
    }

    #[test]
    fn a_hall_rings_on_longer_than_a_room() {
        let mut input = sine(440.0, 22_050);
        input.resize(4 * 44_100 * CHANNELS, 0.0);
        let tail = |filter| rms(&run(filter, &input, 3 * 44_100)[2 * 44_100 * CHANNELS..]);
        assert!(tail(Filter::ConcertHall) > tail(Filter::EightD) * 3.0);
    }

    #[test]
    fn dust_and_wobble_leave_silence_and_time_alone() {
        let quiet = run(Filter::LoFi, &vec![0.0; 2 * 88_200], 44_100);
        assert_eq!(rms(&quiet), 0.0);
        // Ten seconds of output take ten seconds of the song.
        let mut dsp = Dsp::new(Filter::LoFi);
        let mut used = 0;
        for _ in 0..500 {
            dsp.render(&mut [0.0; 882 * CHANNELS], |buf| {
                used += 882;
                buf.resize(882 * CHANNELS, 0.0);
            });
        }
        assert!((440_000..=443_500).contains(&used), "{used} frames");
    }

    #[test]
    fn my_sound_follows_its_bands() {
        let bassy = Filter::Mine([6, 0, 0, 0, -6]);
        let low = rms(&run(bassy, &sine(60.0, 44_100), 44_100)[20_000..]);
        let high = rms(&run(bassy, &sine(10_000.0, 44_100), 44_100)[20_000..]);
        assert!(low > high * 2.5, "low {low} high {high}");
        // Flat is (nearly) the song as it was.
        let input = sine(440.0, 44_100);
        let flat = run(Filter::Mine([0; 5]), &input, 44_100);
        assert!((rms(&flat[20_000..]) - rms(&input[20_000..])).abs() < 0.01);
        let out = run(Filter::Mine([8; 5]), &sine(220.0, 44_100), 44_100);
        let peak = out.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak < 1.2, "boosted everything and peaked at {peak}");
    }

    #[test]
    fn filters_round_trip_through_keys() {
        for filter in Filter::ALL {
            assert_eq!(Filter::from_key(filter.key()), Some(filter));
        }
    }
}

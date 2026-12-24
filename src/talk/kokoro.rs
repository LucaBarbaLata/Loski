//! Kokoro, a small and natural voice that runs on any processor: words into
//! sounds (loqui-g2p), sounds into speech (the Kokoro model, on ONNX
//! Runtime). A short reply takes about half a second on a laptop.

use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

use anyhow::{Result, anyhow, bail};
use loqui_g2p::{Dialect, G2p, OovFallback};
use ort::{
    environment::Environment,
    session::{Session, builder::GraphOptimizationLevel},
    value::Tensor,
};

use super::{File, Speaker, Speech, for_this_computer, unpacked};

/// Kokoro v1.0 in 8 bits: as clean as the full one (325 MB), and twice as
/// quick.
pub const MODEL: File = File {
    name: "kokoro-v1.0-8bit.onnx",
    url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/onnx/model_quantized.onnx",
    sha256: "fbae9257e1e05ffc727e951ef9b9c98418e6d79f1c9b6b13bd59f5c9028a1478",
    kb: 92_361,
};

/// ONNX Runtime, by Microsoft, packed: what the model runs on.
pub const RUNTIME: Option<File> = for_this_computer(
    File {
        name: "onnxruntime-1.31.1-x86_64.tgz",
        url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.1/onnxruntime-linux-x64-1.31.1.tgz",
        sha256: "c849e36a1ef3e22d4ff217b9d1ce4a3cf5b9467b975610913ae959ad5b16bdc9",
        kb: 11_400,
    },
    File {
        name: "onnxruntime-1.31.1-aarch64.tgz",
        url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.1/onnxruntime-linux-aarch64-1.31.1.tgz",
        sha256: "5317505e2da99be65f8e2775ba3c2afd6d2961fd78aba1bd8f56159f48820c78",
        kb: 10_300,
    },
);

/// Samples a second, as Kokoro makes them.
const RATE: u32 = 24_000;
/// The most sounds Kokoro says in one go. Loski's lines are far shorter.
const MOST_SOUNDS: usize = 510;
/// Numbers a voice has for each length of line: what makes it that voice.
const STYLE: usize = 256;

/// The sounds Kokoro knows, by the number it knows them as.
#[rustfmt::skip]
const SOUNDS: [(char, i64); 114] = [
    (';', 1), (':', 2), (',', 3), ('.', 4), ('!', 5), ('?', 6), ('—', 9), ('…', 10),
    ('"', 11), ('(', 12), (')', 13), ('“', 14), ('”', 15), (' ', 16), ('\u{303}', 17), ('ʣ', 18),
    ('ʥ', 19), ('ʦ', 20), ('ʨ', 21), ('ᵝ', 22), ('ꭧ', 23), ('A', 24), ('I', 25), ('O', 31),
    ('Q', 33), ('S', 35), ('T', 36), ('W', 39), ('Y', 41), ('ᵊ', 42), ('a', 43), ('b', 44),
    ('c', 45), ('d', 46), ('e', 47), ('f', 48), ('h', 50), ('i', 51), ('j', 52), ('k', 53),
    ('l', 54), ('m', 55), ('n', 56), ('o', 57), ('p', 58), ('q', 59), ('r', 60), ('s', 61),
    ('t', 62), ('u', 63), ('v', 64), ('w', 65), ('x', 66), ('y', 67), ('z', 68), ('ɑ', 69),
    ('ɐ', 70), ('ɒ', 71), ('æ', 72), ('β', 75), ('ɔ', 76), ('ɕ', 77), ('ç', 78), ('ɖ', 80),
    ('ð', 81), ('ʤ', 82), ('ə', 83), ('ɚ', 85), ('ɛ', 86), ('ɜ', 87), ('ɟ', 90), ('ɡ', 92),
    ('ɥ', 99), ('ɨ', 101), ('ɪ', 102), ('ʝ', 103), ('ɯ', 110), ('ɰ', 111), ('ŋ', 112), ('ɳ', 113),
    ('ɲ', 114), ('ɴ', 115), ('ø', 116), ('ɸ', 118), ('θ', 119), ('œ', 120), ('ɹ', 123), ('ɾ', 125),
    ('ɻ', 126), ('ʁ', 128), ('ɽ', 129), ('ʂ', 130), ('ʃ', 131), ('ʈ', 132), ('ʧ', 133), ('ʊ', 135),
    ('ʋ', 136), ('ʌ', 138), ('ɣ', 139), ('ɤ', 140), ('χ', 142), ('ʎ', 143), ('ʒ', 147), ('ʔ', 148),
    ('ˈ', 156), ('ˌ', 157), ('ː', 158), ('ʰ', 162), ('ʲ', 164), ('↓', 169), ('→', 171), ('↗', 172),
    ('↘', 173), ('ᵻ', 177),
];

/// ONNX Runtime, unpacked from `archive` and loaded the first time it's
/// needed, and kept.
fn runtime(archive: &Path) -> Result<&'static Environment> {
    static RUNTIME: OnceLock<Result<Environment, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let library = unpacked(archive, "onnxruntime")
                .map_err(|e| format!("{e:#}"))?
                .join("lib/libonnxruntime.so.1.31.1");
            ort::init_from(library)
                .map_err(|e| e.to_string())?
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| anyhow!("ONNX Runtime didn't load: {e}"))
}

pub struct Kokoro {
    g2p: G2p,
    session: Session,
    /// The voice: `STYLE` numbers for each length of line.
    styles: Vec<f32>,
}

impl Kokoro {
    /// `archive` is `RUNTIME`, `model` is `MODEL`.
    pub fn start(archive: &Path, model: &Path, voice: &Path, british: bool) -> Result<Self> {
        let styles: Vec<f32> = std::fs::read(voice)?
            .as_chunks()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        if styles.len() < STYLE {
            bail!("the voice's file is damaged");
        }
        let dialect = if british {
            Dialect::British
        } else {
            Dialect::American
        };
        let g2p = G2p::new(dialect, OovFallback::Neural)?;
        let trouble = |e: &dyn std::fmt::Display| anyhow!("Kokoro didn't load: {e}");
        let session = Session::builder(runtime(archive)?)
            .map_err(|e| trouble(&e))?
            .with_intra_threads(threads())
            .map_err(|e| trouble(&e))?
            // Its threads sleep between replies instead of keeping watch.
            .with_intra_op_spinning(false)
            .map_err(|e| trouble(&e))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| trouble(&e))?
            .commit_from_file(model)
            .map_err(|e| trouble(&e))?;
        Ok(Self {
            g2p,
            session,
            styles,
        })
    }
}

impl Speaker for Kokoro {
    fn say(&mut self, text: &str) -> Result<Speech> {
        let sounds = sounds(&self.g2p.phonemize(text));
        if sounds.is_empty() {
            bail!("there's nothing to say in \"{text}\"");
        }
        let styles = self.styles.as_chunks::<STYLE>().0;
        let style = styles[sounds.len().min(styles.len()) - 1].to_vec();
        // A pause (0) before and after.
        let ids: Vec<i64> = [&[0], &sounds[..], &[0]].concat();
        let said = self.session.run(ort::inputs![
            "input_ids" => Tensor::from_array(([1, ids.len()], ids))?,
            "style" => Tensor::from_array(([1, STYLE], style))?,
            "speed" => Tensor::from_array(([1], vec![1.0f32]))?,
        ])?;
        let (_, samples) = said["waveform"].try_extract_tensor::<f32>()?;
        if samples.iter().any(|s| !s.is_finite()) {
            bail!("Kokoro's reply came out broken");
        }
        Ok(Speech {
            samples: Arc::new(trim(samples).to_vec()),
            rate: RATE,
        })
    }
}

/// Threads for Kokoro: more than four hardly make it quicker, and the music
/// needs its turn.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4))
}

/// Phonemes as the numbers Kokoro knows them by. What it doesn't know is
/// left out.
fn sounds(phonemes: &str) -> Vec<i64> {
    phonemes
        .chars()
        .filter_map(|c| SOUNDS.iter().find(|(s, _)| *s == c).map(|(_, id)| *id))
        .take(MOST_SOUNDS)
        .collect()
}

/// Without the silence Kokoro leaves around a line, which would only make
/// the answer later: a moment is kept, so nothing's cut off.
fn trim(samples: &[f32]) -> &[f32] {
    const QUIET: f32 = 0.004;
    const KEEP: usize = RATE as usize / 20;
    let loud = |s: &f32| s.abs() > QUIET;
    let Some(first) = samples.iter().position(loud) else {
        return samples;
    };
    let last = samples.iter().rposition(loud).unwrap_or(first);
    &samples[first.saturating_sub(KEEP)..(last + 1 + KEEP).min(samples.len())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_every_usual_line() {
        for dialect in [Dialect::American, Dialect::British] {
            let g2p = G2p::new(dialect, OovFallback::Neural).unwrap();
            for line in crate::personality::spoken_lines("Loski") {
                let phonemes = g2p.phonemize(&line);
                let unknown: String = phonemes
                    .chars()
                    .filter(|c| !SOUNDS.iter().any(|(s, _)| s == c))
                    .collect();
                assert_eq!(unknown, "", "in \"{line}\": {phonemes}");
                assert!(!sounds(&phonemes).is_empty(), "{line}");
            }
        }
    }

    #[test]
    fn says_names_no_dictionary_has() {
        let g2p = G2p::new(Dialect::American, OovFallback::Neural).unwrap();
        assert_eq!(
            g2p.phonemize("Playing Numb, by Linkin Park."),
            "plˈAɪŋ nˈʌm, bI lˈɪŋkɪn pˈɑɹk."
        );
        // Not spelled out, and nothing left unsaid.
        let gherila = g2p.phonemize("Gherila");
        assert_eq!(sounds(&gherila).len(), gherila.chars().count());
        assert!(gherila.chars().count() < 10, "{gherila}");
    }

    #[test]
    fn numbers_the_sounds() {
        assert_eq!(sounds("jˈɛs?"), [52, 156, 86, 61, 6]);
        assert_eq!(sounds("❓"), Vec::<i64>::new());
        assert_eq!(sounds(&"a".repeat(2000)).len(), MOST_SOUNDS);
    }

    #[test]
    fn trims_the_silence_around() {
        let mut samples = vec![0.001; 10_000];
        samples[4000] = 0.5;
        samples[5000] = -0.5;
        assert_eq!(trim(&samples).len(), 1001 + 2 * 1200);
        assert_eq!(trim(&[0.0; 50]).len(), 50);
        assert_eq!(trim(&[0.5, 0.5]).len(), 2);
    }
}

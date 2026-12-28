//! 16-bit mono WAVs: how the voices outside Loski answer, and how lines are
//! kept.

use std::sync::Arc;

use super::Speech;

pub fn read(bytes: &[u8]) -> Option<Speech> {
    let mut rate = None;
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = bytes.get(at + 8..(at + 8 + size).min(bytes.len()))?;
        match &bytes[at..at + 4] {
            b"fmt " => rate = Some(u32::from_le_bytes(body.get(4..8)?.try_into().ok()?)),
            b"data" => {
                let samples = body
                    .as_chunks()
                    .0
                    .iter()
                    .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                    .collect();
                return Some(Speech {
                    samples: Arc::new(samples),
                    rate: rate?,
                });
            }
            _ => {}
        }
        at += 8 + size + (size & 1);
    }
    None
}

pub fn write(speech: &Speech) -> Vec<u8> {
    let data = speech.samples.len() as u32 * 2;
    let mut bytes = Vec::with_capacity(44 + data as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + data).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    // PCM, one channel.
    bytes.extend([1, 0, 1, 0]);
    bytes.extend(speech.rate.to_le_bytes());
    bytes.extend((speech.rate * 2).to_le_bytes());
    bytes.extend([2, 0, 16, 0]);
    bytes.extend(b"data");
    bytes.extend(data.to_le_bytes());
    for sample in speech.samples.iter() {
        let pcm = (sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        bytes.extend(pcm.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes() {
        let speech = Speech {
            samples: Arc::new(vec![0.5, -1.0, 0.0, 0.25]),
            rate: 24_000,
        };
        let back = read(&write(&speech)).unwrap();
        assert_eq!(back.samples, speech.samples);
        assert_eq!(back.rate, 24_000);
        assert!(read(b"RIFF").is_none());
    }
}

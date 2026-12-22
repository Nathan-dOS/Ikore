//! The sounds of the app (`N116`): a checkpoint appeared, a run finished, a pipeline passed
//! something to another. Generated in memory like the earcons, softer than them, and never over
//! one: a note being taken has the ear of the developer (`N227`).
use crate::wav;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSound {
    /// Something waits for the developer: two notes that rise, like a question.
    Checkpoint,
    /// A run finished: three notes that come to rest.
    Finished,
    /// A pipeline passed something to another: one short, low knock.
    Handoff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Volume {
    Low,
    Medium,
    High,
}

impl AppSound {
    pub const ALL: [Self; 3] = [Self::Checkpoint, Self::Finished, Self::Handoff];
}

impl Volume {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    fn gain(self) -> f32 {
        match self {
            Self::Low => 0.05,
            Self::Medium => 0.12,
            Self::High => 0.24,
        }
    }
}

const RATE: u32 = 22_050;

/// A struck note: it starts at once and rings down, with a quiet octave above it.
fn strike(out: &mut [f32], start_ms: u32, frequency: f32, ring_ms: u32) {
    let first = (RATE * start_ms / 1000) as usize;
    let count = (RATE * ring_ms / 1000) as usize;
    for (index, sample) in out.iter_mut().skip(first).take(count).enumerate() {
        let t = index as f32 / RATE as f32;
        let part = index as f32 / count as f32;
        // 4 ms up, so it does not click; then it dies away and ends at zero.
        let attack = (t / 0.004).min(1.0);
        let decay = (-4.5 * part).exp() * (1.0 - part);
        let turn = t * frequency * std::f32::consts::TAU;
        *sample += attack * decay * (turn.sin() * 0.8 + (turn * 2.0).sin() * 0.2);
    }
}

fn render(sound: AppSound, volume: Volume) -> Vec<u8> {
    let (length_ms, notes): (u32, &[(u32, f32, u32)]) = match sound {
        AppSound::Checkpoint => (520, &[(0, 587.33, 300), (130, 783.99, 390)]),
        AppSound::Finished => (
            760,
            &[(0, 783.99, 280), (110, 659.26, 300), (220, 523.25, 540)],
        ),
        AppSound::Handoff => (200, &[(0, 392.0, 200)]),
    };
    let mut mix = vec![0.0_f32; (RATE * length_ms / 1000) as usize];
    for (start, frequency, ring) in notes {
        strike(&mut mix, *start, *frequency, *ring);
    }
    let samples: Vec<i16> = mix
        .into_iter()
        .map(|sample| (sample.clamp(-1.0, 1.0) * volume.gain() * f32::from(i16::MAX)) as i16)
        .collect();
    wav::encode_mono_16(&samples, RATE)
}

/// The WAV bytes of a sound; stable for the life of the process, as the asynchronous player
/// requires.
pub fn bytes(sound: AppSound, volume: Volume) -> &'static [u8] {
    static RENDERED: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    let rendered = RENDERED.get_or_init(|| {
        AppSound::ALL
            .iter()
            .flat_map(|sound| Volume::ALL.iter().map(|volume| render(*sound, *volume)))
            .collect()
    });
    &rendered[sound as usize * Volume::ALL.len() + volume as usize]
}

/// Plays without waiting, unless an earcon of a note is still sounding. Says whether it played.
#[cfg(windows)]
pub fn play(sound: AppSound, volume: Volume) -> bool {
    if crate::earcon::sounding() {
        return false;
    }
    crate::earcon::play_wav(bytes(sound, volume));
    true
}

#[cfg(not(windows))]
pub fn play(_sound: AppSound, _volume: Volume) -> bool {
    !crate::earcon::sounding()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(sound: AppSound, volume: Volume) -> Vec<i16> {
        bytes(sound, volume)[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect()
    }

    fn peak(samples: &[i16]) -> i32 {
        samples
            .iter()
            .map(|sample| i32::from(*sample).abs())
            .max()
            .unwrap_or_default()
    }

    #[test]
    fn the_three_sounds_are_short_and_differ_from_each_other_and_from_the_earcons() {
        use crate::earcon::Earcon;
        let mut all: Vec<&[u8]> = AppSound::ALL
            .iter()
            .map(|sound| bytes(*sound, Volume::Medium))
            .collect();
        for wav in &all {
            assert_eq!(&wav[0..4], b"RIFF");
            assert!(wav.len() < 44 + RATE as usize * 2, "under one second");
        }
        all.extend([Earcon::Start, Earcon::Saved, Earcon::Failed].map(crate::earcon::bytes));
        for (index, wav) in all.iter().enumerate() {
            assert!(all[index + 1..].iter().all(|other| other != wav));
        }
    }

    #[test]
    fn the_volume_changes_how_loud_a_sound_is_and_it_starts_and_ends_quiet() {
        for sound in AppSound::ALL {
            let levels = Volume::ALL.map(|volume| peak(&samples(sound, volume)));
            assert!(levels[0] > 0 && levels[0] < levels[1] && levels[1] < levels[2]);
            let loud = samples(sound, Volume::High);
            assert_eq!(loud[0], 0);
            assert!(peak(&loud[loud.len() - 20..]) < 40, "no click at the end");
        }
    }
}

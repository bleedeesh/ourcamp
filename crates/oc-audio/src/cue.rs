//! Short sounds of what happens in a channel (ADR-0075, 0099): a soft, low, muffled tick,
//! chosen by ear among a dozen others.
//!
//! They are computed, not recorded: nothing to ship or license, and the same sound at whatever
//! rate the output device runs. Rendered once for each mixer, before it moves to the audio
//! thread.

use std::f64::consts::TAU;

/// One sound. Its value is its place in [`bank`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Cue {
    /// You turned your microphone off.
    MicOff,
    /// You turned your microphone on.
    MicOn,
    /// Someone came into your channel, or you did.
    Joined,
    /// Someone left your channel, or you did.
    Left,
    /// A stream began in your channel.
    StreamStarted,
    /// A stream in your channel ended.
    StreamStopped,
    /// Someone began watching your stream.
    ViewerJoined,
    /// Someone stopped watching your stream.
    ViewerLeft,
    /// A message came into a chat of the camp.
    ChatMessage,
}

impl Cue {
    /// Every sound, in the order of [`bank`].
    pub const ALL: [Self; 9] = [
        Self::MicOff,
        Self::MicOn,
        Self::Joined,
        Self::Left,
        Self::StreamStarted,
        Self::StreamStopped,
        Self::ViewerJoined,
        Self::ViewerLeft,
        Self::ChatMessage,
    ];

    /// The ticks: their pitch in semitones, the seconds between them, and how loud.
    /// Rising means on or in, falling means off or out; your own stream's viewers sound an
    /// octave up, a chat message between the two.
    const fn score(self) -> Score {
        match self {
            Self::MicOff => Score {
                steps: &[0.0, -4.0],
                gap: 0.086,
                level: 0.75,
            },
            Self::MicOn => Score {
                steps: &[-4.0, 0.0],
                gap: 0.086,
                level: 0.75,
            },
            Self::Joined => Score {
                steps: &[0.0, 7.0],
                gap: 0.135,
                level: 1.0,
            },
            Self::Left => Score {
                steps: &[7.0, 0.0],
                gap: 0.147,
                level: 0.8,
            },
            Self::StreamStarted => Score {
                steps: &[0.0, 4.0, 7.0, 11.0],
                gap: 0.104,
                level: 1.0,
            },
            Self::StreamStopped => Score {
                steps: &[11.0, 7.0, 4.0, 0.0],
                gap: 0.104,
                level: 0.8,
            },
            Self::ViewerJoined => Score {
                steps: &[12.0, 16.0],
                gap: 0.098,
                level: 0.8,
            },
            Self::ViewerLeft => Score {
                steps: &[16.0, 12.0],
                gap: 0.098,
                level: 0.7,
            },
            Self::ChatMessage => Score {
                steps: &[7.0, 12.0],
                gap: 0.092,
                level: 0.8,
            },
        }
    }
}

struct Score {
    steps: &'static [f64],
    gap: f64,
    level: f64,
}

/// The lowest note, Hz: B♭2, low and round.
const ROOT: f64 = 116.54;
/// How fast a tick dies away, seconds to 1/e.
const DECAY: f64 = 0.0375;
/// How long a tick takes to come in, seconds: soft, but still a tick.
const ATTACK: f64 = 0.002;
/// Each tick a little quieter than the one before.
const STEP_DOWN: f64 = 0.08;
/// Two gentle filters take the top off, Hz: muffled, as through cloth.
const CUTOFFS: [f64; 2] = [2300.0, 4140.0];
/// The loudest a sound gets at level 1: under a voice, not over it.
const PEAK_DB: f64 = -12.0;
/// What rings after the last tick, seconds. It closes to true zero: no click at the end.
const TAIL: f64 = 0.3;
const FADE: f64 = 0.05;

/// Every sound in [`Cue::ALL`] order, interleaved stereo at `rate`.
#[must_use]
pub fn bank(rate: u32) -> Vec<Vec<f32>> {
    Cue::ALL.iter().map(|cue| render(*cue, rate)).collect()
}

/// One tick at `f` Hz, `t` seconds after it began: a pure tone that comes in over
/// [`ATTACK`] and dies within a few of its own periods.
fn tick(f: f64, t: f64) -> f64 {
    (TAU * f * t).sin() * (-t / DECAY).exp() * (t / ATTACK).min(1.0)
}

fn render(cue: Cue, rate: u32) -> Vec<f32> {
    let score = cue.score();
    let rate = f64::from(rate);
    let ticks = score.steps.len() - 1;
    let length = ((score.gap * ticks as f64 + TAIL) * rate).ceil() as usize;

    let mut sound = vec![0.0; length];
    for (index, step) in score.steps.iter().enumerate() {
        let f = ROOT * 2_f64.powf(step / 12.0);
        let level = 1.0 - STEP_DOWN * index as f64;
        let start = (index as f64 * score.gap * rate).round() as usize;
        for (i, sample) in sound[start..].iter_mut().enumerate() {
            *sample += tick(f, i as f64 / rate) * level;
        }
    }
    for cutoff in CUTOFFS {
        let a = 1.0 - (-TAU * cutoff / rate).exp();
        let mut low = 0.0;
        for sample in &mut sound {
            low += a * (*sample - low);
            *sample = low;
        }
    }

    let peak = sound.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    let gain = 10_f64.powf(PEAK_DB / 20.0) * score.level / peak;
    let fade = FADE * rate;
    let mut stereo = vec![0.0; length * 2];
    for (i, v) in sound.iter().enumerate() {
        let closing = ((length - 1 - i) as f64 / fade).min(1.0);
        let out = (v * gain * closing) as f32;
        stereo[i * 2] = out;
        stereo[i * 2 + 1] = out;
    }
    stereo
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak_db(samples: &[f32]) -> f32 {
        let peak = samples.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        20.0 * peak.log10()
    }

    #[test]
    fn the_bank_holds_every_sound_in_its_place() {
        let bank = bank(48_000);
        assert_eq!(bank.len(), Cue::ALL.len());
        for (index, cue) in Cue::ALL.iter().enumerate() {
            assert_eq!(*cue as usize, index);
            assert_eq!(bank[index], render(*cue, 48_000));
        }
    }

    #[test]
    fn every_sound_is_short_and_stays_under_a_voice() {
        for cue in Cue::ALL {
            let sound = render(cue, 48_000);
            let seconds = sound.len() as f32 / 2.0 / 48_000.0;
            assert!(seconds < 0.7, "{cue:?} lasts {seconds} s");
            let want = -12.0 + 20.0 * (cue.score().level as f32).log10();
            let peak = peak_db(&sound);
            assert!((peak - want).abs() < 0.1, "{cue:?} peaks at {peak} dB");
        }
    }

    #[test]
    fn a_sound_starts_and_ends_without_a_click() {
        for cue in Cue::ALL {
            let sound = render(cue, 48_000);
            assert!(sound[0].abs() < 1e-3, "{cue:?} starts at {}", sound[0]);
            assert_eq!(sound[sound.len() - 1], 0.0, "{cue:?}");
            assert_eq!(sound[sound.len() - 2], 0.0, "{cue:?}");
        }
    }

    #[test]
    fn both_ears_hear_the_same() {
        for cue in Cue::ALL {
            let sound = render(cue, 48_000);
            assert!(
                sound
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .all(|&[l, r]| l.to_bits() == r.to_bits()),
                "{cue:?}"
            );
        }
    }

    #[test]
    fn a_tick_is_low_and_muffled() {
        // Almost nothing is left above 4 kHz: it is a soft tick, not a click.
        let sound = render(Cue::ChatMessage, 48_000);
        let mono: Vec<f64> = sound.iter().step_by(2).map(|&v| f64::from(v)).collect();
        let energy = |samples: &[f64]| samples.iter().map(|v| v * v).sum::<f64>();
        // A first difference boosts the top: its share of the whole says how bright it is.
        let diff: Vec<f64> = mono.windows(2).map(|w| w[1] - w[0]).collect();
        let brightness = energy(&diff) / energy(&mono);
        assert!(brightness < 0.01, "{brightness}");
    }

    #[test]
    fn the_sounds_can_be_told_apart() {
        let bank = bank(48_000);
        for (i, a) in bank.iter().enumerate() {
            for b in &bank[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn another_rate_gives_the_same_length_and_level() {
        for cue in Cue::ALL {
            let at_48 = render(cue, 48_000);
            let at_44 = render(cue, 44_100);
            let ratio = at_44.len() as f32 / at_48.len() as f32;
            assert!(
                (ratio - 44_100.0 / 48_000.0).abs() < 0.01,
                "{cue:?}: {ratio}"
            );
            assert!((peak_db(&at_44) - peak_db(&at_48)).abs() < 0.2, "{cue:?}");
        }
    }

    #[test]
    fn the_sound_is_the_same_on_every_run() {
        assert_eq!(render(Cue::Joined, 48_000), render(Cue::Joined, 48_000));
    }
}

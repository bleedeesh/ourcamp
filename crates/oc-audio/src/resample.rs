//! Sample rate conversion for the microphone: whatever the device gives, 48 kHz out (ADR-0088).
//!
//! A rational polyphase FIR. The ratio `to / from` is reduced to `up / down`; the input is
//! (conceptually) stretched `up` times with zeros, low-passed below the lower of the two
//! Nyquist frequencies, and every `down`-th sample is kept. Only the taps that meet a real
//! input sample are ever multiplied, so each output costs [`Resampler::taps`] multiply-adds.
//!
//! The low-pass is a windowed sinc (Kaiser window, ~80 dB stop band). Its pass band ends at
//! 85 % of the lower Nyquist frequency and its stop band starts right at it, so nothing above
//! the new Nyquist folds back into the voice: 44.1 → 48 kHz keeps everything to 18.7 kHz,
//! 16 → 48 kHz keeps the 6.8 kHz a 16 kHz microphone has anyway. The delay is the filter's
//! half length, about 34 samples of the lower rate: under 1 ms from 44.1 kHz up, 4 ms at 8 kHz.
//!
//! ```
//! use oc_audio::resample::Resampler;
//!
//! let mut r = Resampler::new(44_100, 48_000).unwrap();
//! let mut out = Vec::new();
//! r.process(&[0.0; 441], &mut out); // 10 ms in
//! assert!((470..=490).contains(&out.len())); // about 10 ms out
//! ```

/// Stop band attenuation of the low-pass, dB.
const ATTENUATION_DB: f64 = 80.0;
/// Where the pass band ends, as a share of the lower Nyquist frequency.
const PASS: f64 = 0.85;
/// Coefficient tables above this many taps are refused: an odd rate pair with a huge
/// reduced ratio (say 47 999 → 48 000) would need megabytes. Every common rate is far below.
const MAX_COEFFS: usize = 1 << 17;

/// Converts a mono stream from one rate to another, in pieces of any size.
#[derive(Debug, Clone)]
pub struct Resampler {
    up: usize,
    down: usize,
    taps: usize,
    /// Phase `p`'s taps are `coeffs[p * taps..][..taps]`; tap `k` multiplies the input `k`
    /// samples before the newest one it reaches.
    coeffs: Vec<f32>,
    /// Input still needed: `taps - 1` samples of history and what has not been used yet.
    history: Vec<f32>,
    /// Index in `history` of the newest input sample the next output reaches.
    next: usize,
    /// Which of the `up` phases the next output takes.
    phase: usize,
}

impl Resampler {
    /// `None` if a rate is zero or the pair needs an unreasonably large filter.
    #[must_use]
    pub fn new(from: u32, to: u32) -> Option<Self> {
        if from == 0 || to == 0 {
            return None;
        }
        let common = gcd(from, to);
        let (up, down) = ((to / common) as usize, (from / common) as usize);
        let wider = up.max(down) as f64;

        // Frequencies in cycles per sample of the stretched (`up` times faster) signal; the
        // lower Nyquist frequency is 0.5 / max(up, down) there.
        let nyquist = 0.5 / wider;
        let cutoff = nyquist * (1.0 + PASS) / 2.0;
        let transition = 2.0 * std::f64::consts::PI * nyquist * (1.0 - PASS);
        let beta = 0.1102 * (ATTENUATION_DB - 8.7);
        let length = ((ATTENUATION_DB - 8.0) / (2.285 * transition)).ceil() as usize + 1;
        let taps = length.div_ceil(up);
        let total = taps * up;
        if total > MAX_COEFFS {
            return None;
        }

        let centre = (total - 1) as f64 / 2.0;
        let i0_beta = bessel_i0(beta);
        let prototype: Vec<f64> = (0..total)
            .map(|j| {
                let t = j as f64 - centre;
                let x = 2.0 * cutoff * t;
                let sinc = if x == 0.0 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                let edge = t / centre.max(1.0);
                let window = bessel_i0(beta * (1.0 - edge * edge).max(0.0).sqrt()) / i0_beta;
                2.0 * cutoff * sinc * window
            })
            .collect();
        // Unity gain at 0 Hz: each phase sees every `up`-th tap, so the whole sums to `up`.
        let scale = up as f64 / prototype.iter().sum::<f64>();

        let mut coeffs = vec![0.0; total];
        for p in 0..up {
            for k in 0..taps {
                coeffs[p * taps + k] = (prototype[p + k * up] * scale) as f32;
            }
        }
        Some(Self {
            up,
            down,
            taps,
            coeffs,
            history: vec![0.0; taps - 1],
            next: taps - 1,
            phase: 0,
        })
    }

    /// Multiply-adds per output sample.
    #[must_use]
    pub fn taps(&self) -> usize {
        self.taps
    }

    /// Converts `input` and appends the result to `out`. Pieces may be of any size; the
    /// output is the same as for everything at once.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.history.extend_from_slice(input);
        while self.next < self.history.len() {
            let newest = self.next;
            let taps = &self.coeffs[self.phase * self.taps..][..self.taps];
            let window = &self.history[newest + 1 - self.taps..=newest];
            // `window` runs oldest to newest, the taps newest first.
            let y: f32 = taps
                .iter()
                .zip(window.iter().rev())
                .map(|(h, x)| h * x)
                .sum();
            out.push(y);

            self.phase += self.down;
            self.next += self.phase / self.up;
            self.phase %= self.up;
        }
        // Keep only what the next output can still reach.
        let used = (self.next + 1 - self.taps).min(self.history.len());
        self.history.drain(..used);
        self.next -= used;
    }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The modified Bessel function of the first kind, order 0, for the Kaiser window.
fn bessel_i0(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..64 {
        term *= quarter / f64::from(k * k);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn sine(rate: u32, hz: f64, seconds: f64, amplitude: f64) -> Vec<f32> {
        let n = (f64::from(rate) * seconds) as usize;
        (0..n)
            .map(|i| (amplitude * (2.0 * PI * hz * i as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    fn convert(from: u32, to: u32, input: &[f32]) -> Vec<f32> {
        let mut r = Resampler::new(from, to).expect("a usual pair");
        let mut out = Vec::new();
        r.process(input, &mut out);
        out
    }

    /// Fits a sine of `hz` to the steady middle of `signal` (no delay to know): its amplitude
    /// and what is left once it is taken away, both in dB relative to full scale.
    fn fit(signal: &[f32], rate: u32, hz: f64) -> (f64, f64) {
        let middle = &signal[signal.len() / 4..signal.len() * 3 / 4];
        let step = 2.0 * PI * hz / f64::from(rate);
        let at = |i: usize| (step * i as f64).sin_cos();
        let (mut sin_sum, mut cos_sum) = (0.0, 0.0);
        for (i, &x) in middle.iter().enumerate() {
            let (sin, cos) = at(i);
            sin_sum += f64::from(x) * sin;
            cos_sum += f64::from(x) * cos;
        }
        let count = middle.len() as f64;
        let (sin_part, cos_part) = (2.0 * sin_sum / count, 2.0 * cos_sum / count);
        let residual = middle
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let (sin, cos) = at(i);
                let error = f64::from(x) - sin_part * sin - cos_part * cos;
                error * error
            })
            .sum::<f64>()
            / count;
        let db = |v: f64| 20.0 * v.max(1e-12).log10();
        (
            db(sin_part.hypot(cos_part)),
            db(residual.sqrt() * 2f64.sqrt()),
        )
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_level_through_usual_rates() {
        for from in [
            8_000, 16_000, 22_050, 32_000, 44_100, 88_200, 96_000, 192_000,
        ] {
            let out = convert(from, 48_000, &sine(from, 1000.0, 1.0, 0.5));
            let (level, rest) = fit(&out, 48_000, 1000.0);
            assert!(
                (level - (-6.02)).abs() < 0.01,
                "{from} Hz: level {level:.3} dB"
            );
            assert!(rest < -75.0, "{from} Hz: {rest:.1} dB of something else");
        }
    }

    #[test]
    fn the_length_follows_the_ratio() {
        for from in [16_000, 44_100, 96_000] {
            let out = convert(from, 48_000, &vec![0.0; from as usize]);
            assert!(
                (47_990..=48_000).contains(&out.len()),
                "{from}: {}",
                out.len()
            );
        }
    }

    #[test]
    fn high_notes_survive_up_to_the_pass_band_edge() {
        let out = convert(44_100, 48_000, &sine(44_100, 18_000.0, 1.0, 0.5));
        let (level, _) = fit(&out, 48_000, 18_000.0);
        assert!((level - (-6.02)).abs() < 0.01, "18 kHz: {level:.3} dB");
    }

    #[test]
    fn nothing_above_the_new_nyquist_folds_back() {
        // 30 kHz at 96 kHz would land on 18 kHz at 48 kHz.
        let out = convert(96_000, 48_000, &sine(96_000, 30_000.0, 1.0, 0.5));
        let (level, _) = fit(&out, 48_000, 18_000.0);
        assert!(level < -75.0, "folded back at {level:.1} dB");
    }

    #[test]
    fn pieces_of_any_size_give_the_same_samples() {
        let input = sine(44_100, 440.0, 0.3, 0.8);
        let whole = convert(44_100, 48_000, &input);
        let mut r = Resampler::new(44_100, 48_000).unwrap();
        let mut pieces = Vec::new();
        let mut rest = input.as_slice();
        for size in [1, 441, 7, 0, 1000, 3].iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (now, later) = rest.split_at((*size).min(rest.len()));
            r.process(now, &mut pieces);
            rest = later;
        }
        assert_eq!(pieces, whole);
    }

    #[test]
    fn the_delay_is_small() {
        for (from, most_ms) in [
            (8_000, 4.5),
            (16_000, 2.2),
            (22_050, 1.6),
            (44_100, 0.8),
            (96_000, 0.8),
        ] {
            let r = Resampler::new(from, 48_000).unwrap();
            let seconds = (r.taps * r.up) as f64 / 2.0 / (f64::from(from) * r.up as f64);
            assert!(
                seconds * 1000.0 < most_ms,
                "{from} Hz: {:.2} ms",
                seconds * 1000.0
            );
        }
    }

    #[test]
    fn odd_pairs_are_refused() {
        assert!(Resampler::new(0, 48_000).is_none());
        assert!(Resampler::new(47_999, 48_000).is_none());
    }
}

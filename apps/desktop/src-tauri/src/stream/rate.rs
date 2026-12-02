//! The rate a stream is encoded at (ADR-0109, 0114). Every viewer gets the picture at the size
//! and frame rate the streamer chose. What a slow line costs is bitrate: the encoder follows what
//! the streamer's line to the camp carries, but never goes below half the ceiling
//! ([`full_target`]): a slow moment must not turn the picture to mush.

/// The part of a line's estimate the picture takes: the rest is for sound, retransmissions and
/// the estimate being wrong.
const SHARE: f64 = 0.9;

/// The least the picture goes down to on a slow line, from the ceiling.
#[must_use]
pub const fn floor(ceiling: u32) -> u32 {
    ceiling / 2
}

/// The rate the picture is encoded at: what the weakest line it goes on carries, between
/// [`floor`] and the ceiling. With nothing measured, the ceiling.
#[must_use]
pub fn full_target(ceiling: u32, estimates: impl IntoIterator<Item = u32>) -> u32 {
    let weakest = estimates
        .into_iter()
        .map(|bps| (f64::from(bps) * SHARE) as u32)
        .min()
        .unwrap_or(ceiling);
    weakest.clamp(floor(ceiling), ceiling)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CEILING: u32 = 10_000_000;

    #[test]
    fn the_picture_goes_at_the_weakest_line_but_not_below_half() {
        assert_eq!(full_target(CEILING, []), CEILING, "nobody to measure");
        assert_eq!(full_target(CEILING, [50_000_000, 30_000_000]), CEILING);
        assert_eq!(full_target(CEILING, [50_000_000, 8_000_000]), 7_200_000);
        assert_eq!(full_target(CEILING, [1_000_000]), 5_000_000, "the floor");
    }
}

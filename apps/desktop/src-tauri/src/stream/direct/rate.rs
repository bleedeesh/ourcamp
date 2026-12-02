//! The rate of the full layer of a direct stream, decided by the streamer from its own
//! connections (ADR-0081). Every viewer with a direct connection gets the full layer, at the
//! size and frame rate the streamer chose: nothing moves them to the light one (ADR-0109).
//! What a slow line costs is bitrate: the full layer is encoded once, at the rate the weakest
//! of them carries, but never below half the ceiling ([`full_target`]): one slow line must not
//! spoil the picture for all.

/// The part of a line's estimate the full layer takes: the rest is for sound, retransmissions
/// and the estimate being wrong.
const SHARE: f64 = 0.9;

/// The least the full layer goes down to for a slow viewer, from the ceiling.
#[must_use]
pub const fn floor(ceiling: u32) -> u32 {
    ceiling / 2
}

/// The rate the full layer is encoded at: what the weakest line it goes to carries, between
/// [`floor`] and the ceiling. With nobody to measure, the ceiling.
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
    fn the_full_layer_goes_at_the_weakest_line_but_not_below_half() {
        assert_eq!(full_target(CEILING, []), CEILING, "nobody to measure");
        assert_eq!(full_target(CEILING, [50_000_000, 30_000_000]), CEILING);
        assert_eq!(full_target(CEILING, [50_000_000, 8_000_000]), 7_200_000);
        assert_eq!(full_target(CEILING, [1_000_000]), 5_000_000, "the floor");
    }
}

//! Which picture a viewer of a direct stream gets, decided by the streamer from its own
//! connection to them (ADR-0081). This takes the place of the viewer's ladder (ADR-0065): the
//! streamer sees each viewer's line in its estimate and needs nobody's word for it.
//!
//! - The full layer goes to everyone it fits. It is encoded once, at the rate the weakest of
//!   them carries, but never below half the ceiling ([`full_target`]): one slow line must not
//!   spoil the picture for all.
//! - A viewer whose line does not carry even that half for a few seconds gets the light layer.
//! - From the light layer the full one is tried again: at once when the estimate shows room,
//!   otherwise after a wait that doubles after each failed try.
//!
//! Pure: time comes in from outside, so the tests run in no time.

use std::time::Duration;

/// Which encoder's pictures go to a viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Full,
    Light,
}

/// A connection's estimate needs this long to find its feet before it says anything.
pub const GRACE: Duration = Duration::from_secs(5);
/// The line is short for this long before the viewer goes to the light layer: not a blip.
pub const SHORT: Duration = Duration::from_secs(3);
/// After the first fall, the first try of the full layer.
pub const FIRST_WAIT: Duration = Duration::from_secs(60);
/// Tries never wait longer than this.
pub const LONGEST_WAIT: Duration = Duration::from_secs(600);
/// A try that held this long is a success: the waits start over.
pub const HELD: Duration = Duration::from_secs(20);

/// Room shown on the light layer that is enough to go back at once: the estimate, when the
/// light one is all that goes, rarely shows much more than it needs.
const ROOM_TO_RETURN: f64 = 1.2;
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

/// One viewer's layer, over time.
#[derive(Debug)]
pub struct Choice {
    layer: Layer,
    began: Duration,
    /// Since when the line has been too short for the full layer.
    short_since: Option<Duration>,
    /// On the full layer again after a fall: since when.
    trying_since: Option<Duration>,
    /// The wait after the next fall.
    wait: Duration,
    /// On the light layer: when to try the full one.
    next_try: Duration,
}

impl Choice {
    /// A new viewer, on the full layer.
    #[must_use]
    pub const fn new(now: Duration) -> Self {
        Self {
            layer: Layer::Full,
            began: now,
            short_since: None,
            trying_since: None,
            wait: FIRST_WAIT,
            next_try: now,
        }
    }

    #[must_use]
    pub const fn layer(&self) -> Layer {
        self.layer
    }

    /// One look at the connection: `available` is its estimate of the line, in bits per
    /// second, `None` before it has one. Returns the new layer when it changes.
    pub fn tick(&mut self, now: Duration, available: Option<u32>, ceiling: u32) -> Option<Layer> {
        let available = available?;
        let floor = floor(ceiling);
        match self.layer {
            Layer::Full => {
                if available >= floor || now < self.began + GRACE {
                    self.short_since = None;
                    if self.trying_since.is_some_and(|since| now >= since + HELD) {
                        self.trying_since = None;
                        self.wait = FIRST_WAIT;
                    }
                    return None;
                }
                let since = *self.short_since.get_or_insert(now);
                if now < since + SHORT {
                    return None;
                }
                // Down. A failed try waits longer than the last time.
                if self.trying_since.take().is_some() {
                    self.wait = (self.wait * 2).min(LONGEST_WAIT);
                }
                self.next_try = now + self.wait;
                self.short_since = None;
                self.layer = Layer::Light;
                Some(Layer::Light)
            }
            Layer::Light => {
                let room = f64::from(available) >= f64::from(floor) * ROOM_TO_RETURN;
                if !room && now < self.next_try {
                    return None;
                }
                self.layer = Layer::Full;
                self.trying_since = Some(now);
                // The new layer's estimate needs its feet again.
                self.began = now;
                Some(Layer::Full)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CEILING: u32 = 10_000_000;
    const S: Duration = Duration::from_secs(1);

    /// Ticks once a second from `from` for `seconds`, with the same estimate; the changes.
    fn run(choice: &mut Choice, from: u64, seconds: u64, available: u32) -> Vec<(u64, Layer)> {
        (from..from + seconds)
            .filter_map(|t| {
                choice
                    .tick(S * u32::try_from(t).unwrap(), Some(available), CEILING)
                    .map(|layer| (t, layer))
            })
            .collect()
    }

    #[test]
    fn the_full_layer_goes_at_the_weakest_line_but_not_below_half() {
        assert_eq!(full_target(CEILING, []), CEILING, "nobody to measure");
        assert_eq!(full_target(CEILING, [50_000_000, 30_000_000]), CEILING);
        assert_eq!(full_target(CEILING, [50_000_000, 8_000_000]), 7_200_000);
        assert_eq!(full_target(CEILING, [1_000_000]), 5_000_000, "the floor");
    }

    #[test]
    fn a_good_line_stays_on_the_full_layer() {
        let mut choice = Choice::new(Duration::ZERO);
        assert_eq!(run(&mut choice, 0, 120, 12_000_000), vec![]);
        assert_eq!(choice.layer(), Layer::Full);
    }

    #[test]
    fn nothing_is_decided_without_an_estimate() {
        let mut choice = Choice::new(Duration::ZERO);
        for t in 0..60 {
            assert_eq!(choice.tick(S * t, None, CEILING), None);
        }
    }

    #[test]
    fn the_start_of_a_connection_gets_its_grace() {
        let mut choice = Choice::new(Duration::ZERO);
        assert!(run(&mut choice, 0, 5, 1_000_000).is_empty(), "within GRACE");
        // Then SHORT more seconds of a short line.
        assert_eq!(run(&mut choice, 5, 10, 1_000_000), [(8, Layer::Light)]);
    }

    #[test]
    fn a_blip_is_not_a_fall() {
        let mut choice = Choice::new(Duration::ZERO);
        run(&mut choice, 0, 10, 12_000_000);
        assert_eq!(run(&mut choice, 10, 2, 1_000_000), vec![]);
        assert_eq!(run(&mut choice, 12, 30, 12_000_000), vec![]);
        assert_eq!(choice.layer(), Layer::Full);
    }

    #[test]
    fn a_short_line_gets_the_light_layer_and_tries_again_after_a_minute() {
        let mut choice = Choice::new(Duration::ZERO);
        run(&mut choice, 0, 10, 12_000_000);
        assert_eq!(run(&mut choice, 10, 5, 2_000_000), [(13, Layer::Light)]);
        assert_eq!(
            run(&mut choice, 15, 60, 2_000_000),
            [(73, Layer::Full)],
            "FIRST_WAIT after the fall"
        );
    }

    #[test]
    fn room_shown_on_the_light_layer_brings_the_full_one_back_at_once() {
        let mut choice = Choice::new(Duration::ZERO);
        run(&mut choice, 0, 10, 12_000_000);
        run(&mut choice, 10, 5, 2_000_000);
        assert_eq!(choice.layer(), Layer::Light);
        assert_eq!(run(&mut choice, 15, 3, 7_000_000), [(15, Layer::Full)]);
    }

    #[test]
    fn failed_tries_wait_longer_up_to_a_limit() {
        let mut choice = Choice::new(Duration::ZERO);
        run(&mut choice, 0, 10, 12_000_000);
        let changes = run(&mut choice, 10, 3000, 2_000_000);
        let tries: Vec<u64> = changes
            .iter()
            .filter(|(_, layer)| *layer == Layer::Full)
            .map(|(t, _)| *t)
            .collect();
        // Each failed try: GRACE, then SHORT on the full layer, then the wait.
        let waits: Vec<u64> = tries.windows(2).map(|w| w[1] - w[0] - 8).collect();
        assert_eq!(waits[..4], [120, 240, 480, 600]);
        assert!(waits[4..].iter().all(|&w| w == 600), "{waits:?}");
    }

    #[test]
    fn a_try_that_holds_starts_the_waits_over() {
        let mut choice = Choice::new(Duration::ZERO);
        run(&mut choice, 0, 10, 12_000_000);
        run(&mut choice, 10, 5, 2_000_000); // down at 13, a try at 73
        assert_eq!(
            run(&mut choice, 15, 67, 2_000_000),
            [(73, Layer::Full), (81, Layer::Light)],
            "the try fails, the next waits 120 s"
        );
        assert_eq!(run(&mut choice, 82, 120, 2_000_000), [(201, Layer::Full)]);
        // This one holds.
        assert_eq!(run(&mut choice, 202, 30, 12_000_000), vec![]);
        // The next fall waits FIRST_WAIT again.
        assert_eq!(run(&mut choice, 232, 5, 2_000_000), [(235, Layer::Light)]);
        assert_eq!(run(&mut choice, 237, 60, 2_000_000), [(295, Layer::Full)]);
    }
}

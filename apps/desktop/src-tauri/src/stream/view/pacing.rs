//! When each picture of a stream goes on the screen (ADR-0115): as evenly as it was captured.
//!
//! The network brings frames in clumps: two at once, then a pause. Shown as they come, an
//! honest 60 a second looks like less. Each frame carries the moment it was captured; the
//! viewer shows it that long after the fastest frame of the last seconds would have been,
//! plus a small wait that covers how late the others usually come. The wait follows the
//! network but stays within three frames (ADR-0121): past that a frame is shown as soon as it comes.
//!
//! The streamer's clock and ours are never compared directly: only the differences between
//! frames count, and the window of the last seconds follows a slow drift between the two.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How far back the fastest frame and the usual lateness are looked for.
const WINDOW: Duration = Duration::from_secs(2);
/// The most a picture waits to be shown evenly: three frames at 60 a second. Two were not
/// enough: in the bursts of jerks the wait stood at its ceiling with frames still late (ADR-0121).
pub(super) const MOST_DELAY: Duration = Duration::from_millis(50);
/// How fast the wait shrinks when the network calms down: slowly, as each change of the wait
/// moves the pictures on the screen a little.
const SHRINK_PER_FRAME: Duration = Duration::from_micros(50);
/// Of the lateness of the last seconds, the share a wait covers.
const COVERED: f64 = 0.95;

pub(super) struct Pacing {
    /// Each recent frame: when it came, and when it would have come with no lateness at all,
    /// by our clock less its capture time.
    recent: VecDeque<(Instant, Instant)>,
    /// The capture time of the last frame, µs: a smaller one is a stream started again.
    last_capture: Option<u64>,
    delay: Duration,
}

/// Where a frame goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Due {
    /// When to show it.
    pub at: Instant,
    /// It came after that moment: shown at once.
    pub late: bool,
}

impl Pacing {
    pub(super) fn new() -> Self {
        Self {
            recent: VecDeque::new(),
            last_capture: None,
            delay: Duration::ZERO,
        }
    }

    /// The stream stopped or started over: what was learnt of it no longer holds.
    pub(super) fn reset(&mut self) {
        *self = Self::new();
    }

    /// The wait pictures get now.
    pub(super) const fn delay(&self) -> Duration {
        self.delay
    }

    /// A frame captured at `capture` µs of the streamer's clock came `now`. Without a capture
    /// time (an older streamer, your own stream) it is shown as it comes.
    pub(super) fn due(&mut self, now: Instant, capture: Option<u64>) -> Due {
        let Some(capture) = capture else {
            return Due {
                at: now,
                late: false,
            };
        };
        if self.last_capture.is_some_and(|last| capture < last) {
            self.reset();
        }
        self.last_capture = Some(capture);
        let since_capture = Duration::from_micros(capture);
        // Our moment for the capture clock's zero, by this frame. Frames that come late give a
        // later one; the earliest of the window is the one with the least lateness.
        let Some(zero) = now.checked_sub(since_capture) else {
            return Due {
                at: now,
                late: false,
            };
        };
        self.recent.push_back((now, zero));
        while self
            .recent
            .front()
            .is_some_and(|(came, _)| now.saturating_duration_since(*came) > WINDOW)
        {
            self.recent.pop_front();
        }
        let origin = self
            .recent
            .iter()
            .map(|(_, zero)| *zero)
            .min()
            .unwrap_or(zero);
        self.delay = self.next_delay(origin);
        let at = origin + since_capture + self.delay;
        if at < now {
            Due {
                at: now,
                late: true,
            }
        } else {
            Due { at, late: false }
        }
    }

    /// The wait that covers the usual lateness of the window: at once when it grows, a little
    /// a frame when it shrinks.
    fn next_delay(&self, origin: Instant) -> Duration {
        let mut lateness: Vec<Duration> = self
            .recent
            .iter()
            .map(|(_, zero)| zero.saturating_duration_since(origin))
            .collect();
        lateness.sort_unstable();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "an index within the list"
        )]
        let at = ((lateness.len() as f64 - 1.0) * COVERED).round() as usize;
        let wanted = lateness
            .get(at)
            .copied()
            .unwrap_or_default()
            .min(MOST_DELAY);
        if wanted >= self.delay {
            wanted
        } else {
            self.delay.saturating_sub(SHRINK_PER_FRAME).max(wanted)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(16_667);

    fn micros(d: Duration) -> u64 {
        u64::try_from(d.as_micros()).unwrap()
    }

    #[test]
    fn frames_that_come_in_clumps_go_out_evenly() {
        let start = Instant::now();
        let mut pacing = Pacing::new();
        let mut shown = Vec::new();
        for n in 0..240_u32 {
            let captured = FRAME * n;
            // Every other frame comes 12 ms late, so they come in pairs.
            let came = start
                + captured
                + if n % 2 == 1 {
                    Duration::from_millis(12)
                } else {
                    Duration::ZERO
                };
            shown.push(pacing.due(came, Some(micros(captured))));
        }
        // Once the window has seen the clumps, every step is a frame.
        for pair in shown[120..].windows(2) {
            let step = pair[1].at - pair[0].at;
            assert!(
                step.abs_diff(FRAME) < Duration::from_micros(100),
                "{step:?}"
            );
            assert!(!pair[1].late);
        }
        assert!(pacing.delay() >= Duration::from_millis(12));
    }

    #[test]
    fn the_wait_never_passes_three_frames() {
        let start = Instant::now();
        let mut pacing = Pacing::new();
        let mut late = 0;
        for n in 0..120_u32 {
            let captured = FRAME * n;
            let came = start
                + captured
                + if n % 10 == 9 {
                    Duration::from_millis(80)
                } else {
                    Duration::ZERO
                };
            late += u32::from(pacing.due(came, Some(micros(captured))).late);
        }
        assert!(pacing.delay() <= MOST_DELAY, "{:?}", pacing.delay());
        assert!(late > 0, "a frame 80 ms late is shown as it comes");
    }

    #[test]
    fn frames_45_ms_late_are_still_shown_evenly() {
        let start = Instant::now();
        let mut pacing = Pacing::new();
        let mut shown = Vec::new();
        for n in 0..240_u32 {
            let captured = FRAME * n;
            // Every fifth frame comes 45 ms late: more than two frames, as in the bursts.
            let came = start
                + captured
                + if n % 5 == 4 {
                    Duration::from_millis(45)
                } else {
                    Duration::ZERO
                };
            shown.push(pacing.due(came, Some(micros(captured))));
        }
        assert!(shown[120..].iter().all(|due| !due.late));
        for pair in shown[120..].windows(2) {
            let step = pair[1].at - pair[0].at;
            assert!(
                step.abs_diff(FRAME) < Duration::from_micros(100),
                "{step:?}"
            );
        }
    }

    #[test]
    fn a_calm_network_needs_no_wait() {
        let start = Instant::now();
        let mut pacing = Pacing::new();
        for n in 0..60_u32 {
            let captured = FRAME * n;
            let due = pacing.due(
                start + captured + Duration::from_millis(40),
                Some(micros(captured)),
            );
            assert_eq!(due.at, start + captured + Duration::from_millis(40));
        }
        assert_eq!(pacing.delay(), Duration::ZERO);
    }

    #[test]
    fn a_stream_started_again_is_learnt_anew() {
        let start = Instant::now();
        let mut pacing = Pacing::new();
        pacing.due(start, Some(micros(Duration::from_secs(100))));
        let due = pacing.due(start + FRAME, Some(1));
        assert_eq!(due.at, start + FRAME, "not 100 s ago");
    }

    #[test]
    fn frames_without_a_time_go_at_once() {
        let now = Instant::now();
        assert_eq!(
            Pacing::new().due(now, None),
            Due {
                at: now,
                late: false
            }
        );
    }
}

//! Which captured frames go into the stream, by the time each was captured (ADR-0097).
//!
//! The stream used to keep a clock of its own and take the newest frame on every tick. A
//! source at a rate close to the stream's (a console through a capture card at 59.94, a
//! 60 Hz screen) drifts against such a clock, and wherever their phases meet, a frame is sent
//! twice and the next one never: a jerk on every fast movement. Here every frame of a source
//! no faster than the stream goes on, at the moment it came; a faster source is thinned out
//! evenly.
//!
//! Two rules decide. A frame goes only if
//! * it is far enough from the last one sent, [`MIN_GAP`] of the stream's interval: two
//!   frames the system hands over together do not both go;
//! * the time saved up since the last one sent reaches a frame's worth, give or take half the
//!   time to the source's next frame: of the source's frames, the one nearest to the moment a
//!   frame is due goes. The average stays at the stream's rate however fast the source, a
//!   late frame does not cost the next one its place, and of a source two or four times as
//!   fast it is always the same frame of each group, not one by turns.

use std::time::{Duration, Instant};

/// The least time between two frames sent, in the stream's intervals. Over two thirds, a
/// 60 fps source shown on a 144 Hz screen (its frames 14 and 21 ms apart) would lose the short
/// ones; the lower, the more of a source's jitter gets through as frames close together.
const MIN_GAP: f64 = 0.6;
/// How many frames' worth of time may be saved up: enough for a source whose frames come
/// unevenly (a window shown on a screen of another rate), not enough for a burst.
const MAX_CREDIT: f64 = 2.0;

/// The stream's pace for frames as they come.
#[derive(Debug, Clone)]
pub(super) struct Pace {
    interval: Duration,
    /// Frames' worth of time saved up.
    credit: f64,
    /// When the newest frame offered was captured.
    seen: Option<Instant>,
    /// When the last frame sent was captured.
    sent: Option<Instant>,
}

impl Pace {
    /// A pace of `fps` frames a second.
    pub(super) fn new(fps: u32) -> Self {
        Self {
            interval: Duration::from_secs_f64(1.0 / f64::from(fps.max(1))),
            credit: 1.0,
            seen: None,
            sent: None,
        }
    }

    /// The time between two frames of the stream.
    pub(super) fn interval(&self) -> Duration {
        self.interval
    }

    /// Whether the frame captured `at` goes into the stream.
    pub(super) fn offer(&mut self, at: Instant) -> bool {
        let interval = self.interval.as_secs_f64();
        // The source's own step, taken as the time to its next frame too.
        let step = self.seen.map_or(0.0, |seen| {
            at.saturating_duration_since(seen).as_secs_f64() / interval
        });
        self.credit = (self.credit + step).min(MAX_CREDIT);
        self.seen = Some(self.seen.map_or(at, |seen| seen.max(at)));
        let far_enough = self.sent.is_none_or(|sent| {
            at.saturating_duration_since(sent).as_secs_f64() >= interval * MIN_GAP
        });
        if far_enough && self.credit + step / 2.0 >= 1.0 {
            self.credit -= 1.0;
            self.sent = Some(at);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames at `rate` a second for `seconds`, each moved by `jitter(n)` microseconds.
    fn frames(rate: f64, seconds: f64, jitter: impl Fn(usize) -> i64) -> Vec<Instant> {
        let start = Instant::now() + Duration::from_secs(1);
        let count = (rate * seconds) as usize;
        (0..count)
            .map(|n| {
                let at = start + Duration::from_secs_f64(n as f64 / rate);
                let shift = jitter(n);
                if shift >= 0 {
                    at + Duration::from_micros(shift.unsigned_abs())
                } else {
                    at.checked_sub(Duration::from_micros(shift.unsigned_abs()))
                        .unwrap()
                }
            })
            .collect()
    }

    /// Which of `frames` a pace of `fps` sends, by index.
    fn sent(fps: u32, frames: &[Instant]) -> Vec<usize> {
        let mut pace = Pace::new(fps);
        (0..frames.len())
            .filter(|&n| pace.offer(frames[n]))
            .collect()
    }

    /// The steps between the indices sent: 1 is every frame, 2 every other.
    fn steps(sent: &[usize]) -> Vec<usize> {
        sent.windows(2).map(|w| w[1] - w[0]).collect()
    }

    /// A deterministic jitter of up to `max` microseconds either way.
    fn wobble(max: i64) -> impl Fn(usize) -> i64 {
        move |n| {
            let mut x = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            x ^= x >> 29;
            (x % (2 * max.unsigned_abs() + 1)).cast_signed() - max
        }
    }

    #[test]
    fn a_console_at_59_94_loses_no_frame_and_none_is_sent_twice() {
        // The case behind this module: 60000/1001 against a pace of 60, for a minute.
        let frames = frames(60_000.0 / 1001.0, 60.0, |_| 0);
        let sent = sent(60, &frames);
        assert_eq!(sent.len(), frames.len());
    }

    #[test]
    fn frames_that_come_unevenly_all_go() {
        // A 59.94 source shown on a 144 Hz screen: its frames come 14 or 21 ms apart.
        let vblank = 1.0 / 144.0;
        let start = Instant::now();
        let frames: Vec<Instant> = (0..1798)
            .map(|n| {
                let at = f64::from(n) * 1001.0 / 60_000.0;
                start + Duration::from_secs_f64((at / vblank).ceil() * vblank)
            })
            .collect();
        assert_eq!(sent(60, &frames).len(), frames.len());
    }

    #[test]
    fn a_jittery_source_at_the_same_rate_loses_nothing() {
        // Each frame on its own up to 3 ms early or late: two may come 10.7 ms apart.
        let frames = frames(60.0, 30.0, wobble(3_000));
        assert_eq!(sent(60, &frames).len(), frames.len());
    }

    #[test]
    fn a_source_twice_as_fast_gives_every_other_frame_without_switching() {
        let frames = frames(120.0, 30.0, wobble(1_000));
        let steps = steps(&sent(60, &frames));
        assert!(steps.iter().all(|&s| s == 2), "{steps:?}");
    }

    #[test]
    fn a_fast_game_is_thinned_to_the_streams_rate() {
        for rate in [144.0, 165.0, 240.0, 97.0] {
            let frames = frames(rate, 30.0, wobble(500));
            let sent = sent(60, &frames);
            let fps = sent.len() as f64 / 30.0;
            assert!((fps - 60.0).abs() < 0.5, "{rate}: {fps}");
            // Evenly: no step longer than the next whole number of frames past the ratio.
            let longest = steps(&sent).into_iter().max().unwrap();
            assert!(longest as f64 <= (rate / 60.0).ceil(), "{rate}: {longest}");
        }
    }

    #[test]
    fn a_slow_source_is_not_held_back() {
        for rate in [24.0, 30.0, 50.0] {
            let frames = frames(rate, 10.0, wobble(2_000));
            assert_eq!(sent(60, &frames).len(), frames.len(), "{rate}");
        }
    }

    #[test]
    fn after_a_pause_the_stream_does_not_rush_to_catch_up() {
        // Frames stop for a second, then come back at twice the rate.
        let mut pace = Pace::new(30);
        let start = Instant::now();
        assert!(pace.offer(start));
        let back = start + Duration::from_secs(1);
        let burst: Vec<bool> = (0..30)
            .map(|n| pace.offer(back + Duration::from_secs_f64(f64::from(n) / 60.0)))
            .collect();
        let gone = burst.iter().filter(|&&s| s).count();
        assert!(
            gone <= 17,
            "half a second at 30, plus what was saved: {gone}"
        );
    }

    /// What `pump` in `pipeline.rs` sends of `frames` until `end`: each frame the pace takes,
    /// and a repeat when none came for one and a half intervals, through the pace too.
    fn with_repeats(fps: u32, frames: &[Instant], end: Instant) -> Vec<Instant> {
        let mut pace = Pace::new(fps);
        let interval = pace.interval();
        let mut out = Vec::new();
        let mut repeat_at = frames[0] + interval * 3 / 2;
        let mut next = frames.iter().peekable();
        loop {
            let frame = next.peek().copied().copied();
            match frame {
                Some(at) if at <= repeat_at => {
                    next.next();
                    if pace.offer(at) {
                        out.push(at);
                        repeat_at = at + interval * 3 / 2;
                    }
                }
                _ if repeat_at >= end => return out,
                _ => {
                    let now = repeat_at;
                    if pace.offer(now) {
                        out.push(now);
                        repeat_at = now + interval;
                    } else {
                        repeat_at = now + interval / 2;
                    }
                }
            }
        }
    }

    #[test]
    fn repeats_do_not_take_the_stream_past_its_rate() {
        // A desktop on a 144 Hz screen: a frame when something changes, 7 to 50 ms apart,
        // about 70 a second — what the streamer's report showed with 64–72 sent a second.
        let start = Instant::now() + Duration::from_secs(1);
        let mut at = start;
        let frames: Vec<Instant> = (0..2_100_u64)
            .map(|n| {
                let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                x ^= x >> 29;
                let gap = if x % 5 == 0 { 25 + x % 26 } else { 7 + x % 7 };
                at += Duration::from_millis(gap);
                at
            })
            .collect();
        let end = *frames.last().unwrap();
        let sent = with_repeats(60, &frames, end);
        let seconds = end.duration_since(start).as_secs_f64();
        let fps = sent.len() as f64 / seconds;
        assert!(fps <= 60.5, "{fps}");
        assert!(fps >= 55.0, "{fps}");
    }

    #[test]
    fn a_still_source_is_still_repeated() {
        // One frame, then nothing for a second: a viewer coming in still gets pictures.
        let start = Instant::now() + Duration::from_secs(1);
        let sent = with_repeats(60, &[start], start + Duration::from_secs(1));
        assert!((55..=60).contains(&(sent.len() - 1)), "{}", sent.len());
    }

    #[test]
    fn a_frame_from_before_the_last_one_does_not_break_the_count() {
        let mut pace = Pace::new(60);
        let start = Instant::now() + Duration::from_secs(1);
        assert!(pace.offer(start));
        assert!(!pace.offer(start.checked_sub(Duration::from_millis(5)).unwrap()));
        assert!(pace.offer(start + Duration::from_millis(17)));
    }
}

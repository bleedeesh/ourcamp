//! Which captured frames go into the stream, by the time each was captured (ADR-0097), and
//! the times they carry (ADR-0116).
//!
//! The stream used to keep a clock of its own and take the newest frame on every tick. A
//! source at a rate close to the stream's (a console through a capture card at 59.94, a
//! 60 Hz screen) drifts against such a clock, and wherever their phases meet, a frame is sent
//! twice and the next one never: a jerk on every fast movement. Here every frame of a source
//! no faster than the stream goes on; a faster source is thinned out evenly.
//!
//! One rule decides: a frame goes if the time saved up since the last one sent reaches a
//! frame's worth, give or take half the time to the source's next frame. Of the source's
//! frames, the one nearest to the moment a frame is due goes. The average stays at the
//! stream's rate however fast the source, a late frame does not cost the next one its place,
//! and of a source two or four times as fast it is always the same frame of each group, not
//! one by turns.
//!
//! Frames that come close together are not dropped for it (ADR-0116): a window with frame
//! generation hands its pictures over in pairs a few ms apart, then waits 25–30 ms, and every
//! second picture used to be lost. They go, and [`Even`] gives them even times, so the viewer
//! shows them a frame apart.

use std::time::{Duration, Instant};

/// How many frames' worth of time may be saved up: enough for a source whose frames come
/// unevenly (a window shown on a screen of another rate, pictures in pairs), not enough for a
/// burst.
const MAX_CREDIT: f64 = 3.0;
/// After how many of the stream's intervals with no new frame the last picture is sent again
/// (ADR-0097, 0116): later than the pause of a source that hands its frames over in pairs, so a
/// repeat never takes the place of a picture a few ms late.
pub(super) const REPEAT_AFTER: f64 = 2.5;
/// How much of the way from the even time to the frame's own an even time moves, frame by
/// frame: slowly, so the times stay even, and still with the source as it drifts.
const FOLLOW: f64 = 0.125;

/// The stream's pace for frames as they come.
#[derive(Debug, Clone)]
pub(super) struct Pace {
    interval: Duration,
    /// Frames' worth of time saved up.
    credit: f64,
    /// When the newest frame offered was captured.
    seen: Option<Instant>,
}

impl Pace {
    /// A pace of `fps` frames a second.
    pub(super) fn new(fps: u32) -> Self {
        Self {
            interval: Duration::from_secs_f64(1.0 / f64::from(fps.max(1))),
            credit: 1.0,
            seen: None,
        }
    }

    /// The time between two frames of the stream.
    pub(super) fn interval(&self) -> Duration {
        self.interval
    }

    /// How long without a new frame before the last picture goes again.
    pub(super) fn repeat_after(&self) -> Duration {
        self.interval.mul_f64(REPEAT_AFTER)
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
        if self.credit + step / 2.0 >= 1.0 {
            self.credit -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Even times for the frames sent (ADR-0116), in microseconds from the stream's start.
///
/// A source's frames come when the system hands them over, not when they were meant to be
/// seen: a game at 60 shown on a 144 Hz screen gives them 14 and 21 ms apart, frame generation
/// in a window gives them in pairs. Each frame's time is the last one's plus the source's own
/// usual step, moved a little toward when the frame really came. A frame further than a step
/// from that keeps its own time: a real pause stays a pause, and a game at 30 stays at 30.
#[derive(Debug, Clone, Default)]
pub(super) struct Even {
    /// The last time given, µs.
    last: Option<f64>,
    /// The source's usual step between new frames, µs.
    step: Option<f64>,
    /// When the last frame came, µs.
    came: Option<f64>,
}

impl Even {
    /// The time for a frame that came `came` µs into the stream, `least` µs being the
    /// stream's interval: no step is taken as shorter.
    pub(super) fn of(&mut self, came: f64, least: f64) -> f64 {
        if let Some(before) = self.came.replace(came) {
            let gap = came - before;
            // A pause is not the source's step.
            if gap > 0.0 && gap < 4.0 * least {
                let step = self.step.map_or(gap, |step| step + (gap - step) / 16.0);
                self.step = Some(step);
            }
        }
        let time = match (self.last, self.step) {
            (Some(previous), Some(step)) => {
                let step = step.max(least);
                let due = previous + step;
                let off = came - due;
                if off.abs() < step {
                    due + off * FOLLOW
                } else {
                    came
                }
            }
            _ => came,
        };
        self.last = Some(time);
        time
    }

    /// Something else went out with this time: the next even time follows it.
    pub(super) fn sent_at(&mut self, time: f64) {
        self.last = Some(self.last.map_or(time, |last| last.max(time)));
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
    /// and a repeat when none came for [`REPEAT_AFTER`] intervals, through the pace too.
    fn with_repeats(fps: u32, frames: &[Instant], end: Instant) -> Vec<Instant> {
        let mut pace = Pace::new(fps);
        let interval = pace.interval();
        let mut out = Vec::new();
        let mut repeat_at = frames[0] + pace.repeat_after();
        let mut next = frames.iter().peekable();
        loop {
            let frame = next.peek().copied().copied();
            match frame {
                Some(at) if at <= repeat_at => {
                    next.next();
                    if pace.offer(at) {
                        out.push(at);
                        repeat_at = at + pace.repeat_after();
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

    /// 60 pictures a second handed over in pairs: two 5 ms apart, then the rest of 33 ms —
    /// what a window with frame generation gave on the streamer's report (ADR-0116).
    fn pairs(seconds: f64) -> Vec<Instant> {
        let start = Instant::now() + Duration::from_secs(1);
        let pair = Duration::from_secs_f64(2.0 / 60.0);
        (0..(seconds * 30.0) as u32)
            .flat_map(|n| {
                let first = start + pair * n;
                [first, first + Duration::from_millis(5)]
            })
            .collect()
    }

    #[test]
    fn pictures_in_pairs_all_go() {
        let frames = pairs(30.0);
        let end = *frames.last().unwrap();
        let sent = with_repeats(60, &frames, end);
        // The first pair's second may go before any time is saved up; none after it.
        assert!(
            sent.len() >= frames.len() - 1,
            "{} of {}",
            sent.len(),
            frames.len()
        );
        assert!(
            sent.iter().all(|at| frames.contains(at)),
            "no repeat in between"
        );
    }

    /// The even times of `frames`, in ms, as `pump` gives them.
    fn even_times(frames: &[Instant], fps: u32) -> Vec<f64> {
        let least = 1_000_000.0 / f64::from(fps);
        let mut even = Even::default();
        frames
            .iter()
            .map(|at| even.of(at.duration_since(frames[0]).as_secs_f64() * 1e6, least) / 1000.0)
            .collect()
    }

    #[test]
    fn pictures_in_pairs_get_times_a_frame_apart() {
        let times = even_times(&pairs(10.0), 60);
        for step in times[60..].windows(2).map(|w| w[1] - w[0]) {
            assert!((step - 16.667).abs() < 1.0, "{step:.2} ms");
        }
    }

    #[test]
    fn a_game_on_a_faster_screen_gets_even_times() {
        // 60 fps shown on 144 Hz: the frames come 14 or 21 ms apart.
        let vblank = 1.0 / 144.0;
        let start = Instant::now();
        let frames: Vec<Instant> = (0..600)
            .map(|n| {
                start + Duration::from_secs_f64((f64::from(n) / 60.0 / vblank).ceil() * vblank)
            })
            .collect();
        let times = even_times(&frames, 60);
        for step in times[60..].windows(2).map(|w| w[1] - w[0]) {
            assert!((step - 16.667).abs() < 1.0, "{step:.2} ms");
        }
    }

    #[test]
    fn a_slower_game_and_a_pause_keep_their_own_times() {
        // 30 fps: each frame two of the stream's intervals apart, and so they stay.
        let start = Instant::now();
        let thirty: Vec<Instant> = (0..300)
            .map(|n| start + Duration::from_secs_f64(f64::from(n) / 30.0))
            .collect();
        let times = even_times(&thirty, 60);
        for step in times[30..].windows(2).map(|w| w[1] - w[0]) {
            assert!((step - 33.333).abs() < 1.0, "{step:.2} ms");
        }
        // A second of nothing is a second of nothing.
        let mut paused = thirty.clone();
        paused.push(*thirty.last().unwrap() + Duration::from_secs(1));
        let times = even_times(&paused, 60);
        let last = times[times.len() - 1] - times[times.len() - 2];
        assert!((last - 1000.0).abs() < 1.0, "{last:.2} ms");
    }

    #[test]
    fn even_times_stay_with_a_drifting_source() {
        // A console at 59.94 for a minute: the times end where the frames end.
        let frames = frames(60_000.0 / 1001.0, 60.0, wobble(4_000));
        let times = even_times(&frames, 60);
        let real = frames
            .last()
            .unwrap()
            .duration_since(frames[0])
            .as_secs_f64()
            * 1000.0;
        assert!(
            (times.last().unwrap() - real).abs() < 8.0,
            "{} vs {real}",
            times.last().unwrap()
        );
    }

    /// Pictures in pairs, as [`pairs`], with an extra one now and then in a pause: 64–70 a
    /// second, what the streamer's report showed while the stream jerked for the viewer.
    fn pairs_and_extras(seconds: f64, extra_every: u32) -> Vec<Instant> {
        let mut frames = pairs(seconds);
        let pair = Duration::from_secs_f64(2.0 / 60.0);
        let extras: Vec<Instant> = (0..frames.len() / 2)
            .filter(|n| {
                let mut x = (*n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                x ^= x >> 29;
                x.is_multiple_of(u64::from(extra_every))
            })
            .map(|n| {
                let mut x = (n as u64 + 7).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                x ^= x >> 31;
                // Somewhere in the 28 ms after a pair.
                frames[2 * n + 1] + Duration::from_micros(2_000 + x % 25_000)
            })
            .filter(|at| at.duration_since(frames[0]) < pair * (frames.len() as u32 / 2))
            .collect();
        frames.extend(extras);
        frames.sort();
        frames
    }

    #[test]
    fn a_thinned_source_still_gets_even_times() {
        for extra_every in [2, 3, 5] {
            let frames = pairs_and_extras(30.0, extra_every);
            let rate = frames.len() as f64 / 30.0;
            let mut pace = Pace::new(60);
            let least = 1_000_000.0 / 60.0;
            let mut even = Even::default();
            let times: Vec<f64> = frames
                .iter()
                .filter(|&&at| pace.offer(at))
                .map(|at| even.of(at.duration_since(frames[0]).as_secs_f64() * 1e6, least) / 1000.0)
                .collect();
            let uneven = times[60..]
                .windows(2)
                .map(|w| w[1] - w[0])
                .filter(|step| (step - 16.667).abs() > 4.0)
                .count();
            assert!(
                uneven * 100 <= times.len(),
                "{rate:.1}/s: {uneven} of {} steps far from a frame",
                times.len()
            );
        }
    }
}

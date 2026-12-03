//! The pictures that came to the viewer and went on its screen (ADR-0097, 0115): the new
//! pictures a second on its panel, counted by the time that really went by, and every
//! [`REPORT_EVERY`] a report for the log and the camp with what came, what was new, and how
//! evenly the new pictures were shown.
//!
//! A frame is a new picture when its number differs from the one before: the streamer repeats
//! the last picture when its source gives none, and those repeats are no motion (ADR-0102).

use std::time::{Duration, Instant};

use oc_proto::WatchStats;

/// How often the viewer says how the pictures came.
pub(super) const REPORT_EVERY: Duration = Duration::from_secs(10);

pub(super) struct Arrivals {
    /// New pictures since `since`, for the panel.
    count: u32,
    since: Instant,
    /// The number of the last picture; `None` for frames without one.
    last_picture: Option<u32>,
    /// Since `reported`.
    arrived: u32,
    new: u32,
    late: u32,
    reported: Instant,
}

impl Arrivals {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            count: 0,
            since: now,
            last_picture: None,
            arrived: 0,
            new: 0,
            late: 0,
            reported: now,
        }
    }

    /// A frame came, showing picture `number` (none: every frame is new), and it is `late`
    /// for its moment. Whether it is a new picture.
    pub(super) fn frame(&mut self, number: Option<u32>, late: bool) -> bool {
        self.arrived += 1;
        let new = number.is_none() || number != self.last_picture;
        self.last_picture = number;
        if new {
            self.count += 1;
            self.new += 1;
            self.late += u32::from(late);
        }
        new
    }

    /// New pictures a second since the last call.
    pub(super) fn fps(&mut self, now: Instant) -> u32 {
        let seconds = now.saturating_duration_since(self.since).as_secs_f64();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a few hundred at most"
        )]
        let fps = if seconds > 0.0 {
            (f64::from(self.count) / seconds).round() as u32
        } else {
            0
        };
        self.count = 0;
        self.since = now;
        fps
    }

    /// Once [`REPORT_EVERY`] has gone by and pictures came: how they came and how `shown`
    /// they were, with the wait for evenness at the end.
    pub(super) fn report(
        &mut self,
        now: Instant,
        shown: &mut Steps,
        delay: Duration,
        height: u32,
    ) -> Option<WatchStats> {
        let over = now.saturating_duration_since(self.reported);
        if over < REPORT_EVERY {
            return None;
        }
        self.reported = now;
        let (arrived, new, late) = (self.arrived, self.new, self.late);
        (self.arrived, self.new, self.late) = (0, 0, 0);
        let mut gaps = std::mem::take(&mut shown.gaps);
        let count = std::mem::take(&mut shown.count);
        if arrived == 0 {
            return None;
        }
        gaps.sort_unstable();
        let usual = gaps.get(gaps.len() / 2).copied().unwrap_or_default();
        let longest = gaps.last().copied().unwrap_or_default();
        let jerks = gaps.iter().filter(|&&gap| gap > usual * 3 / 2).count();
        let ms = |d: Duration| u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
        Some(WatchStats {
            streamer: String::new(),
            seconds: whole_seconds(over),
            height,
            arrived,
            new,
            shown: count,
            late,
            #[allow(clippy::cast_possible_truncation, reason = "milliseconds")]
            usual_ms: (usual.as_secs_f64() * 1000.0) as f32,
            longest_ms: ms(longest),
            jerks: u32::try_from(jerks).unwrap_or(u32::MAX),
            delay_ms: ms(delay),
            // Filled in by the viewer, which reads the track.
            kbps: 0,
        })
    }
}

/// `over` in whole seconds, the nearest: the report goes on a tick of a second, so `over` is
/// often 10.99 s, and cut down to 10 it made every rate a tenth too high.
fn whole_seconds(over: Duration) -> u32 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a report's seconds, rounded and never negative"
    )]
    let seconds = over.as_secs_f64().round().min(f64::from(u32::MAX)) as u32;
    seconds
}

/// The new pictures as they went on the screen: the render thread notes them.
#[derive(Default)]
pub(super) struct Steps {
    last: Option<Instant>,
    gaps: Vec<Duration>,
    count: u32,
}

impl Steps {
    /// A new picture was shown `now`.
    pub(super) fn shown(&mut self, now: Instant) {
        self.count += 1;
        if let Some(last) = self.last.replace(now) {
            self.gaps.push(now.saturating_duration_since(last));
        }
    }

    /// The stream stopped coming: the wait until it comes back is not a jerk.
    pub(super) fn pause(&mut self) {
        self.last = None;
    }
}

/// The report's line for the log.
pub(super) fn line(stats: &WatchStats) -> String {
    format!(
        "[oc-stream] viewer, {} s: {} frames came, {} new pictures ({} late), {} shown usually \
         {:.1} ms apart, longest wait {} ms, {} waits over 1.5 of the usual; evenness wait {} ms; \
         {} kbit/s came",
        stats.seconds,
        stats.arrived,
        stats.new,
        stats.late,
        stats.shown,
        stats.usual_ms,
        stats.longest_ms,
        stats.jerks,
        stats.delay_ms,
        stats.kbps,
    )
}

/// The bytes the stream's track brought (ADR-0120): for the panel each second, and for the
/// report over its seconds. The track counts them all along; this takes the differences.
#[derive(Default)]
pub(super) struct Received {
    /// The track's count at the last reading, and when.
    last: Option<(Instant, u64)>,
    /// Bytes since the last report.
    since_report: u64,
}

impl Received {
    /// The track's count `total` read `now`: kbit/s since the last reading, 0 at the first.
    pub(super) fn reading(&mut self, now: Instant, total: u64) -> u32 {
        let kbps = match self.last {
            // A count below the last one is a new track: it starts again from here.
            Some((at, before)) if total >= before => {
                let bytes = total - before;
                self.since_report += bytes;
                let seconds = now.saturating_duration_since(at).as_secs_f64();
                kbit_per_second(bytes, seconds)
            }
            _ => 0,
        };
        self.last = Some((now, total));
        kbps
    }

    /// kbit/s over the report's `seconds`, and a fresh count for the next one.
    pub(super) fn report(&mut self, seconds: u32) -> u32 {
        kbit_per_second(std::mem::take(&mut self.since_report), f64::from(seconds))
    }

    /// The track is gone: the next one counts from its own start.
    pub(super) fn reset(&mut self) {
        self.last = None;
    }
}

fn kbit_per_second(bytes: u64, seconds: f64) -> u32 {
    if seconds <= 0.0 {
        return 0;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "kbit/s of a stream, rounded"
    )]
    let kbps = (bytes as f64 * 8.0 / 1000.0 / seconds).round() as u32;
    kbps
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_nanos(16_666_667);

    #[test]
    fn the_rate_is_counted_by_the_time_that_went_by() {
        let start = Instant::now();
        let mut arrivals = Arrivals::new(start);
        for n in 1..=90 {
            arrivals.frame(Some(n), false);
        }
        // The tick came half a second late: 90 pictures in 1.5 s are 60 a second, not 90.
        assert_eq!(arrivals.fps(start + Duration::from_millis(1500)), 60);
        assert_eq!(arrivals.fps(start + Duration::from_millis(2500)), 0);
    }

    #[test]
    fn a_repeat_is_not_a_new_picture() {
        let start = Instant::now();
        let mut arrivals = Arrivals::new(start);
        // 30 pictures, each sent twice: a 60-frame stream with 30 of motion.
        for n in 0..60 {
            arrivals.frame(Some(1 + n / 2), false);
        }
        assert_eq!(arrivals.fps(start + Duration::from_secs(1)), 30);
        // Frames without numbers (an older streamer) all count.
        arrivals.frame(None, false);
        arrivals.frame(None, false);
        assert_eq!(arrivals.fps(start + Duration::from_secs(2)), 2);
    }

    #[test]
    fn the_report_names_the_jerks() {
        let start = Instant::now();
        let mut arrivals = Arrivals::new(start);
        let mut steps = Steps::default();
        let mut at = start;
        for n in 0..600 {
            // Every hundredth picture a frame late.
            at += if n % 100 == 99 { FRAME * 2 } else { FRAME };
            arrivals.frame(Some(n + 1), n % 100 == 99);
            steps.shown(at);
        }
        let delay = Duration::from_millis(8);
        assert_eq!(
            arrivals.report(start + Duration::from_secs(5), &mut steps, delay, 1440),
            None
        );
        let stats = arrivals
            .report(start + REPORT_EVERY, &mut steps, delay, 1440)
            .unwrap();
        assert_eq!(
            (stats.arrived, stats.new, stats.shown, stats.late),
            (600, 600, 600, 6)
        );
        assert!((stats.usual_ms - 16.7).abs() < 0.1, "{}", stats.usual_ms);
        assert_eq!((stats.longest_ms, stats.jerks, stats.delay_ms), (33, 6, 8));
        assert!(
            line(&stats).contains("600 new pictures (6 late)"),
            "{}",
            line(&stats)
        );
        assert_eq!(
            arrivals.report(start + REPORT_EVERY * 2, &mut steps, delay, 1440),
            None,
            "nothing came"
        );
    }

    #[test]
    fn what_came_is_counted_a_second_at_a_time_and_over_the_report() {
        let start = Instant::now();
        let mut received = Received::default();
        assert_eq!(received.reading(start, 1_000_000), 0, "the first reading");
        // 35 Mbit/s: 4.375 MB a second.
        let second = Duration::from_secs(1);
        assert_eq!(received.reading(start + second, 5_375_000), 35_000);
        assert_eq!(received.reading(start + second * 2, 9_750_000), 35_000);
        assert_eq!(received.report(2), 35_000);
        assert_eq!(received.report(10), 0, "counted afresh");
        // The track came again and counts from nothing.
        assert_eq!(received.reading(start + second * 3, 100), 0);
        assert_eq!(received.reading(start + second * 4, 2_500_100), 20_000);
        received.reset();
        assert_eq!(
            received.reading(start + second * 5, 3_000_000),
            0,
            "after a reset"
        );
    }

    #[test]
    fn a_report_a_tick_late_counts_its_seconds_whole() {
        let start = Instant::now();
        let mut arrivals = Arrivals::new(start);
        let mut steps = Steps::default();
        let over = REPORT_EVERY + Duration::from_millis(990);
        for n in 0..659 {
            arrivals.frame(Some(n + 1), false);
            steps.shown(start + FRAME * (n + 1));
        }
        let stats = arrivals
            .report(start + over, &mut steps, Duration::ZERO, 1440)
            .unwrap();
        assert_eq!(stats.seconds, 11, "659 pictures in 10.99 s are 60 a second");
        assert_eq!(whole_seconds(Duration::from_millis(10_016)), 10);
    }

    #[test]
    fn a_pause_in_the_stream_is_not_a_jerk() {
        let start = Instant::now();
        let mut arrivals = Arrivals::new(start);
        let mut steps = Steps::default();
        for at in [start + FRAME, start + FRAME * 2] {
            arrivals.frame(None, false);
            steps.shown(at);
        }
        steps.pause();
        for at in [
            start + Duration::from_secs(5),
            start + Duration::from_secs(5) + FRAME,
        ] {
            arrivals.frame(None, false);
            steps.shown(at);
        }
        let stats = arrivals
            .report(start + REPORT_EVERY, &mut steps, Duration::ZERO, 720)
            .unwrap();
        assert_eq!(stats.longest_ms, 16);
    }
}

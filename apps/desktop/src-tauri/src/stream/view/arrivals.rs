//! The pictures that came to the viewer (ADR-0097): the frames a second on its panel, counted
//! by the time that really went by, and every [`REPORT_EVERY`] a line in the log with the
//! waits between them, the jerks a viewer sees.

use std::time::{Duration, Instant};

/// How often the viewer says in the log how the pictures came.
pub(super) const REPORT_EVERY: Duration = Duration::from_secs(10);

pub(super) struct Arrivals {
    /// Pictures since `since`, for the panel.
    count: u32,
    since: Instant,
    last: Option<Instant>,
    /// The waits between pictures since `reported`.
    gaps: Vec<Duration>,
    reported: Instant,
}

impl Arrivals {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            count: 0,
            since: now,
            last: None,
            gaps: Vec::new(),
            reported: now,
        }
    }

    /// A picture came `now`.
    pub(super) fn picture(&mut self, now: Instant) {
        self.count += 1;
        if let Some(last) = self.last.replace(now) {
            self.gaps.push(now.saturating_duration_since(last));
        }
    }

    /// The stream stopped coming: the wait until it comes back is not a jerk.
    pub(super) fn pause(&mut self) {
        self.last = None;
    }

    /// Pictures a second since the last call.
    pub(super) fn fps(&mut self, now: Instant) -> u32 {
        let seconds = now.saturating_duration_since(self.since).as_secs_f64();
        let fps = if seconds > 0.0 {
            (f64::from(self.count) / seconds).round() as u32
        } else {
            0
        };
        self.count = 0;
        self.since = now;
        fps
    }

    /// The line for the log, once [`REPORT_EVERY`] has gone by and pictures came.
    pub(super) fn report(&mut self, now: Instant) -> Option<String> {
        let over = now.saturating_duration_since(self.reported);
        if over < REPORT_EVERY {
            return None;
        }
        self.reported = now;
        let mut gaps = std::mem::take(&mut self.gaps);
        if gaps.is_empty() {
            return None;
        }
        gaps.sort_unstable();
        let usual = gaps[gaps.len() / 2];
        let longest = gaps[gaps.len() - 1];
        let long = gaps.iter().filter(|&&gap| gap > usual * 3 / 2).count();
        Some(format!(
            "[oc-stream] viewer, {} s: {} pictures, usually {:.1} ms apart, longest wait {} ms, \
             {long} waits over 1.5 of the usual",
            over.as_secs(),
            gaps.len() + 1,
            usual.as_secs_f64() * 1000.0,
            longest.as_millis(),
        ))
    }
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
            arrivals.picture(start + FRAME * n);
        }
        // The tick came half a second late: 90 pictures in 1.5 s are 60 a second, not 90.
        assert_eq!(arrivals.fps(start + Duration::from_millis(1500)), 60);
        assert_eq!(arrivals.fps(start + Duration::from_millis(2500)), 0);
    }

    #[test]
    fn the_report_names_the_jerks() {
        let start = Instant::now();
        let mut arrivals = Arrivals::new(start);
        let mut at = start;
        for n in 0..600 {
            // Every hundredth picture a frame late.
            at += if n % 100 == 99 { FRAME * 2 } else { FRAME };
            arrivals.picture(at);
        }
        assert_eq!(arrivals.report(start + Duration::from_secs(5)), None);
        let line = arrivals.report(start + REPORT_EVERY).unwrap();
        assert!(line.contains("600 pictures"), "{line}");
        assert!(line.contains("usually 16.7 ms"), "{line}");
        assert!(line.contains("longest wait 33 ms"), "{line}");
        assert!(line.contains("6 waits over"), "{line}");
        assert_eq!(
            arrivals.report(start + REPORT_EVERY * 2),
            None,
            "nothing came"
        );
    }

    #[test]
    fn a_pause_in_the_stream_is_not_a_jerk() {
        let start = Instant::now();
        let mut arrivals = Arrivals::new(start);
        arrivals.picture(start + FRAME);
        arrivals.picture(start + FRAME * 2);
        arrivals.pause();
        arrivals.picture(start + Duration::from_secs(5));
        arrivals.picture(start + Duration::from_secs(5) + FRAME);
        let line = arrivals.report(start + REPORT_EVERY).unwrap();
        assert!(line.contains("longest wait 16 ms"), "{line}");
    }
}

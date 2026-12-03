//! Members' connections in the owner's log (ADR-0113): whose internet is bad, or the server's.
//!
//! The camp sees its own traffic but not how a member's packets fare on the way, so each app
//! in voice reports what it measures ([`LinkReport`]) every [`LINK_REPORT_SECS`]. Every
//! [`EVERY`] this module puts the fresh reports of the people in voice side by side: one bad
//! line among good ones is that member's internet; most lines bad at once is the server (or
//! its internet); a full upload is the server for sure. The answer goes to the log with a
//! line for each member, so `journalctl` tells it after the fact.

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use oc_proto::{CampState, LinkGrade, LinkReport, StreamStats, WatchStats, LINK_REPORT_SECS};
use tokio::sync::watch;

use crate::livekit::Traffic;

/// How often the log looks at the reports.
const EVERY: Duration = Duration::from_secs(30);
/// A report older than three rounds is from someone who left or whose app went quiet.
const STALE: Duration = Duration::from_secs(3 * LINK_REPORT_SECS);
/// While all is well, a line this often is enough to show the log is alive.
const QUIET_EVERY: Duration = Duration::from_secs(10 * 60);

/// Lost packets from which voice is heard to break up, %.
const BAD_LOSS_PCT: f32 = 5.0;
/// A round trip from which talking over each other begins, ms.
const BAD_RTT_MS: u32 = 300;
/// Jitter beyond what the jitter buffer hides without delay, ms.
const BAD_JITTER_MS: u32 = 50;
/// Share of the owner's upload from which the server's sending is full (ADR-0091).
const UPLOAD_FULL_SHARE: f64 = 0.9;

/// The latest report of each member.
#[derive(Default)]
pub struct LinkReports {
    reports: Mutex<HashMap<String, (Instant, LinkReport)>>,
}

impl LinkReports {
    /// Keeps `user_id`'s newest report. Only members with a session get here, so the map
    /// holds at most one entry per member.
    pub fn put(&self, user_id: &str, report: LinkReport, now: Instant) {
        self.lock().insert(user_id.to_owned(), (now, clean(report)));
    }

    /// The reports still fresh at `now`; older ones are dropped.
    fn fresh(&self, now: Instant) -> HashMap<String, LinkReport> {
        let mut reports = self.lock();
        reports.retain(|_, (at, _)| now.saturating_duration_since(*at) <= STALE);
        reports
            .iter()
            .map(|(id, (_, report))| (id.clone(), report.clone()))
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, LinkReport)>> {
        self.reports.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What an app sends is trusted for the log only: shares are kept within 0–100 and
/// a number that is not one is dropped.
fn clean(report: LinkReport) -> LinkReport {
    let share = |pct: Option<f32>| pct.filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 100.0));
    LinkReport {
        loss_in_pct: share(report.loss_in_pct),
        loss_out_pct: share(report.loss_out_pct),
        ..report
    }
}

/// Whether a member would hear, or be heard, breaking up.
fn is_bad(report: &LinkReport) -> bool {
    matches!(report.grade, LinkGrade::Poor | LinkGrade::Lost)
        || report.loss_in_pct.is_some_and(|p| p >= BAD_LOSS_PCT)
        || report.loss_out_pct.is_some_and(|p| p >= BAD_LOSS_PCT)
        || report.rtt_ms.is_some_and(|ms| ms >= BAD_RTT_MS)
        || report.jitter_ms.is_some_and(|ms| ms >= BAD_JITTER_MS)
}

/// Whose connection is to blame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Nobody in voice has a bad line.
    Fine,
    /// These members' internet: the others are fine.
    Members(Vec<String>),
    /// The only one in voice has a bad line: theirs or the server's, nothing to compare with.
    Unclear(String),
    /// Most lines are bad at once, or the server's upload is full.
    Server {
        /// The server sends about all the owner gave it.
        upload_full: bool,
    },
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fine => f.write_str("all connections are fine"),
            Self::Members(names) => write!(
                f,
                "bad internet at {}; the others are fine, so not the server",
                names.join(", ")
            ),
            Self::Unclear(name) => write!(
                f,
                "bad connection at {name}, alone in voice: their internet or the server's, \
                 nothing to compare with"
            ),
            Self::Server { upload_full: true } => f.write_str(
                "the server: its upload is full (fewer streams, or a higher `ourcamp upload` if \
                 the line has more)",
            ),
            Self::Server { upload_full: false } => {
                f.write_str("the server or its internet: most connections are bad at once")
            }
        }
    }
}

/// Puts the lines of the people in voice side by side. `seen`: name and report of each.
fn diagnose(seen: &[(String, LinkReport)], upload_full: bool) -> Verdict {
    let bad: Vec<String> = seen
        .iter()
        .filter(|(_, report)| is_bad(report))
        .map(|(name, _)| name.clone())
        .collect();
    if bad.is_empty() {
        return Verdict::Fine;
    }
    if upload_full {
        return Verdict::Server { upload_full };
    }
    if seen.len() == 1 {
        return Verdict::Unclear(bad.into_iter().next().unwrap_or_default());
    }
    // Two people's lines going bad together is more likely the side they share.
    if bad.len() >= 2 && bad.len() * 2 >= seen.len() {
        return Verdict::Server { upload_full };
    }
    Verdict::Members(bad)
}

/// Whether the server sends about all the owner gave it (ADR-0091). Unknown without either.
fn upload_full(traffic: Option<Traffic>, upload_mbps: Option<u32>) -> bool {
    match (traffic, upload_mbps) {
        (Some(traffic), Some(mbps)) => {
            traffic.sent_bps as f64 >= f64::from(mbps) * 1_000_000.0 * UPLOAD_FULL_SHARE
        }
        _ => false,
    }
}

/// The fresh reports of the people in voice now, by name, in the order of the channels.
fn seen_in_voice(
    camp: &CampState,
    reports: &HashMap<String, LinkReport>,
) -> Vec<(String, LinkReport)> {
    camp.presence
        .iter()
        .flat_map(|channel| &channel.members)
        .filter_map(|present| {
            let report = reports.get(&present.user_id)?;
            let name = camp
                .members
                .iter()
                .find(|m| m.user_id == present.user_id)
                .map_or(present.user_id.as_str(), |m| m.name.as_str());
            Some((name.to_owned(), report.clone()))
        })
        .collect()
}

/// One member's line in the log.
fn describe(name: &str, report: &LinkReport) -> String {
    let grade = match report.grade {
        LinkGrade::Excellent => "excellent",
        LinkGrade::Good => "good",
        LinkGrade::Poor => "poor",
        LinkGrade::Lost => "lost",
    };
    let mut line = format!("{name}: {grade}");
    if let Some(ms) = report.rtt_ms {
        let _ = write!(line, ", ping {ms} ms");
    }
    let pct = |p: Option<f32>| p.map_or_else(|| "?".to_owned(), |p| format!("{p:.1} %"));
    if report.loss_in_pct.is_some() || report.loss_out_pct.is_some() {
        let _ = write!(
            line,
            ", loss from server {} / to server {}",
            pct(report.loss_in_pct),
            pct(report.loss_out_pct)
        );
    }
    if let Some(ms) = report.jitter_ms {
        let _ = write!(line, ", jitter {ms} ms");
    }
    if is_bad(report) {
        line.push_str("  <- bad");
    }
    line
}

/// The streamer's line in the log (ADR-0115): what the source gave and what went out.
pub fn describe_stream(name: &str, s: &StreamStats) -> String {
    let per_s = |n: u32| f64::from(n) / f64::from(s.seconds.max(1));
    format!(
        "{name}: {}p{} · source {:.1}/s (missed {}, thinned {}, same picture {}, longest wait {} ms) · sent {:.1}/s, new {:.1}/s, repeats {} · {} kbit/s",
        s.height,
        s.fps,
        per_s(s.made),
        s.missed,
        s.thinned,
        s.same,
        s.longest_ms,
        per_s(s.sent),
        per_s(s.new),
        s.repeated,
        s.kbps,
    )
}

/// A viewer's line in the log (ADR-0115): what arrived and how evenly it was shown.
pub fn describe_watch(name: &str, streamer: &str, w: &WatchStats) -> String {
    let per_s = |n: u32| f64::from(n) / f64::from(w.seconds.max(1));
    let usual = if w.usual_ms.is_finite() {
        w.usual_ms
    } else {
        0.0
    };
    let mut line = format!(
        "{name} watches {streamer}: {}p · arrived {:.1}/s, new {:.1}/s · shown {:.1}/s, late {} · step {usual:.1} ms, longest {} ms, jerks {} · delay {} ms",
        w.height,
        per_s(w.arrived),
        per_s(w.new),
        per_s(w.shown),
        w.late,
        w.longest_ms,
        w.jerks,
        w.delay_ms,
    );
    // An app before ADR-0120 does not count it.
    if w.kbps > 0 {
        let _ = write!(line, " · {} kbit/s", w.kbps);
    }
    line
}

/// The server's own side of the picture.
fn describe_traffic(traffic: Option<Traffic>, upload_mbps: Option<u32>) -> String {
    let mbit = |bps: u64| bps as f64 / 1_000_000.0;
    let mut line = traffic.map_or_else(
        || "server traffic unknown".to_owned(),
        |t| {
            format!(
                "server sends {:.1} Mbit/s, receives {:.1} Mbit/s",
                mbit(t.sent_bps),
                mbit(t.received_bps)
            )
        },
    );
    if let Some(mbps) = upload_mbps {
        let _ = write!(line, " (upload given: {mbps} Mbit/s)");
    }
    line
}

/// When a round is worth a log entry: a change, any trouble, or a sign of life now and then.
fn worth_logging(verdict: &Verdict, last: Option<&Verdict>, since_last: Duration) -> bool {
    last != Some(verdict) || *verdict != Verdict::Fine || since_last >= QUIET_EVERY
}

/// Logs the members' connections until the camp stops.
pub async fn run(
    reports: Arc<LinkReports>,
    camp: watch::Receiver<Arc<CampState>>,
    traffic: Option<watch::Receiver<Option<Traffic>>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(EVERY);
    let mut last: Option<(Verdict, Instant)> = None;
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = shutdown.wait_for(|&stopping| stopping) => return,
        }
        let now = Instant::now();
        let fresh = reports.fresh(now);
        let camp = Arc::clone(&camp.borrow());
        let seen = seen_in_voice(&camp, &fresh);
        if seen.is_empty() {
            // Nobody in voice (or only apps older than the reports): nothing to say.
            last = None;
            continue;
        }
        let traffic = traffic.as_ref().and_then(|t| *t.borrow());
        let verdict = diagnose(&seen, upload_full(traffic, camp.upload_mbps));
        let since = last.as_ref().map_or(Duration::MAX, |(_, at)| now - *at);
        if !worth_logging(&verdict, last.as_ref().map(|(v, _)| v), since) {
            continue;
        }
        for (name, report) in &seen {
            eprintln!("[oc-server] link {}", describe(name, report));
        }
        eprintln!(
            "[oc-server] link verdict: {verdict} · {}",
            describe_traffic(traffic, camp.upload_mbps)
        );
        last = Some((verdict, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> LinkReport {
        LinkReport {
            grade: LinkGrade::Excellent,
            rtt_ms: Some(40),
            loss_in_pct: Some(0.0),
            loss_out_pct: Some(0.2),
            jitter_ms: Some(3),
            stream: None,
            watch: None,
        }
    }

    fn lossy() -> LinkReport {
        LinkReport {
            loss_in_pct: Some(12.0),
            ..good()
        }
    }

    fn seen(lines: &[(&str, LinkReport)]) -> Vec<(String, LinkReport)> {
        lines
            .iter()
            .map(|(n, r)| ((*n).to_owned(), r.clone()))
            .collect()
    }

    #[test]
    fn what_makes_a_line_bad() {
        assert!(!is_bad(&good()));
        assert!(is_bad(&lossy()));
        assert!(is_bad(&LinkReport {
            grade: LinkGrade::Poor,
            ..good()
        }));
        assert!(is_bad(&LinkReport {
            rtt_ms: Some(450),
            ..good()
        }));
        assert!(is_bad(&LinkReport {
            jitter_ms: Some(80),
            ..good()
        }));
        assert!(is_bad(&LinkReport {
            loss_out_pct: Some(6.5),
            ..good()
        }));
        // Nothing measured yet is no evidence of trouble.
        let unmeasured = LinkReport {
            rtt_ms: None,
            loss_in_pct: None,
            loss_out_pct: None,
            jitter_ms: None,
            ..good()
        };
        assert!(!is_bad(&unmeasured));
    }

    #[test]
    fn one_bad_line_among_good_ones_is_that_members_internet() {
        let lines = seen(&[("Лена", good()), ("Дима", lossy()), ("Артём", good())]);
        assert_eq!(
            diagnose(&lines, false),
            Verdict::Members(vec!["Дима".into()])
        );
    }

    #[test]
    fn most_lines_bad_at_once_is_the_server() {
        let lines = seen(&[("Лена", lossy()), ("Дима", lossy()), ("Артём", good())]);
        assert_eq!(
            diagnose(&lines, false),
            Verdict::Server { upload_full: false }
        );
        let two = seen(&[("Лена", lossy()), ("Дима", lossy())]);
        assert_eq!(
            diagnose(&two, false),
            Verdict::Server { upload_full: false }
        );
    }

    #[test]
    fn a_few_bad_lines_in_a_crowd_are_theirs() {
        let lines = seen(&[
            ("a", lossy()),
            ("b", lossy()),
            ("c", good()),
            ("d", good()),
            ("e", good()),
        ]);
        assert_eq!(
            diagnose(&lines, false),
            Verdict::Members(vec!["a".into(), "b".into()])
        );
    }

    #[test]
    fn alone_in_voice_there_is_nothing_to_compare_with() {
        assert_eq!(
            diagnose(&seen(&[("Лена", lossy())]), false),
            Verdict::Unclear("Лена".into())
        );
        assert_eq!(diagnose(&seen(&[("Лена", good())]), false), Verdict::Fine);
    }

    #[test]
    fn a_full_upload_is_the_server_even_for_one_bad_line() {
        let lines = seen(&[("Лена", good()), ("Дима", lossy()), ("Артём", good())]);
        assert_eq!(
            diagnose(&lines, true),
            Verdict::Server { upload_full: true }
        );
        // A full upload nobody suffers from is no trouble yet.
        assert_eq!(diagnose(&seen(&[("Лена", good())]), true), Verdict::Fine);
    }

    #[test]
    fn the_upload_is_full_near_what_the_owner_gave() {
        let sending = |mbit: u64| {
            Some(Traffic {
                sent_bps: mbit * 1_000_000,
                received_bps: 0,
            })
        };
        assert!(upload_full(sending(46), Some(50)));
        assert!(!upload_full(sending(30), Some(50)));
        assert!(!upload_full(sending(46), None));
        assert!(!upload_full(None, Some(50)));
    }

    #[test]
    fn stale_reports_are_dropped() {
        let reports = LinkReports::default();
        let start = Instant::now();
        reports.put("u1", good(), start);
        reports.put("u2", good(), start + Duration::from_secs(25));
        let later = start + STALE + Duration::from_secs(1);
        let fresh = reports.fresh(later);
        assert!(!fresh.contains_key("u1"));
        assert!(fresh.contains_key("u2"));
    }

    #[test]
    fn nonsense_from_an_app_is_kept_in_bounds() {
        let report = clean(LinkReport {
            loss_in_pct: Some(f32::NAN),
            loss_out_pct: Some(250.0),
            ..good()
        });
        assert_eq!(report.loss_in_pct, None);
        assert_eq!(report.loss_out_pct, Some(100.0));
    }

    #[test]
    fn only_people_in_voice_count_by_their_names() {
        let camp: CampState = serde_json::from_value(serde_json::json!({
            "name": "Проба",
            "channels": [],
            "members": [
                { "userId": "u1", "name": "Лена", "role": "member" },
                { "userId": "u2", "name": "Дима", "role": "admin" },
            ],
            "presence": [{ "channelId": "c0", "members": [{ "userId": "u1", "micMuted": false }] }],
        }))
        .unwrap();
        let reports = HashMap::from([("u1".to_owned(), good()), ("u2".to_owned(), lossy())]);
        assert_eq!(seen_in_voice(&camp, &reports), seen(&[("Лена", good())]));
    }

    #[test]
    fn a_line_says_what_was_measured() {
        assert_eq!(
            describe("Лена", &lossy()),
            "Лена: excellent, ping 40 ms, loss from server 12.0 % / to server 0.2 %, jitter 3 ms  <- bad"
        );
        let bare = LinkReport {
            rtt_ms: None,
            loss_in_pct: None,
            loss_out_pct: None,
            jitter_ms: None,
            grade: LinkGrade::Good,
            stream: None,
            watch: None,
        };
        assert_eq!(describe("Дима", &bare), "Дима: good");
    }

    #[test]
    fn stream_lines_say_per_second_what_was_new() {
        let stream = StreamStats {
            seconds: 10,
            height: 1440,
            fps: 60,
            made: 600,
            missed: 2,
            thinned: 0,
            same: 300,
            sent: 600,
            repeated: 0,
            new: 300,
            longest_ms: 34,
            kbps: 18_000,
        };
        assert_eq!(
            describe_stream("abeme", &stream),
            "abeme: 1440p60 · source 60.0/s (missed 2, thinned 0, same picture 300, longest wait 34 ms) · sent 60.0/s, new 30.0/s, repeats 0 · 18000 kbit/s"
        );
        let watch = WatchStats {
            streamer: "u1".into(),
            seconds: 10,
            height: 1440,
            arrived: 600,
            new: 300,
            shown: 299,
            late: 1,
            usual_ms: f32::NAN,
            longest_ms: 50,
            jerks: 3,
            delay_ms: 20,
            kbps: 0,
        };
        assert_eq!(
            describe_watch("bleedeesh", "abeme", &watch),
            "bleedeesh watches abeme: 1440p · arrived 60.0/s, new 30.0/s · shown 29.9/s, late 1 · step 0.0 ms, longest 50 ms, jerks 3 · delay 20 ms",
            "an app that does not count what came"
        );
        assert!(describe_watch(
            "bleedeesh",
            "abeme",
            &WatchStats {
                kbps: 31_480,
                ..watch
            }
        )
        .ends_with(" · delay 20 ms · 31480 kbit/s"));
    }

    #[test]
    fn the_log_speaks_on_change_on_trouble_and_now_and_then() {
        let short = Duration::from_secs(30);
        assert!(worth_logging(&Verdict::Fine, None, Duration::MAX));
        assert!(!worth_logging(&Verdict::Fine, Some(&Verdict::Fine), short));
        assert!(worth_logging(
            &Verdict::Fine,
            Some(&Verdict::Fine),
            QUIET_EVERY
        ));
        let trouble = Verdict::Unclear("Лена".into());
        assert!(worth_logging(&trouble, Some(&trouble), short));
    }
}

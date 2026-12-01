//! How much the camp's LiveKit sends and receives (ADR-0090), for the server window.
//!
//! LiveKit counts the media bytes it forwards in its Prometheus metrics,
//! `livekit_packet_bytes{direction="outgoing"|"incoming",…}`. The managed LiveKit serves them
//! on a loopback port of their own (`bind_addresses` keeps them off the network); every
//! [`EVERY`] this task reads the page and turns the growth of the counters into bits per
//! second. Sending is what loads a home connection: every voice goes to every listener.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::header::HOST;
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::Instant;

/// How often the counters are read. Short enough to follow a stream starting, long enough
/// for a steady figure.
const EVERY: Duration = Duration::from_secs(2);
/// A metrics page on loopback answers in milliseconds; anything slower is a LiveKit in trouble.
const TIMEOUT: Duration = Duration::from_secs(1);

/// The camp's media traffic right now, bits per second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Traffic {
    /// To the members: what fills the owner's upload.
    pub sent_bps: u64,
    /// From the members.
    pub received_bps: u64,
}

/// Bytes LiveKit has sent and received since it started: the sums of `livekit_packet_bytes`
/// over its labels (first sends and retransmissions alike). Before the first packet LiveKit
/// lists no such series, which is zero.
fn totals(metrics: &str) -> (f64, f64) {
    let (mut sent, mut received) = (0.0, 0.0);
    for line in metrics.lines() {
        let Some(rest) = line.strip_prefix("livekit_packet_bytes{") else {
            continue;
        };
        let Some((labels, value)) = rest.split_once('}') else {
            continue;
        };
        let Ok(value) = value.trim().parse::<f64>() else {
            continue;
        };
        if labels.contains(r#"direction="outgoing""#) {
            sent += value;
        } else if labels.contains(r#"direction="incoming""#) {
            received += value;
        }
    }
    (sent, received)
}

/// Turns successive counter readings into rates.
#[derive(Debug, Default)]
struct Meter {
    last: Option<(Instant, f64, f64)>,
}

impl Meter {
    /// `None` for the first reading and after LiveKit restarted (its counters began anew).
    fn update(&mut self, now: Instant, sent: f64, received: f64) -> Option<Traffic> {
        let previous = self.last.replace((now, sent, received));
        let (then, sent_before, received_before) = previous?;
        let seconds = now.duration_since(then).as_secs_f64();
        if seconds <= 0.0 || sent < sent_before || received < received_before {
            return None;
        }
        // Rounded to whole bits per second: the cast cannot lose anything that matters.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let bps = |bytes: f64| (bytes * 8.0 / seconds).round() as u64;
        Some(Traffic {
            sent_bps: bps(sent - sent_before),
            received_bps: bps(received - received_before),
        })
    }
}

/// The metrics page, plain HTTP on loopback.
async fn fetch(port: u16) -> Result<String, String> {
    let exchange = async {
        let tcp = TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(|e| e.to_string())?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(connection);
        let request = Request::builder()
            .method(Method::GET)
            .uri("/metrics")
            .header(HOST, format!("127.0.0.1:{port}"))
            .body(Empty::<Bytes>::new())
            .map_err(|e| e.to_string())?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("metrics: {}", response.status()));
        }
        let body = response
            .into_body()
            .collect()
            .await
            .map_err(|e| e.to_string())?
            .to_bytes();
        String::from_utf8(body.to_vec()).map_err(|e| e.to_string())
    };
    tokio::time::timeout(TIMEOUT, exchange)
        .await
        .map_err(|_| "metrics: timed out".to_owned())?
}

/// Reads the counters until a stop is asked for. `None` while LiveKit does not answer
/// (starting, restarting) or until two readings give a rate.
pub(super) async fn follow(
    port: u16,
    mut stop: watch::Receiver<bool>,
    traffic: watch::Sender<Option<Traffic>>,
) {
    let mut meter = Meter::default();
    let mut tick = tokio::time::interval(EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = super::stopping(&mut stop) => return,
        }
        let now = if let Ok(page) = fetch(port).await {
            let (sent, received) = totals(&page);
            meter.update(Instant::now(), sent, received)
        } else {
            meter = Meter::default();
            None
        };
        traffic.send_if_modified(|current| {
            let changed = *current != now;
            *current = now;
            changed
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines as LiveKit 1.13.9 printed them after a test room (checked 2026-12-01).
    const PAGE: &str = "\
# HELP livekit_packet_bytes \n\
# TYPE livekit_packet_bytes counter\n\
livekit_packet_bytes{country=\"\",direction=\"incoming\",node_id=\"ND_1\",node_type=\"SERVER\",transmission=\"initial\"} 97473\n\
livekit_packet_bytes{country=\"\",direction=\"outgoing\",node_id=\"ND_1\",node_type=\"SERVER\",transmission=\"initial\"} 75720\n\
livekit_packet_bytes{country=\"\",direction=\"outgoing\",node_id=\"ND_1\",node_type=\"SERVER\",transmission=\"retransmit\"} 1.5e+03\n\
livekit_packet_total{country=\"\",direction=\"outgoing\",node_id=\"ND_1\",node_type=\"SERVER\",transmission=\"initial\"} 52\n\
livekit_psrpc_bytes_total{direction=\"tx\",kind=\"stream\"} 127014\n";

    #[test]
    fn the_byte_counters_are_summed_by_direction() {
        assert_eq!(totals(PAGE), (77_220.0, 97_473.0));
        assert_eq!(totals("# nothing sent yet\n"), (0.0, 0.0));
    }

    #[test]
    fn growth_over_time_is_bits_per_second() {
        let start = Instant::now();
        let mut meter = Meter::default();
        assert_eq!(
            meter.update(start, 1000.0, 500.0),
            None,
            "one reading is no rate"
        );
        let later = start + Duration::from_secs(2);
        assert_eq!(
            meter.update(later, 1000.0 + 250_000.0, 500.0 + 25_000.0),
            Some(Traffic {
                sent_bps: 1_000_000,
                received_bps: 100_000
            })
        );
    }

    #[test]
    fn a_restarted_livekit_starts_over() {
        let start = Instant::now();
        let mut meter = Meter::default();
        meter.update(start, 9_000_000.0, 9_000_000.0);
        let restarted = start + Duration::from_secs(2);
        assert_eq!(meter.update(restarted, 100.0, 100.0), None);
        let next = restarted + Duration::from_secs(2);
        assert_eq!(
            meter.update(next, 100.0, 100.0),
            Some(Traffic::default()),
            "and then counts from the new counters"
        );
    }
}

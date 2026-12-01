//! Places for streams (ADR-0091). A member asks for one before streaming; the server says
//! no once as many people stream as the owner's upload allows ([`oc_proto::stream_limit`]).
//!
//! Who streams is known from presence (`streaming`, ADR-0049), but only a poll after the
//! light layer appears. A place given meanwhile is held for [`HELD`], so two people
//! starting together cannot both take the last one.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use oc_proto::{stream_limit, CampState};

/// How long a given place waits for its stream to show in presence. Starting takes a
/// second or two, a presence poll up to two more; the rest is slack.
const HELD: Duration = Duration::from_secs(15);

/// Places given out and not yet seen as streams.
#[derive(Debug, Default)]
pub(crate) struct StreamPlaces {
    given: Mutex<HashMap<String, Instant>>,
}

impl StreamPlaces {
    /// Gives `user_id` a place, or the limit when there is none left. Someone already
    /// streaming keeps theirs: switching to another window is no new stream.
    pub(crate) fn take(&self, user_id: &str, state: &CampState, now: Instant) -> Result<(), u32> {
        let limit = stream_limit(state.upload_mbps);
        let streaming: HashSet<&str> = state
            .presence
            .iter()
            .flat_map(|channel| &channel.members)
            .filter(|m| m.streaming)
            .map(|m| m.user_id.as_str())
            .collect();
        if streaming.contains(user_id) {
            return Ok(());
        }
        let mut given = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        given.retain(|id, at| {
            now.saturating_duration_since(*at) < HELD && !streaming.contains(id.as_str())
        });
        let waiting = given.keys().filter(|id| id.as_str() != user_id).count();
        let taken = streaming.len() + waiting;
        if u32::try_from(taken).unwrap_or(u32::MAX) >= limit {
            return Err(limit);
        }
        given.insert(user_id.to_owned(), now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oc_proto::{ChannelPresence, PresentMember};

    fn state(upload_mbps: Option<u32>, streaming: &[&str]) -> CampState {
        CampState {
            presence: vec![ChannelPresence {
                channel_id: "c0".into(),
                members: streaming
                    .iter()
                    .map(|id| PresentMember {
                        user_id: (*id).into(),
                        mic_muted: false,
                        streaming: true,
                    })
                    .chain(std::iter::once(PresentMember {
                        user_id: "listener".into(),
                        mic_muted: false,
                        streaming: false,
                    }))
                    .collect(),
            }],
            upload_mbps,
            ..CampState::default()
        }
    }

    #[test]
    fn places_run_out_at_the_limit() {
        let places = StreamPlaces::default();
        let now = Instant::now();
        let unset = state(None, &["u1"]);
        assert_eq!(
            places.take("u2", &unset, now),
            Ok(()),
            "two without a speed"
        );
        assert_eq!(places.take("u3", &unset, now), Err(2));
        assert_eq!(
            places.take("u1", &unset, now),
            Ok(()),
            "a streamer keeps theirs"
        );
        assert_eq!(
            places.take("u2", &unset, now),
            Ok(()),
            "asking again is the same place"
        );
    }

    #[test]
    fn a_place_not_used_comes_back() {
        let places = StreamPlaces::default();
        let now = Instant::now();
        let one = state(Some(20), &[]);
        assert_eq!(places.take("u1", &one, now), Ok(()));
        assert_eq!(places.take("u2", &one, now), Err(1), "held for u1");
        let later = now + HELD;
        assert_eq!(places.take("u2", &one, later), Ok(()), "u1 never streamed");
    }

    #[test]
    fn a_stream_seen_in_presence_holds_its_place_for_good() {
        let places = StreamPlaces::default();
        let now = Instant::now();
        assert_eq!(places.take("u1", &state(Some(20), &[]), now), Ok(()));
        let streaming = state(Some(20), &["u1"]);
        let much_later = now + HELD * 10;
        assert_eq!(places.take("u2", &streaming, much_later), Err(1));
        assert_eq!(
            places.take("u2", &state(Some(20), &[]), much_later),
            Ok(()),
            "u1 stopped"
        );
    }

    #[test]
    fn more_upload_more_places() {
        let places = StreamPlaces::default();
        let now = Instant::now();
        let wide = state(Some(100), &["a", "b", "c", "d", "e", "f", "g", "h"]);
        assert_eq!(places.take("i", &wide, now), Ok(()), "the ninth of 9");
        assert_eq!(places.take("j", &wide, now), Err(9));
    }
}

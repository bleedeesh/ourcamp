//! Passes into closed campfires (ADR-0098). Moderators and admins come into a closed
//! campfire by themselves; anyone else only when one of them moves them in. The move gives
//! a pass for that campfire, and the room token asks for it.
//!
//! A pass is kept while its holder sits in that campfire, and a while after they were last
//! seen there ([`GRACE`]): a dropped connection gets back in (ADR-0087), while someone who
//! left for good cannot walk back in later. Sitting in another campfire ends it at once.
//! Passes live in memory: after a restart of the server only those who sit there get back
//! (their seat is checked too, by the caller).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a pass outlives its holder's last moment in the campfire: the client's own
/// tries to get back after a drop take under a minute (ADR-0087).
pub(crate) const GRACE: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
struct Pass {
    channel: String,
    /// When the holder was last seen in the campfire, or got the pass.
    seen: Instant,
}

/// Everyone's passes, one each. Shared by the manager (moves, tokens) and the presence
/// loop (who sits where).
#[derive(Debug, Default)]
pub(crate) struct Passes {
    passes: Mutex<HashMap<String, Pass>>,
}

impl Passes {
    /// `user_id` was moved into the closed campfire `channel_id`; an earlier pass goes.
    pub(crate) fn give(&self, user_id: &str, channel_id: &str, now: Instant) {
        self.lock().insert(
            user_id.to_owned(),
            Pass {
                channel: channel_id.to_owned(),
                seen: now,
            },
        );
    }

    /// Whether `user_id` holds a live pass into `channel_id`.
    pub(crate) fn admits(&self, user_id: &str, channel_id: &str, now: Instant) -> bool {
        self.lock().get(user_id).is_some_and(|pass| {
            pass.channel == channel_id && now.saturating_duration_since(pass.seen) < GRACE
        })
    }

    /// After every look at who sits where: a holder in their campfire keeps the pass fresh,
    /// one in another loses it, one gone longer than [`GRACE`] loses it too.
    pub(crate) fn observe<'a>(&self, seat: impl Fn(&str) -> Option<&'a str>, now: Instant) {
        self.lock().retain(|user_id, pass| match seat(user_id) {
            Some(room) if room == pass.channel => {
                pass.seen = now;
                true
            }
            Some(_) => false,
            None => now.saturating_duration_since(pass.seen) < GRACE,
        });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Pass>> {
        self.passes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_lets_in_only_where_it_was_given() {
        let passes = Passes::default();
        let now = Instant::now();
        passes.give("u1", "closed", now);
        assert!(passes.admits("u1", "closed", now));
        assert!(!passes.admits("u1", "other", now));
        assert!(!passes.admits("u2", "closed", now));
    }

    #[test]
    fn sitting_there_keeps_the_pass_and_a_drop_gets_back_in() {
        let passes = Passes::default();
        let start = Instant::now();
        passes.give("u1", "closed", start);
        // An hour in the campfire, then the connection drops.
        let hour = start + Duration::from_secs(3600);
        passes.observe(|_| Some("closed"), hour);
        let after_drop = hour + Duration::from_secs(30);
        passes.observe(|_| None, after_drop);
        assert!(passes.admits("u1", "closed", after_drop));
    }

    #[test]
    fn gone_for_good_the_pass_ends() {
        let passes = Passes::default();
        let start = Instant::now();
        passes.give("u1", "closed", start);
        let later = start + GRACE + Duration::from_secs(1);
        passes.observe(|_| None, later);
        assert!(!passes.admits("u1", "closed", later));
    }

    #[test]
    fn going_to_another_campfire_ends_the_pass_at_once() {
        let passes = Passes::default();
        let start = Instant::now();
        passes.give("u1", "closed", start);
        passes.observe(|_| Some("open"), start + Duration::from_secs(1));
        assert!(!passes.admits("u1", "closed", start + Duration::from_secs(2)));
    }

    #[test]
    fn a_pass_not_used_yet_is_not_taken_away_before_its_time() {
        // Moved, the app is still joining: nobody sees them anywhere for a moment.
        let passes = Passes::default();
        let start = Instant::now();
        passes.give("u1", "closed", start);
        passes.observe(|_| None, start + Duration::from_secs(2));
        assert!(passes.admits("u1", "closed", start + Duration::from_secs(3)));
    }
}

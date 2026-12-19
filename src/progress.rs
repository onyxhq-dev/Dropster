//! Decides whether Twitch is counting the time, only from numbers Twitch itself reports.

use std::collections::HashMap;

use crate::twitch::Session;

/// Watched seconds without a gain after which a channel is given up.
const STALL: i64 = 600;
/// A longer pause between two polls means the computer slept or was offline.
const LONGEST_GAP: i64 = 60;

#[derive(Debug, PartialEq)]
pub enum Step {
    /// A new starting point. It may be left over from earlier watching, so it proves nothing.
    First,
    Same,
    Gained(u32),
    Full,
    Stalled,
}

#[derive(Default)]
pub struct Tracker {
    minutes: HashMap<String, u32>,
    last_poll: Option<i64>,
    /// Seconds really watched since the last gain.
    idle: i64,
}

impl Tracker {
    pub fn new() -> Tracker {
        Tracker::default()
    }

    /// Call after every poll of the stream.
    pub fn polled(&mut self, now: i64, ok: bool) {
        let gap = now - self.last_poll.replace(now).unwrap_or(now);
        if ok && (0..=LONGEST_GAP).contains(&gap) {
            self.idle += gap;
        }
    }

    pub fn stalled(&self) -> bool {
        self.idle >= STALL
    }

    pub fn gained(&mut self) {
        self.idle = 0;
    }

    /// Call with Twitch's counter.
    pub fn see(&mut self, session: Option<&Session>) -> Step {
        if let Some(s) = session {
            let before = self.minutes.insert(s.drop_id.clone(), s.minutes);
            if before.is_none_or(|minutes| s.minutes > minutes) {
                self.idle = 0;
                return match before {
                    _ if s.minutes >= s.required => Step::Full,
                    Some(minutes) => Step::Gained(s.minutes - minutes),
                    None => Step::First,
                };
            }
        }
        if self.stalled() { Step::Stalled } else { Step::Same }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str, minutes: u32) -> Session {
        Session { drop_id: id.into(), minutes, required: 60 }
    }

    /// Polls every 20 seconds and returns the new time.
    fn watch(t: &mut Tracker, from: i64, seconds: i64) -> i64 {
        for i in 0..=seconds / 20 {
            t.polled(from + i * 20, true);
        }
        from + seconds
    }

    #[test]
    fn only_a_rising_counter_is_progress() {
        let mut t = Tracker::new();
        assert_eq!(t.see(Some(&s("a", 41))), Step::First); // left over from earlier, proves nothing
        assert_eq!(t.see(Some(&s("a", 41))), Step::Same);
        assert_eq!(t.see(Some(&s("a", 43))), Step::Gained(2));
        assert_eq!(t.see(Some(&s("b", 5))), Step::First); // another drop, new starting point
        assert_eq!(t.see(Some(&s("b", 60))), Step::Full);
        assert_eq!(Tracker::new().see(Some(&s("a", 60))), Step::Full); // was full before we came
    }

    #[test]
    fn ten_watched_minutes_without_a_gain_is_a_stall() {
        let mut t = Tracker::new();
        let now = watch(&mut t, 0, 580);
        assert_eq!(t.see(None), Step::Same);
        watch(&mut t, now, 40);
        assert_eq!(t.see(None), Step::Stalled);
    }

    #[test]
    fn a_leftover_drop_does_not_hide_a_stall() {
        let mut t = Tracker::new();
        t.see(Some(&s("a", 41)));
        watch(&mut t, 0, 620);
        assert_eq!(t.see(Some(&s("a", 41))), Step::Stalled);
    }

    #[test]
    fn sleep_and_outages_do_not_count_as_watching() {
        let mut t = Tracker::new();
        let now = watch(&mut t, 0, 300);
        t.polled(now + 7200, true); // the PC slept for two hours
        for i in 1..60 {
            t.polled(now + 7200 + i * 20, false);
        } // then 20 minutes without network
        assert_eq!(t.see(None), Step::Same);
    }

    #[test]
    fn a_drop_that_stays_full_is_reported_once_and_then_stalls() {
        let mut t = Tracker::new();
        assert_eq!(t.see(Some(&s("a", 60))), Step::Full);
        assert_eq!(t.see(Some(&s("a", 60))), Step::Same);
        watch(&mut t, 0, 620);
        assert_eq!(t.see(Some(&s("a", 60))), Step::Stalled);
    }

    #[test]
    fn two_leftover_drops_in_turns_still_stall() {
        let mut t = Tracker::new();
        let mut last = Step::Same;
        for n in 0..60 {
            t.polled(n * 20, true);
            last = t.see(Some(&s(if n % 2 == 0 { "a" } else { "b" }, 5)));
        }
        assert_eq!(last, Step::Stalled);
    }

    #[test]
    fn progress_seen_elsewhere_starts_the_ten_minutes_again() {
        let mut t = Tracker::new();
        watch(&mut t, 0, 620);
        t.gained();
        assert_eq!(t.see(None), Step::Same);
    }
}

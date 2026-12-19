const STALL: i64 = 600;
const LONGEST_GAP: i64 = 60;
const LATE: i64 = 2 * 60;

#[derive(Default)]
pub struct Tracker {
    last_poll: Option<i64>,
    idle: i64,
}

impl Tracker {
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
}

pub struct Reached {
    drop: String,
    minutes: u32,
    pub at: i64,
}

impl Reached {
    pub fn at(now: i64) -> Reached {
        Reached { drop: String::new(), minutes: 0, at: now }
    }

    pub fn then(&self, now: i64, drop: String, minutes: u32) -> Reached {
        let gained = i64::from(minutes) - i64::from(self.minutes);
        let expected = self.at + gained * 60;
        let at = if self.drop.is_empty() || gained == 0 {
            self.at
        } else if gained > 0 && (now - LATE..=now).contains(&expected) {
            expected
        } else {
            now
        };
        Reached { drop, minutes, at }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(first: u32, steps: &[(i64, &str, u32)]) -> i64 {
        let start = Reached::at(0).then(0, "a".into(), first);
        steps.iter().fold(start, |r, (now, drop, minutes)| r.then(*now, drop.to_string(), *minutes)).at
    }

    #[test]
    fn a_minute_was_reached_a_minute_after_the_one_before() {
        assert_eq!(after(7, &[(130, "a", 9)]), 120);
        assert_eq!(after(7, &[(70, "a", 8), (110, "a", 9), (190, "a", 10)]), 170);
        assert_eq!(after(7, &[(70, "a", 8), (70, "a", 8)]), 60);
    }

    #[test]
    fn lost_minutes_start_the_count_again() {
        assert_eq!(after(7, &[(400, "a", 8)]), 400);
    }

    #[test]
    fn the_next_drop_goes_on_or_starts_at_zero() {
        assert_eq!(after(15, &[(65, "b", 16)]), 60);
        assert_eq!(after(15, &[(40, "b", 15)]), 0);
        assert_eq!(after(15, &[(40, "b", 0)]), 40);
    }

    fn watch(t: &mut Tracker, from: i64, seconds: i64) -> i64 {
        for i in 0..=seconds / 20 {
            t.polled(from + i * 20, true);
        }
        from + seconds
    }

    #[test]
    fn ten_watched_minutes_without_a_gain_is_a_stall() {
        let mut t = Tracker::default();
        let now = watch(&mut t, 0, 580);
        assert!(!t.stalled());
        watch(&mut t, now, 40);
        assert!(t.stalled());
        t.gained();
        assert!(!t.stalled());
    }

    #[test]
    fn sleep_and_outages_do_not_count_as_watching() {
        let mut t = Tracker::default();
        let now = watch(&mut t, 0, 300);
        t.polled(now + 7200, true);
        for i in 1..60 {
            t.polled(now + 7200 + i * 20, false);
        }
        assert!(!t.stalled());
    }
}

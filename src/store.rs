use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, ZonedDateTime};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::Result;
use crate::letter::Letters;
use crate::vault::Vault;

const SETTINGS: &str = "config/settings.json";
const ACTIVITY: &str = "logs/activity.json";
const STATS: &str = "logs/stats.json";
const DAYS: usize = 400;
const EVENTS: usize = 200;
const CLAIMS: usize = 100;
const REPEAT: i64 = 60 * 60;
const SKIPS: usize = 500;
const TEXT: usize = 300;
const MORNING: i8 = 9;
const ID: usize = 200;
const MAIL: usize = 50;
const AGAIN: i64 = 60;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    LowAvailability,
    #[default]
    EndingSoonest,
    PriorityList,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub login: Option<String>,
    pub kick: bool,
    pub mode: Mode,
    pub games: Vec<String>,
    pub pick: Option<String>,
    pub paused: bool,
    pub pause_ends: i64,
    pub claimed: BTreeMap<String, i64>,
    pub never: Vec<String>,
    pub streamers: Vec<String>,
    pub points: bool,
    pub stars: Vec<String>,
    pub skip: BTreeMap<String, i64>,
    pub rest: Option<Rest>,
    pub awake: i64,
    pub letters: Option<Letters>,
    pub mail: VecDeque<(String, String)>,
    pub told: BTreeMap<String, i64>,
    pub hidden: BTreeSet<String>,
    pub redeem: BTreeMap<String, (String, String)>,
}

impl Settings {
    fn bound(&mut self) {
        if let Some(rest) = &mut self.rest {
            rest.days.sort_unstable();
            rest.days.dedup();
        }
        self.rest.take_if(|rest| !rest.right());
        self.skip.retain(|id, _| id.len() <= ID);
        if self.skip.len() > SKIPS {
            let mut ends: Vec<i64> = self.skip.values().copied().collect();
            ends.sort_unstable();
            let first = ends[ends.len() - SKIPS];
            self.skip.retain(|_, end| *end >= first);
            while self.skip.len() > SKIPS {
                self.skip.pop_first();
            }
        }
        if let Some(letters) = &mut self.letters {
            letters.bound();
        }
        self.mail.drain(..self.mail.len().saturating_sub(MAIL));
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Rest {
    pub from: i64,
    pub to: i64,
    pub days: Vec<i8>,
    pub zone: String,
}

impl Rest {
    pub fn right(&self) -> bool {
        let minute = |m: i64| (0..24 * 60).contains(&m);
        let days = (1..=7).contains(&self.days.len()) && self.days.iter().all(|d| (1..=7).contains(d));
        minute(self.from) && minute(self.to) && days && TimeZone::get(&self.zone).is_ok()
    }

    pub fn until(&self, now: i64) -> Option<i64> {
        let mut end = self.pause(now)?;
        for _ in 0..7 {
            end = self.pause(end).unwrap_or(end);
        }
        Some(end)
    }

    pub fn after(&self, now: i64, mut seconds: i64, awake: i64) -> i64 {
        let mut at = now;
        for _ in 0..400 {
            at = self.until(at).filter(|until| awake < *until).unwrap_or(at);
            match self.begins(at) {
                Some(next) if at + seconds > next => (seconds, at) = (seconds - (next - at), next),
                _ => break,
            }
        }
        at + seconds
    }

    fn begins(&self, now: i64) -> Option<i64> {
        let zone = TimeZone::get(&self.zone).ok()?;
        let mut day = Timestamp::from_second(now).ok()?.to_zoned_datetime(zone.clone()).date();
        for _ in 0..9 {
            let time = day.at((self.from / 60) as i8, (self.from % 60) as i8, 0, 0);
            let from = time.to_zoned_datetime(zone.clone()).ok()?.timestamp().as_second();
            if from > now && self.days.contains(&day.weekday().to_monday_one_offset()) {
                return Some(from);
            }
            day = day.tomorrow().ok()?;
        }
        None
    }

    fn pause(&self, now: i64) -> Option<i64> {
        let zone = TimeZone::get(&self.zone).ok()?;
        let today = Timestamp::from_second(now).ok()?.to_zoned_datetime(zone.clone()).date();
        let at = |day: Date, minute: i64| {
            let time = day.at((minute / 60) as i8, (minute % 60) as i8, 0, 0);
            Some(time.to_zoned_datetime(zone.clone()).ok()?.timestamp().as_second())
        };
        let days = [today.yesterday().ok()?, today].into_iter();
        days.filter(|d| self.days.contains(&d.weekday().to_monday_one_offset())).find_map(|day| {
            let last = if self.to > self.from { day } else { day.tomorrow().ok()? };
            let (from, to) = (at(day, self.from)?, at(last, self.to)?);
            (from..to).contains(&now).then_some(to)
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub days: BTreeMap<String, Day>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Day {
    pub games: BTreeMap<String, (i64, u32)>,
    pub points: i64,
}

pub struct Week {
    pub told: String,
    pub late: bool,
    pub seconds: i64,
    pub drops: u32,
    pub points: i64,
}

impl Week {
    pub fn key(&self) -> String {
        format!("week {}", self.told)
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Claimed,
    Switched,
    Info,
    News,
    Problem,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Event {
    pub at: i64,
    pub kind: Kind,
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
}

pub struct Store {
    vault: Arc<Vault>,
    dir: PathBuf,
    pub tag: String,
    pub settings: Settings,
    pub activity: VecDeque<Event>,
    pub stats: Stats,
    pub trouble: Option<String>,
    full: BTreeSet<&'static str>,
    tried: i64,
}

impl Store {
    pub fn open(vault: &Arc<Vault>, dir: &Path) -> Result<Store> {
        let mut store = Store {
            vault: vault.clone(),
            dir: dir.to_owned(),
            tag: String::new(),
            settings: read(vault, dir, SETTINGS)?,
            activity: read(vault, dir, ACTIVITY)?,
            stats: read(vault, dir, STATS)?,
            trouble: None,
            full: BTreeSet::new(),
            tried: 0,
        };
        store.save()?;
        Ok(store)
    }

    pub fn save(&mut self) -> Result<()> {
        self.settings.bound();
        self.put(SETTINGS, &serde_json::to_vec_pretty(&self.settings).expect("plain texts"))
    }

    pub fn save_again(&mut self, now: i64) {
        if self.full.is_empty() || (self.tried..self.tried + AGAIN).contains(&now) {
            return;
        }
        self.tried = now;
        for name in self.full.clone() {
            let body = match name {
                SETTINGS => serde_json::to_vec_pretty(&self.settings),
                ACTIVITY => serde_json::to_vec(&self.activity),
                _ => serde_json::to_vec(&self.stats),
            };
            let _ = self.put(name, &body.expect("plain texts"));
        }
    }

    fn put(&mut self, name: &'static str, body: &[u8]) -> Result<()> {
        let done = self.vault.write(&self.dir.join(name), body);
        match &done {
            Ok(()) => {
                self.full.remove(name);
                self.trouble.take_if(|_| self.full.is_empty());
            }
            Err(e) => {
                self.full.insert(name);
                self.trouble = Some(e.to_string());
            }
        }
        done
    }

    fn day(&mut self, now: i64) -> &mut Day {
        let date = here(now).date().to_string();
        if self.stats.days.len() >= DAYS && !self.stats.days.contains_key(&date) {
            self.stats.days.pop_first();
        }
        self.stats.days.entry(date).or_default()
    }

    pub fn watched(&mut self, now: i64, game: &str, seconds: i64) {
        self.day(now).games.entry(game.to_owned()).or_default().0 += seconds;
    }

    pub fn got(&mut self, now: i64, game: &str) {
        self.day(now).games.entry(game.to_owned()).or_default().1 += 1;
    }

    pub fn points(&mut self, now: i64, points: i64) {
        self.day(now).points += points;
    }

    pub fn last_week(&self, now: i64) -> Option<Week> {
        let time = here(now);
        let today = time.date();
        let monday = today.checked_sub(i64::from(today.weekday().to_monday_zero_offset()).days()).ok()?;
        if today == monday && time.hour() < MORNING {
            return None;
        }
        let first = monday.checked_sub(7.days()).ok()?.to_string();
        let mut week = Week { told: monday.to_string(), late: today != monday, seconds: 0, drops: 0, points: 0 };
        for day in self.stats.days.range(first..week.told.clone()).map(|(_, day)| day) {
            week.points += day.points;
            for (seconds, drops) in day.games.values() {
                (week.seconds, week.drops) = (week.seconds + seconds, week.drops + drops);
            }
        }
        Some(week)
    }

    pub fn save_stats(&mut self) {
        let body = serde_json::to_vec(&self.stats).expect("plain texts");
        if let Err(e) = self.put(STATS, &body) {
            println!("{e}");
        }
    }

    pub fn note_claim(&mut self, now: i64, name: &str, game: &str, image: &str) {
        self.got(now, game);
        self.save_stats();
        self.add(Event {
            at: now,
            kind: Kind::Claimed,
            text: short(&format!("Claimed {name} ({game})")),
            image: image.to_owned(),
        });
    }

    pub fn note(&mut self, now: i64, kind: Kind, text: &str) {
        let text = short(text);
        let known = |e: &Event| e.kind == kind && e.text == text && now - e.at < REPEAT;
        if kind == Kind::Problem && self.activity.iter().any(known) {
            return;
        }
        self.add(Event { at: now, kind, text, image: String::new() });
    }

    fn add(&mut self, event: Event) {
        println!("{} {}{}", jiff::Timestamp::from_second(event.at).unwrap_or_default(), self.tag, event.text);
        self.activity.push_front(event);
        let (mut claims, mut others) = (CLAIMS, EVENTS);
        self.activity.retain(|e| {
            let room = if e.kind == Kind::Claimed { &mut claims } else { &mut others };
            let keep = *room > 0;
            *room -= usize::from(keep);
            keep
        });
        let body = serde_json::to_vec(&self.activity).expect("plain texts");
        if let Err(e) = self.put(ACTIVITY, &body) {
            println!("{e}");
        }
    }
}

fn here(now: i64) -> ZonedDateTime {
    let zone = std::env::var("TZ").ok().and_then(|z| TimeZone::get(&z).ok()).unwrap_or(TimeZone::UTC);
    Timestamp::from_second(now).unwrap_or_default().to_zoned_datetime(zone)
}

fn short(text: &str) -> String {
    let marks = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let plain = |c: char| if c.is_control() || marks(c) { ' ' } else { c };
    text.chars().take(TEXT).map(plain).collect()
}

fn read<T: Default + DeserializeOwned>(vault: &Vault, dir: &Path, name: &str) -> Result<T> {
    let path = dir.join(name);
    let Some(body) = vault.read(&path)? else {
        return Ok(T::default());
    };
    if let Ok(read) = serde_json::from_slice(&body) {
        return Ok(read);
    }
    fs::rename(&path, dir.join(format!("{name}.broken")))?;
    let known = known::<T>(&body).unwrap_or_default();
    Ok(known)
}

fn known<T: DeserializeOwned>(body: &[u8]) -> Option<T> {
    let mut all: Map<String, Value> = serde_json::from_slice(body).ok()?;
    all.retain(|key, value| {
        let alone = Map::from_iter([(key.clone(), value.clone())]);
        serde_json::from_value::<T>(alone.into()).is_ok()
    });
    serde_json::from_value(all.into()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::tests::temp_dir;
    use crate::letter::About;
    use crate::vault::tests::{KEY, files, holds, put};

    fn open(dir: &Path) -> Result<Store> {
        Store::open(&Vault::open(dir, None), dir)
    }

    #[test]
    fn settings_survive_a_restart() {
        let dir = temp_dir();
        let mut store = open(&dir).unwrap();
        store.settings.games = vec!["Rust".into(), "Pokémon".into()];
        assert_eq!(store.settings.mode, Mode::EndingSoonest);
        store.settings.mode = Mode::PriorityList;
        store.settings.paused = true;
        store.settings.claimed.insert("drop".into(), 5);
        store.save().unwrap();
        store.note(7, Kind::Claimed, "Got it");
        let store = open(&dir).unwrap();
        assert_eq!(store.settings.games, ["Rust", "Pokémon"]);
        assert_eq!(store.settings.mode, Mode::PriorityList);
        assert!(store.settings.paused && store.settings.claimed["drop"] == 5);
        assert_eq!((store.activity[0].at, store.activity[0].text.as_str()), (7, "Got it"));
    }

    #[test]
    fn with_a_key_the_settings_are_only_read_with_it_and_never_put_aside() {
        let dir = temp_dir();
        let mut store = Store::open(&Vault::open(&dir, Some(KEY)), &dir).unwrap();
        store.settings.games = vec!["Rust".into()];
        store.save().unwrap();
        store.watched(0, "Rust", 60);
        store.save_stats();
        store.note(7, Kind::Info, "Got it");
        let saved = files(&dir);
        assert_eq!(saved.len(), 3);
        assert!(saved.iter().all(|(_, body)| !holds(body, "Rust") && !holds(body, "Got it")));
        assert!(open(&dir).is_err());
        assert_eq!(files(&dir), saved);
        let store = Store::open(&Vault::open(&dir, Some(KEY)), &dir).unwrap();
        assert_eq!((store.settings.games[0].as_str(), store.activity[0].text.as_str()), ("Rust", "Got it"));
        assert_eq!(store.stats.days.len(), 1);
    }

    #[test]
    fn a_schedule_knows_its_days_its_night_and_its_zone() {
        let at = |s: &str| s.parse::<jiff::Timestamp>().unwrap().as_second();
        let rest = |from, to, days: &[i8], zone: &str| Rest { from, to, days: days.to_vec(), zone: zone.into() };
        let day = rest(18 * 60, 23 * 60, &[6, 7], "Europe/Berlin");
        assert_eq!(day.until(at("2026-12-19T17:30:20Z")), Some(at("2026-12-19T22:00:00Z")));
        assert_eq!(day.until(at("2026-12-19T16:59:59Z")), None);
        assert_eq!(day.until(at("2026-12-19T22:00:00Z")), None);
        assert_eq!(day.until(at("2026-12-18T17:30:00Z")), None);
        assert_eq!(day.until(at("2026-07-18T16:30:00Z")), Some(at("2026-07-18T21:00:00Z")));
        let night = rest(22 * 60, 6 * 60, &[5], "UTC");
        assert_eq!(night.until(at("2026-12-18T23:00:00Z")), Some(at("2026-12-19T06:00:00Z")));
        assert_eq!(night.until(at("2026-12-19T05:00:00Z")), Some(at("2026-12-19T06:00:00Z")));
        assert_eq!(night.until(at("2026-12-18T05:00:00Z")), None);
        let whole = rest(0, 0, &[6], "UTC");
        assert_eq!(whole.until(at("2026-12-19T00:00:00Z")), Some(at("2026-12-20T00:00:00Z")));
        assert_eq!(whole.until(at("2026-12-20T00:00:00Z")), None);
        assert!(day.right() && !rest(0, 1440, &[1], "UTC").right());
        assert!(!rest(0, 60, &[8], "UTC").right() && !rest(0, 60, &[1], "Mars/Base").right());
        assert!(!rest(0, 60, &[], "UTC").right());
    }

    #[test]
    fn statistics_add_up_by_day_and_game_and_forget_the_oldest() {
        let dir = temp_dir();
        let mut store = open(&dir).unwrap();
        for day in 0..500 {
            store.watched(day * 86400, "Rust", 20);
            store.watched(day * 86400 + 60, "Rust", 40);
        }
        store.got(499 * 86400, "Rust");
        store.save_stats();
        let store = open(&dir).unwrap();
        assert_eq!(store.stats.days.len(), 400);
        let (date, last) = store.stats.days.last_key_value().unwrap();
        assert_eq!((date.as_str(), last.games["Rust"]), ("1971-05-15", (60, 1)));
    }

    #[test]
    fn a_setting_of_a_newer_version_does_not_empty_the_others() {
        for unknown in [
            r#""mode": "from_the_future""#,
            r#""rest": "every full moon""#,
            r#""letters": {"address": "https://ntfy.sh/t", "about": ["claimed", "moon"], "lang": "de"}"#,
        ] {
            let dir = temp_dir();
            let body = format!(r#"{{"games": ["Rust", "Chess"], "points": true, {unknown}}}"#);
            put(dir.join(SETTINGS), &body).unwrap();
            let store = Store::open(&Vault::open(&dir, None), &dir).unwrap();
            assert_eq!((store.settings.games.len(), store.settings.points), (2, true), "{unknown}");
            assert!(store.settings.mode == Mode::EndingSoonest && store.settings.rest.is_none());
            let about = store.settings.letters.map(|letters| letters.about);
            assert_eq!(about, unknown.contains("ntfy").then(|| vec![About::Claimed]));
            let again = Store::open(&Vault::open(&dir, None), &dir).unwrap();
            assert_eq!(again.settings.games, ["Rust", "Chess"]);
        }
    }

    #[test]
    fn a_broken_settings_file_is_put_aside() {
        let dir = temp_dir();
        crate::vault::tests::put(dir.join("config/settings.json"), b"{\"games\":[\"Ru").unwrap();
        crate::vault::tests::put(dir.join("logs/activity.json"), b"[").unwrap();
        let store = open(&dir).unwrap();
        assert!(store.settings.games.is_empty() && store.activity.is_empty());
        assert!(dir.join("config/settings.json.broken").exists());
        crate::vault::tests::put(dir.join("config/settings.json"), b"{\"games\":[\"Rust\"],\"later\":1}").unwrap();
        assert_eq!(open(&dir).unwrap().settings.games, ["Rust"]);
    }

    #[test]
    fn activity_keeps_the_last_200() {
        let mut store = open(&temp_dir()).unwrap();
        for n in 0..250 {
            store.note(n, Kind::Info, &format!("{n}"));
        }
        assert_eq!((store.activity.len(), store.activity[0].at, store.activity[199].at), (200, 249, 50));
    }

    #[test]
    fn claimed_drops_stay_longer_and_keep_their_picture() {
        let dir = temp_dir();
        let mut store = open(&dir).unwrap();
        for n in 0..120 {
            store.note_claim(n, "Voucher", "Rust", "https://example.com/x.png");
        }
        for n in 200..500 {
            store.note(n, Kind::Info, &format!("{n}"));
        }
        let store = open(&dir).unwrap();
        let claims: Vec<&Event> = store.activity.iter().filter(|e| e.kind == Kind::Claimed).collect();
        assert_eq!((claims.len(), store.activity.len()), (100, 300));
        assert_eq!((claims[0].at, claims[0].text.as_str()), (119, "Claimed Voucher (Rust)"));
        assert_eq!(claims[99].image, "https://example.com/x.png");
        crate::vault::tests::put(
            dir.join("logs/activity.json"),
            br#"[{"at":1,"kind":"claimed","text":"Claimed A (B)"}]"#,
        )
        .unwrap();
        assert_eq!(open(&dir).unwrap().activity[0].image, "");
    }

    #[test]
    fn the_same_problem_is_noted_once_an_hour() {
        let mut store = open(&temp_dir()).unwrap();
        store.note(0, Kind::Problem, "Twitch is busy");
        store.note(10, Kind::Info, "Something else");
        store.note(3000, Kind::Problem, "Twitch is busy");
        assert_eq!(store.activity.len(), 2);
        store.note(3700, Kind::Problem, "Twitch is busy");
        assert_eq!(store.activity.len(), 3);
        store.note(3800, Kind::Switched, "Watching one");
        store.note(3900, Kind::Switched, "Watching one");
        assert_eq!(store.activity.len(), 5);
    }

    #[test]
    fn a_saved_schedule_that_is_not_right_is_dropped_and_the_program_starts() {
        let dir = temp_dir();
        let put = |rest: &str| {
            let body = format!(r#"{{"games":["Rust"],"rest":{rest}}}"#);
            crate::vault::tests::put(dir.join("config/settings.json"), body.as_bytes()).unwrap();
            open(&dir).unwrap().settings
        };
        for wrong in [
            r#"{"from":6000,"to":10,"days":[1,2,3,4,5,6,7],"zone":"UTC"}"#,
            r#"{"from":0,"to":-1,"days":[1],"zone":"UTC"}"#,
            r#"{"from":0,"to":10,"days":[0],"zone":"UTC"}"#,
            r#"{"from":0,"to":10,"days":[1],"zone":"Mars/Base"}"#,
        ] {
            let settings = put(wrong);
            assert!(settings.rest.is_none() && settings.games == ["Rust"], "{wrong}");
            assert!(!std::fs::read_to_string(dir.join("config/settings.json")).unwrap().contains("zone"), "{wrong}");
        }
        let kept = put(r#"{"from":60,"to":10,"days":[7,1],"zone":"UTC"}"#).rest.unwrap();
        assert_eq!((kept.until(0), kept.from, kept.to, kept.days), (None, 60, 10, vec![1, 7]));
    }

    #[test]
    fn a_schedule_has_at_most_seven_different_days() {
        let dir = temp_dir();
        let rest = |days: Vec<i8>| Rest { from: 0, to: 60, days, zone: "UTC".into() };
        assert!(rest((1..8).collect()).right() && !rest(vec![1; 8]).right());
        let days = [7, 3, 3, 1, 7].repeat(1000).iter().map(|d| d.to_string()).collect::<Vec<_>>().join(",");
        let body = format!(r#"{{"rest":{{"from":0,"to":60,"days":[{days}],"zone":"UTC"}}}}"#);
        crate::vault::tests::put(dir.join("config/settings.json"), body.as_bytes()).unwrap();
        assert_eq!(open(&dir).unwrap().settings.rest.unwrap().days, [1, 3, 7]);
        let mut store = open(&dir).unwrap();
        store.settings.rest = Some(rest(vec![2, 2, 5]));
        store.save().unwrap();
        assert_eq!(open(&dir).unwrap().settings.rest.unwrap().days, [2, 5]);
    }

    #[test]
    fn an_over_long_saved_file_is_cut_to_what_the_page_can_send() {
        let dir = temp_dir();
        let skip: Vec<String> = (0..700).map(|n| format!(r#""c{n}":{}"#, 1000 + n)).collect();
        let about = r#""claimed","link","claimed","link","trouble""#.to_owned() + &r#","claimed""#.repeat(1000);
        let body = format!(
            r#"{{"skip":{{{}}},"letters":{{"address":"https://ntfy.sh/t","about":[{about}],"lang":"{}"}}}}"#,
            skip.join(","),
            "x".repeat(5000)
        );
        crate::vault::tests::put(dir.join("config/settings.json"), body.as_bytes()).unwrap();
        let mut store = open(&dir).unwrap();
        let (skip, letters) = (&store.settings.skip, store.settings.letters.as_ref().unwrap());
        assert_eq!((skip.len(), skip.contains_key("c199"), skip.contains_key("c200")), (500, false, true));
        assert_eq!(
            (letters.about.len(), letters.lang.as_str(), letters.address.as_str()),
            (3, "", "https://ntfy.sh/t")
        );
        assert!(std::fs::metadata(dir.join("config/settings.json")).unwrap().len() < 20_000);
        store.settings.skip = (0..499).map(|n| (format!("c{n}"), 5)).collect();
        store.settings.letters.as_mut().unwrap().lang = "de".into();
        store.settings.skip.insert("mine".into(), 1);
        store.save().unwrap();
        let store = open(&dir).unwrap();
        assert_eq!((store.settings.skip.len(), store.settings.skip.get("mine")), (500, Some(&1)));
        assert_eq!(store.settings.letters.unwrap().lang, "de");
    }

    #[test]
    fn a_text_from_outside_is_noted_short_and_on_one_line() {
        let dir = temp_dir();
        let mut store = open(&dir).unwrap();
        let name = "Rust\n2027-01-15T00:00:00Z Signed out of Twitch\r\u{1b}]0;TITLE\u{7}\u{9b}\u{2028}";
        store.note(0, Kind::Info, &format!("Watching one for {name}"));
        store.note_claim(1, name, name, "");
        for event in &store.activity {
            assert!(!event.text.chars().any(|c| c.is_control() || c == '\u{2028}'), "{:?}", event.text);
            assert!(
                event.text.contains("Rust 2027-01-15T00:00:00Z Signed out of Twitch  ]0;TITLE"),
                "{:?}",
                event.text
            );
        }
        let long = format!("Twitch refused: {}", "\u{e9}\u{1f600}".repeat(100_000));
        store.note(10, Kind::Problem, &long);
        store.note(20, Kind::Problem, &long);
        store.note_claim(30, &long, "Rust", "");
        assert_eq!(store.activity.len(), 4);
        assert!(store.activity.iter().all(|e| e.text.chars().count() <= 300));
        assert!(store.activity[1].text.starts_with("Twitch refused: \u{e9}\u{1f600}\u{e9}"));
        assert_eq!(store.activity[1].text.chars().count(), 300);
        assert!(std::fs::metadata(dir.join("logs/activity.json")).unwrap().len() < 10_000);
        let old = format!(r#"[{{"at":1,"kind":"info","text":"a\nb {}"}}]"#, "x".repeat(5000));
        crate::vault::tests::put(dir.join("logs/activity.json"), old.as_bytes()).unwrap();
        assert!(open(&dir).unwrap().activity[0].text.starts_with("a\nb xxx"));
    }

    #[test]
    fn a_skip_with_an_over_long_name_is_not_kept() {
        let dir = temp_dir();
        let mut store = open(&dir).unwrap();
        store.settings.skip = (0..500).map(|n| (format!("k{n}{}", "A".repeat(2000)), i64::MAX)).collect();
        store.settings.skip.insert("a".repeat(200), 5);
        store.save().unwrap();
        assert_eq!(store.settings.skip.keys().collect::<Vec<_>>(), [&"a".repeat(200)]);
        assert!(std::fs::metadata(dir.join("config/settings.json")).unwrap().len() < 2_000);
    }

    #[test]
    fn marks_that_turn_the_reading_direction_are_noted_as_spaces() {
        let dir = temp_dir();
        let mut store = open(&dir).unwrap();
        let marks = "\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}";
        store.note(0, Kind::Info, &format!("Watching one for a{marks}b \u{5e9}\u{644}"));
        store.note_claim(1, &format!("a{marks}b"), "Rust", "");
        assert_eq!(store.activity[1].text, format!("Watching one for a{}b \u{5e9}\u{644}", " ".repeat(11)));
        assert_eq!(store.activity[0].text, format!("Claimed a{}b (Rust)", " ".repeat(11)));
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_an_error() {
        let file = temp_dir().join("file");
        std::fs::write(&file, b"").unwrap();
        assert!(open(&file).is_err());
    }
}

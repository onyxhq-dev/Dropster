use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::account::write_file;
use crate::error::Result;

const SETTINGS: &str = "settings.json";
const ACTIVITY: &str = "activity.json";
const EVENTS: usize = 200;
const CLAIMS: usize = 100;
const REPEAT: i64 = 60 * 60;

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
    pub mode: Mode,
    pub games: Vec<String>,
    pub pick: Option<String>,
    pub paused: bool,
    pub claimed: BTreeMap<String, i64>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Claimed,
    Switched,
    Info,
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
    dir: PathBuf,
    pub tag: String,
    pub settings: Settings,
    pub activity: VecDeque<Event>,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Store> {
        let store = Store {
            dir: dir.to_owned(),
            tag: String::new(),
            settings: read(dir, SETTINGS)?,
            activity: read(dir, ACTIVITY)?,
        };
        store.save()?;
        Ok(store)
    }

    pub fn save(&self) -> Result<()> {
        write_file(&self.dir.join(SETTINGS), &serde_json::to_vec_pretty(&self.settings).expect("plain texts"))
    }

    pub fn note_claim(&mut self, now: i64, name: &str, game: &str, image: &str) {
        self.add(Event {
            at: now,
            kind: Kind::Claimed,
            text: format!("Claimed {name} ({game})"),
            image: image.to_owned(),
        });
    }

    pub fn note(&mut self, now: i64, kind: Kind, text: &str) {
        let known = |e: &Event| e.kind == kind && e.text == text && now - e.at < REPEAT;
        if kind == Kind::Problem && self.activity.iter().any(known) {
            return;
        }
        self.add(Event { at: now, kind, text: text.to_owned(), image: String::new() });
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
        if let Err(e) = write_file(&self.dir.join(ACTIVITY), &body) {
            println!("{e}");
        }
    }
}

fn read<T: Default + DeserializeOwned>(dir: &Path, name: &str) -> Result<T> {
    let path = dir.join(name);
    let body = match fs::read(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        body => body?,
    };
    if let Ok(read) = serde_json::from_slice(&body) {
        return Ok(read);
    }
    fs::rename(&path, dir.join(format!("{name}.broken")))?;
    Ok(T::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::tests::temp_dir;

    #[test]
    fn settings_survive_a_restart() {
        let dir = temp_dir();
        let mut store = Store::open(&dir).unwrap();
        store.settings.games = vec!["Rust".into(), "Pokémon".into()];
        assert_eq!(store.settings.mode, Mode::EndingSoonest);
        store.settings.mode = Mode::PriorityList;
        store.settings.paused = true;
        store.settings.claimed.insert("drop".into(), 5);
        store.save().unwrap();
        store.note(7, Kind::Claimed, "Got it");
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.settings.games, ["Rust", "Pokémon"]);
        assert_eq!(store.settings.mode, Mode::PriorityList);
        assert!(store.settings.paused && store.settings.claimed["drop"] == 5);
        assert_eq!((store.activity[0].at, store.activity[0].text.as_str()), (7, "Got it"));
    }

    #[test]
    fn a_broken_settings_file_is_put_aside() {
        let dir = temp_dir();
        std::fs::write(dir.join("settings.json"), b"{\"games\":[\"Ru").unwrap();
        std::fs::write(dir.join("activity.json"), b"[").unwrap();
        let store = Store::open(&dir).unwrap();
        assert!(store.settings.games.is_empty() && store.activity.is_empty());
        assert!(dir.join("settings.json.broken").exists());
        std::fs::write(dir.join("settings.json"), b"{\"games\":[\"Rust\"],\"later\":1}").unwrap();
        assert_eq!(Store::open(&dir).unwrap().settings.games, ["Rust"]);
    }

    #[test]
    fn activity_keeps_the_last_200() {
        let mut store = Store::open(&temp_dir()).unwrap();
        for n in 0..250 {
            store.note(n, Kind::Info, &format!("{n}"));
        }
        assert_eq!((store.activity.len(), store.activity[0].at, store.activity[199].at), (200, 249, 50));
    }

    #[test]
    fn claimed_drops_stay_longer_and_keep_their_picture() {
        let dir = temp_dir();
        let mut store = Store::open(&dir).unwrap();
        for n in 0..120 {
            store.note_claim(n, "Voucher", "Rust", "https://example.com/x.png");
        }
        for n in 200..500 {
            store.note(n, Kind::Info, &format!("{n}"));
        }
        let store = Store::open(&dir).unwrap();
        let claims: Vec<&Event> = store.activity.iter().filter(|e| e.kind == Kind::Claimed).collect();
        assert_eq!((claims.len(), store.activity.len()), (100, 300));
        assert_eq!((claims[0].at, claims[0].text.as_str()), (119, "Claimed Voucher (Rust)"));
        assert_eq!(claims[99].image, "https://example.com/x.png");
        std::fs::write(dir.join("activity.json"), br#"[{"at":1,"kind":"claimed","text":"Claimed A (B)"}]"#).unwrap();
        assert_eq!(Store::open(&dir).unwrap().activity[0].image, "");
    }

    #[test]
    fn the_same_problem_is_noted_once_an_hour() {
        let mut store = Store::open(&temp_dir()).unwrap();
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
    fn a_folder_that_cannot_be_written_is_an_error() {
        let file = temp_dir().join("file");
        std::fs::write(&file, b"").unwrap();
        assert!(Store::open(&file).is_err());
    }
}

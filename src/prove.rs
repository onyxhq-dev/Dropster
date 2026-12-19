//! The proof: watch one campaign until Twitch has counted time and a drop was claimed.
//! Thrown away once the real miner exists.

use std::cmp::Reverse;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio::time::{MissedTickBehavior, interval, sleep};

use crate::account::{check, write_file};
use crate::campaign::{Campaign, Channel, Inventory, claimable, merge, moved, now, pick};
use crate::error::{Error, Result};
use crate::progress::{Step, Tracker};
use crate::twitch::{Twitch, campaigns};
use crate::watch::{Poll, Watch};

const POLL: Duration = Duration::from_secs(20);
/// Twitch's counter is read with every third poll.
const POLLS_PER_MINUTE: u32 = 3;
const INVENTORY_EVERY: i64 = 600;
const TRIES: u32 = 3;

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Proven,
    NotCounted,
}

enum Outcome {
    Proven,
    Stalled,
    Left,
}

struct Run<'a> {
    twitch: &'a Twitch,
    folder: PathBuf,
    campaign: &'a Campaign,
    inventory: Inventory,
    next_inventory: i64,
    polls: u32,
    counted: u32,
    stalls: u32,
}

pub async fn run(twitch: &Twitch, dir: &Path, game: &str, channel: Option<&str>) -> Result<Verdict> {
    check(&twitch.http, &twitch.account.access_token).await?;
    let folder = dir.join("proof");
    let (raw, inventory) = twitch.inventory().await?;
    save(&folder, "inventory-start.json", &raw)?;
    let all = merge(campaigns(&twitch.http, dir).await?, &inventory);
    let campaign = pick(&all, game, now()).map_err(Error::User)?;

    let mut run = Run { twitch, folder, campaign, inventory, next_inventory: 0, polls: 0, counted: 0, stalls: 0 };
    run.say(&format!("{}: {}, game account linked: {:?}", campaign.game.name, campaign.name, campaign.linked));
    for d in &campaign.drops {
        let state = if d.claimed { "claimed" } else { "" };
        run.say(&format!("  {:>4}/{} min  {}  {state}", d.minutes, d.required, d.name));
    }
    loop {
        match run.round(channel).await {
            Ok(Some(verdict)) => return Ok(verdict),
            Ok(None) => run.say("No channel to watch, asking again in a minute"),
            Err(e) if e.retryable() => run.say(&format!("{e}, trying again in a minute")),
            Err(e) => return Err(e),
        }
        sleep(Duration::from_secs(60)).await;
    }
}

/// Channels that can earn the campaign, most viewers first.
pub fn candidates(campaign: &Campaign, directory: Vec<Channel>) -> Vec<Channel> {
    let mut all = directory;
    for known in &campaign.live {
        if !all.iter().any(|c| c.login == known.login) {
            all.push(known.clone());
        }
    }
    all.retain(|c| campaign.allowed.is_empty() || campaign.allowed.contains(&c.login));
    all.sort_by_key(|c| Reverse(c.viewers));
    all
}

fn save(folder: &Path, name: &str, inventory: &Value) -> Result<()> {
    write_file(&folder.join(name), &serde_json::to_vec_pretty(inventory).expect("plain JSON"))
}

impl Run<'_> {
    fn say(&self, text: &str) {
        let time = jiff::Timestamp::from_second(now()).unwrap_or_default();
        let line = format!("{time} {text}");
        println!("{line}");
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.folder.join("log.txt"));
        let _ = log.and_then(|mut f| writeln!(f, "{line}"));
    }

    /// Goes through the channels once. `None` when none of them is left.
    async fn round(&mut self, channel: Option<&str>) -> Result<Option<Verdict>> {
        let logins: Vec<String> = match channel {
            Some(login) => vec![login.to_lowercase()],
            None => {
                let directory = self.twitch.channels(&self.campaign.game.slug).await?;
                candidates(self.campaign, directory).into_iter().map(|c| c.login).collect()
            }
        };
        for login in logins {
            match self.twitch.live_game(&login).await? {
                Some((id, game)) if game == self.campaign.game.id => match self.watch(&login, &id).await? {
                    Outcome::Proven => return Ok(Some(Verdict::Proven)),
                    Outcome::Left => {}
                    Outcome::Stalled => {
                        self.stalls += 1;
                        if self.stalls == TRIES {
                            self.say("NOT COUNTED: three tries, 10 minutes each, no progress");
                            return Ok(Some(Verdict::NotCounted));
                        }
                    }
                },
                _ => {}
            }
        }
        Ok(None)
    }

    async fn watch(&mut self, login: &str, id: &str) -> Result<Outcome> {
        self.say(&format!("Watching {login}"));
        let mut stream = Watch::new(login);
        let mut tracker = Tracker::new();
        let mut segments = 0;
        let mut ticks = interval(POLL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        for n in 0u32.. {
            ticks.tick().await;
            let polled = stream.poll(self.twitch).await;
            tracker.polled(now(), polled.is_ok());
            match polled {
                Ok(Poll::Watched(asked)) => {
                    segments += asked;
                    self.polls += 1;
                }
                Ok(Poll::Ended) => {
                    self.say(&format!("{login} went offline"));
                    return Ok(Outcome::Left);
                }
                Err(Error::Login) => return Err(Error::Login),
                Err(e @ (Error::Net(_) | Error::Busy)) => {
                    self.say(&format!("{e}, trying again"));
                    continue;
                }
                Err(e) => {
                    self.say(&format!("{e}, leaving {login}"));
                    return Ok(Outcome::Left);
                }
            }
            if n % POLLS_PER_MINUTE != 0 {
                continue;
            }
            let session = match self.twitch.session(id).await {
                Ok(session) => session,
                Err(Error::Login) => return Err(Error::Login),
                Err(e) => {
                    self.say(&format!("{e}, no counter this minute"));
                    None
                }
            };
            let step = tracker.see(session.as_ref());
            let counter = session.map_or("no counter from Twitch".to_owned(), |s| {
                let name = self.campaign.drops.iter().find(|d| d.id == s.drop_id).map(|d| d.name.as_str());
                format!("{}/{} min  {}", s.minutes, s.required, name.unwrap_or("a drop of another campaign"))
            });
            self.say(&format!("{counter}  watching {login}  ({segments} segments asked for)"));
            match step {
                Step::First => self.say("Starting point, nothing proven yet"),
                Step::Gained(minutes) => {
                    self.counted += minutes;
                    self.say(&format!("Twitch counted {minutes} min"));
                }
                Step::Same | Step::Full | Step::Stalled => {}
            }
            if matches!(step, Step::First | Step::Full | Step::Stalled) || now() >= self.next_inventory {
                let (gained, proven) = self.look().await?;
                if proven {
                    return Ok(Outcome::Proven);
                }
                if step == Step::Stalled {
                    if gained == 0 {
                        self.say(&format!("10 minutes without progress on {login}"));
                        return Ok(Outcome::Stalled);
                    }
                    // The counter is silent, but the inventory says that time was counted.
                    self.counted += gained;
                    tracker = Tracker::new();
                }
            }
        }
        unreachable!("the loop has no end")
    }

    /// Reads the inventory and claims what is full. Returns the minutes the campaign gained, and
    /// whether a drop was claimed for which Twitch counted our time.
    async fn look(&mut self) -> Result<(u32, bool)> {
        self.next_inventory = now() + INVENTORY_EVERY;
        let inventory = match self.twitch.inventory().await {
            Ok((_, inventory)) => inventory,
            Err(Error::Login) => return Err(Error::Login),
            Err(e) => {
                self.say(&format!("{e}, no inventory this time"));
                return Ok((0, false));
            }
        };
        let mut gained = 0;
        for (name, minutes) in moved(&self.inventory, &inventory) {
            if name == self.campaign.name {
                gained = minutes;
                self.say(&format!("Inventory: {name} +{minutes} min"));
            } else {
                self.say(&format!("Also moved: {name} +{minutes} min"));
            }
        }
        self.inventory = inventory;
        for (claim_id, name) in claimable(&self.inventory, &self.campaign.id) {
            match self.twitch.claim(&claim_id).await {
                Ok(true) if self.counted + gained > 0 => {
                    if let Ok((raw, _)) = self.twitch.inventory().await {
                        save(&self.folder, "inventory-end.json", &raw)?;
                    }
                    let (counted, watched) = (self.counted, self.polls / POLLS_PER_MINUTE);
                    self.say(&format!(
                        "PROVEN: claimed {name}. Twitch counted at least {counted} of {watched} watched minutes."
                    ));
                    return Ok((gained, true));
                }
                Ok(true) => self.say(&format!("Claimed {name}, it was already full before. Going on")),
                Ok(false) => self.say(&format!("Twitch refused to hand out {name}, trying again later")),
                Err(Error::Login) => return Err(Error::Login),
                Err(e) => self.say(&format!("{e}, claiming {name} again later")),
            }
        }
        Ok((gained, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::campaign::{
        parse_list,
        tests::{LIST, named},
    };

    #[test]
    fn only_allowed_channels_most_viewers_first() {
        let l = parse_list(LIST).unwrap();
        let ch = |login: &str, viewers| Channel { id: login.into(), login: login.into(), viewers };
        let mut m = named(&l, "MCS Madden Bowl Tiebreaks").clone();
        m.live = vec![ch("dez805", 10)];
        let got = candidates(&m, vec![ch("stranger", 900), ch("henry_773", 50), ch("dez805", 12)]);
        assert_eq!(got.iter().map(|c| c.login.as_str()).collect::<Vec<_>>(), ["henry_773", "dez805"]);
    }
}

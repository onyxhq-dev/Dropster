use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::campaign::{
    CLAIM_TIME, Campaign, Game, Inventory, LONGEST_ID, LONGEST_NAME, MOST_DROPS, MOST_LISTED, MOST_MINUTES, Reward,
    TimedDrop, Worn, label, picture, seconds, site,
};
use crate::error::{Error, Result};

pub const UNKNOWN: i64 = i64::MAX;
const ROOM: usize = 8 << 20;
const REWARD: usize = 100;
const MOST_GATHERED: usize = 500_000;
const MOST_TIMES: u32 = 1000;
const MOST_HOURS: u32 = 366 * 24;

#[derive(Deserialize)]
struct RawEvents<'a> {
    #[serde(borrow)]
    campaigns: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEvent {
    id: String,
    name: String,
    start_at: String,
    end_at: String,
    game: Option<RawPlace>,
    image_url: Option<String>,
    external_url: Option<String>,
    rewards: Vec<RawPrize>,
    groups: Vec<RawGroup>,
}

#[derive(Deserialize)]
struct RawPlace {
    id: String,
    name: String,
    slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawGroup {
    id: String,
    categories: Option<Vec<RawPlace>>,
    repeat: Option<RawRepeat>,
    reward_ids: Vec<String>,
    requirement: RawNeeds,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRepeat {
    every_hours: Option<u32>,
    times: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPrize {
    id: String,
    name: String,
    thumbnail_url: Option<String>,
    redemption_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawNeeds {
    required_minutes: Option<u32>,
    required_subs: Option<u32>,
    required_turbo_subs: Option<u32>,
    required_events: Option<u32>,
}

#[derive(Deserialize)]
struct RawBadges<'a> {
    #[serde(borrow)]
    badges: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBadge {
    set_id: String,
    version_id: String,
    title: String,
    requirement: Option<RawRequirement>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRequirement {
    campaign_id: Option<String>,
    watch_time_only: Option<bool>,
    required_minutes: Option<u32>,
    required_subs: Option<u32>,
    evolves_from: Option<RawBadgeId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBadgeId {
    set_id: String,
    version_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawStanding {
    status: Option<String>,
    current_minutes_watched: Option<u32>,
    grant_count: Option<u32>,
    next_eligible_at: Option<String>,
    current_window: Option<RawWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawWindow {
    expires_at: Option<String>,
}

impl RawPlace {
    fn read(self) -> Game {
        let slug = Some(self.slug).filter(|slug| slug.len() <= LONGEST_NAME).unwrap_or_default();
        Game { id: self.id, name: label(&self.name), slug, cover: String::new() }
    }
}

type Shelf<'a> = Vec<(usize, &'a RawBadge)>;

struct Badges<'a> {
    keyed: HashMap<String, &'a RawBadge>,
    titled: HashMap<&'a str, HashMap<String, Shelf<'a>>>,
    timed: HashMap<&'a str, HashMap<u32, Shelf<'a>>>,
    room: Cell<usize>,
    work: Cell<usize>,
}

impl<'a> Badges<'a> {
    fn new(all: &'a [RawBadge]) -> Badges<'a> {
        let (mut keyed, mut titled, mut timed) = (HashMap::new(), HashMap::new(), HashMap::new());
        for (n, badge) in all.iter().enumerate() {
            keyed.entry(badge.key()).or_insert(badge);
            let Some((event, needs)) = badge.requirement.as_ref().and_then(|r| Some((r.campaign_id.as_deref()?, r)))
            else {
                continue;
            };
            let named: &mut HashMap<String, Shelf> = titled.entry(event).or_default();
            named.entry(badge.title.to_lowercase()).or_default().push((n, badge));
            let opened = needs.watch_time_only == Some(true) || needs.required_subs.unwrap_or(0) > 0;
            if let Some(minutes) = needs.required_minutes.filter(|_| opened) {
                let long: &mut HashMap<u32, Shelf> = timed.entry(event).or_default();
                long.entry(minutes).or_default().push((n, badge));
            }
        }
        Badges { keyed, titled, timed, room: Cell::new(ROOM), work: Cell::new(MOST_GATHERED) }
    }

    fn gather(&self, found: Vec<&Shelf<'a>>) -> Option<Vec<&'a RawBadge>> {
        let count: usize = found.iter().map(|shelf| shelf.len()).sum();
        if count * REWARD > self.room.get() {
            return None;
        }
        self.work.set(self.work.get().checked_sub(count)?);
        let mut all: Shelf = found.into_iter().flatten().copied().collect();
        all.sort_by_key(|(n, _)| *n);
        Some(all.into_iter().map(|(_, badge)| badge).collect())
    }
}

impl RawBadge {
    fn key(&self) -> String {
        format!("{}/{}", self.set_id, self.version_id)
    }
}

impl RawEvent {
    fn read(mut self, badges: &Badges) -> Option<Campaign> {
        let (starts_at, ends_at) = (seconds(&self.start_at)?, seconds(&self.end_at)?);
        if self.groups.len() > MOST_DROPS || self.id.len() > LONGEST_ID {
            return None;
        }
        let cover = picture(self.image_url);
        let other = site(self.external_url.as_deref());
        for prize in &mut self.rewards {
            prize.redemption_url = site(prize.redemption_url.as_deref()).or_else(|| other.clone());
            prize.name = label(&prize.name);
        }
        let mut prizes: HashMap<&str, &RawPrize> = HashMap::new();
        for prize in &self.rewards {
            prizes.entry(&prize.id).or_insert(prize);
        }
        let name = label(&self.name);
        let game = match self.game {
            Some(game) => Game { cover, ..game.read() },
            None => Game { id: self.name.clone(), name: name.clone(), slug: String::new(), cover },
        };
        if game.id.len() > LONGEST_ID {
            return None;
        }
        let mut places: Vec<Game> = Vec::new();
        let mut seen = HashSet::new();
        let mut drops = Vec::new();
        let named: HashSet<String> = self.rewards.iter().map(|r| r.name.to_lowercase()).collect();
        for mut group in self.groups {
            for place in group.categories.take().unwrap_or_default() {
                if place.id.len() > LONGEST_ID {
                    return None;
                }
                if seen.insert(place.id.clone()) {
                    places.push(place.read());
                }
            }
            drops.push(group.read(&self.id, starts_at, ends_at, badges, &prizes, &named)?);
        }
        Some(Campaign {
            id: self.id,
            name,
            game,
            starts_at,
            ends_at,
            linked: None,
            link_url: None,
            allowed: Vec::new(),
            live: Vec::new(),
            drops,
            event: true,
            places,
            skip: false,
        })
    }
}

impl RawGroup {
    fn read(
        self,
        event: &str,
        starts_at: i64,
        ends_at: i64,
        badges: &Badges,
        prizes: &HashMap<&str, &RawPrize>,
        named: &HashSet<String>,
    ) -> Option<TimedDrop> {
        if self.id.len() > LONGEST_ID {
            return None;
        }
        let prizes: Vec<&RawPrize> = self.reward_ids.iter().filter_map(|id| prizes.get(id.as_str()).copied()).collect();
        let image = picture(prizes.iter().find_map(|r| r.thumbnail_url.clone()));
        let link = |r: &RawPrize| r.redemption_url.as_ref().map_or(0, String::len);
        let size = |r: &&RawPrize| REWARD + image.len() + r.id.len() + r.name.len() + link(r);
        badges.room.set(badges.room.get().checked_sub(prizes.iter().map(size).sum())?);
        let needs = self.requirement;
        let required = needs.required_minutes.unwrap_or(0);
        let paid = [needs.required_subs, needs.required_turbo_subs, needs.required_events];
        let only_watching = |b: &RawBadge| b.requirement.as_ref().is_some_and(|r| r.watch_time_only == Some(true));
        let called: HashSet<String> = prizes.iter().map(|r| r.name.to_lowercase()).collect();
        let titled = badges.titled.get(event);
        let mut inside = badges.gather(called.iter().filter_map(|name| titled?.get(name)).collect())?;
        let mut needs_sub = paid.into_iter().flatten().any(|n| n > 0) || inside.iter().any(|b| !only_watching(b));
        let mut ball = None;
        if inside.is_empty() && required > 0 && !needs_sub {
            let takes = badges.timed.get(event).and_then(|timed| timed.get(&required));
            inside = badges.gather(takes.into_iter().collect())?;
            inside.retain(|b| !named.contains(&label(&b.title).to_lowercase()));
            if inside.iter().any(|b| only_watching(b)) {
                inside.retain(|b| only_watching(b));
            } else if !inside.is_empty() {
                (needs_sub, ball) = (true, prizes.first().map(|r| r.id.clone()));
            }
        }
        let size = |b: &&RawBadge| REWARD + image.len() + b.set_id.len() + b.version_id.len() + b.title.len();
        badges.room.set(badges.room.get().checked_sub(inside.iter().map(size).sum())?);
        let before = match inside[..] {
            [badge] => badge.requirement.as_ref().and_then(|r| r.evolves_from.as_ref()),
            _ => None,
        };
        let wear = before.map(|b| {
            let key = format!("{}/{}", b.set_id, b.version_id);
            let name = label(badges.keyed.get(&key).map_or(&b.set_id, |b| &b.title));
            Worn { key, name, on: false, yours: false }
        });
        let names: Vec<&str> = prizes.iter().map(|r| r.name.as_str()).collect();
        let name = label(&names.join(", "));
        let reward = |id: String, name: &str, badge: bool, link: &Option<String>| Reward {
            id,
            name: name.to_owned(),
            badge,
            image: image.clone(),
            link: link.clone().unwrap_or_default(),
        };
        let rewards = if inside.is_empty() {
            prizes.iter().map(|r| reward(r.id.clone(), &r.name, false, &r.redemption_url)).collect()
        } else {
            inside.into_iter().map(|b| reward(b.key(), &label(&b.title), true, &None)).collect()
        };
        let (times, hours) = self.repeat.map_or((1, 0), |r| (r.times.max(1), r.every_hours.unwrap_or(24)));
        Some(TimedDrop {
            id: self.id,
            name,
            starts_at,
            ends_at,
            required: required.min(MOST_MINUTES),
            minutes: 0,
            needs_sub,
            ball,
            after: Vec::new(),
            rewards,
            claimed: false,
            claim_id: None,
            times: times.min(MOST_TIMES),
            every: i64::from(hours.min(MOST_HOURS)) * 3600,
            done: 0,
            opens: UNKNOWN,
            wear,
            skip: false,
        })
    }
}

pub fn parse_events(body: &[u8], badges: &[u8]) -> Result<Vec<Campaign>> {
    counted(body, badges).map(|(events, _)| events)
}

fn counted(body: &[u8], badges: &[u8]) -> Result<(Vec<Campaign>, usize)> {
    let events: RawEvents = serde_json::from_slice(body).map_err(|_| Error::Data("event list"))?;
    let badges = match badges {
        b"" => Vec::new(),
        badges => serde_json::from_slice::<RawBadges>(badges).map_err(|_| Error::Data("badge list"))?.badges,
    };
    let badges = readable(&badges, "badge list", |b| serde_json::from_str::<RawBadge>(b).ok())?;
    let badges = Badges::new(&badges);
    let mut events =
        readable(&events.campaigns, "event list", |e| serde_json::from_str::<RawEvent>(e).ok()?.read(&badges))?;
    events.truncate(MOST_LISTED);
    Ok((events, MOST_GATHERED - badges.work.get()))
}

fn readable<T>(all: &[&RawValue], name: &'static str, read: impl Fn(&str) -> Option<T>) -> Result<Vec<T>> {
    let mut junk = 0;
    let read = all.iter().map(|one| read(one.get())).take_while(|one| {
        junk += usize::from(one.is_none());
        junk <= MOST_LISTED
    });
    let good: Vec<T> = read.flatten().collect();
    if good.is_empty() && !all.is_empty() { Err(Error::Data(name)) } else { Ok(good) }
}

impl TimedDrop {
    fn stand(&mut self, now: i64, standing: RawStanding, claim_id: String) {
        let at = |time: Option<String>| time.as_deref().and_then(seconds).unwrap_or(0);
        let (next, closes) =
            (at(standing.next_eligible_at), at(standing.current_window.and_then(|window| window.expires_at)));
        let watched = standing.current_minutes_watched.unwrap_or(0).min(MOST_MINUTES);
        let status = standing.status.as_deref().unwrap_or("NOT_STARTED");
        let (full, paid) = (status == "CLAIMABLE", matches!(status, "CLAIMED" | "FULFILLED"));
        if !full && !paid && !matches!(status, "IN_PROGRESS" | "NOT_STARTED") {
            self.opens = UNKNOWN;
            return;
        }
        self.done = standing.grant_count.unwrap_or(0);
        self.claimed = !full && (self.done >= self.times || (paid && self.times == 1));
        self.claim_id = full.then_some(claim_id);
        let today = paid || watched >= self.required;
        self.opens = if self.claimed {
            0
        } else if next > now {
            next
        } else if (full || today) && closes > now {
            closes
        } else {
            0
        };
        let over = paid || self.opens > 0 || (closes > 0 && closes <= now);
        self.minutes = if full {
            self.required
        } else if over {
            0
        } else {
            watched
        };
    }
}

impl TimedDrop {
    fn recall(&mut self, before: &TimedDrop, told: bool, now: i64) {
        if !told {
            (self.done, self.claimed) = (before.done, before.done >= self.times);
        }
        let rests = self.minutes == 0 || (self.full() && self.claim_id.is_none());
        if !self.claimed && self.opens == 0 && rests && (now + 1..UNKNOWN).contains(&before.opens) {
            (self.opens, self.minutes) = (before.opens, 0);
        }
    }
}

fn items(list: &Value) -> &[Value] {
    list.as_array().map(Vec::as_slice).unwrap_or_default()
}

impl Inventory {
    pub fn read_events(&mut self, answer: &Value, known: &[Campaign], user_id: &str, now: i64) {
        let key = |b: &Value| Some(format!("{}/{}", b["setID"].as_str()?, b["version"].as_str()?));
        let user = &answer["currentUser"];
        let worn = key(&user["selectedBadge"]);
        let owned: HashSet<String> = items(&answer["channelViewer"]["earnedBadges"]).iter().filter_map(key).collect();
        let completed = items(&user["inventory"]["completedRewardCampaigns"]);
        let completed: HashSet<&str> = completed.iter().filter_map(|c| c["id"].as_str()).collect();
        let mut told: HashMap<&str, (&str, RawStanding)> = HashMap::new();
        for campaign in items(&user["inventory"]["viewerRewardDropCampaignsInProgress"]) {
            for group in items(&campaign["rewardGroups"]) {
                if let (Some(of), Some(id), Ok(standing)) =
                    (campaign["id"].as_str(), group["id"].as_str(), RawStanding::deserialize(&group["self"]))
                {
                    told.insert(id, (of, standing));
                }
            }
        }
        let (old, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.campaigns).into_iter().partition(|c| c.event);
        self.campaigns = rest;
        let full = |c: &&Campaign| now < c.ends_at + CLAIM_TIME && c.drops.iter().any(|d| d.claim_id.is_some());
        let listed: HashSet<&str> = known.iter().map(|k| k.id.as_str()).collect();
        let gone = old.iter().filter(|o| !listed.contains(o.id.as_str())).filter(full);
        let mut earlier: HashMap<&str, &TimedDrop> = HashMap::new();
        for drop in old.iter().flat_map(|c| &c.drops) {
            earlier.entry(&drop.id).or_insert(drop);
        }
        for event in known.iter().filter(|c| c.event).chain(gone) {
            let mut event = event.clone();
            let nowhere = event.spots().iter().all(|s| s.slug.is_empty());
            let over = event.timed().count() == 1 && completed.contains(event.id.as_str());
            for drop in &mut event.drops {
                (drop.opens, drop.minutes, drop.claim_id) = (0, 0, None);
                if let Some(w) = &mut drop.wear {
                    (w.on, w.yours) = (worn.as_ref() == Some(&w.key), owned.contains(&w.key));
                }
                let standing = told.remove(drop.id.as_str());
                let known = standing.is_some();
                if let Some((of, standing)) = standing {
                    drop.stand(now, standing, format!("{user_id}#{of}#{}", drop.id));
                }
                let before = earlier.get(drop.id.as_str());
                if let Some(before) = before {
                    drop.recall(before, known, now);
                }
                let mine = !drop.rewards.is_empty() && drop.rewards.iter().all(|r| r.badge && owned.contains(&r.id));
                drop.claimed |= drop.claim_id.is_none() && (mine || (over && drop.required > 0 && !drop.needs_sub));
                if drop.ball.is_some() {
                    drop.needs_sub = !drop.claimed && before.is_none_or(|b| b.ball.is_none() || b.needs_sub);
                }
            }
            event.drops.iter_mut().filter(|_| nowhere).for_each(|d| d.opens = UNKNOWN);
            self.campaigns.push(event);
        }
    }

    pub fn open_balls(&mut self, rewards: &[Value], claimed: &BTreeMap<String, i64>) {
        let mut left: HashMap<&str, usize> = HashMap::new();
        for item in rewards.iter().map(|r| &r["node"]["item"]).filter(|item| item["pool"].is_object()) {
            let ids: HashSet<&str> = [&item["id"], &item["pool"]["id"]].into_iter().filter_map(Value::as_str).collect();
            ids.into_iter().for_each(|id| *left.entry(id).or_default() += 1);
        }
        for event in self.campaigns.iter_mut().filter(|c| c.event) {
            let after = |drop: &TimedDrop| {
                let mut seen = drop.clone();
                seen.take_all(claimed);
                seen
            };
            let balls = event.drops.iter_mut().filter(|d| d.ball.is_some());
            let mut turn: Vec<(TimedDrop, &mut TimedDrop)> = balls.map(|d| (after(d), d)).collect();
            turn.sort_by_key(|(seen, _)| (seen.opens == UNKNOWN, !seen.started()));
            for (seen, drop) in turn {
                let mine =
                    drop.ball.as_deref().and_then(|ball| left.get_mut(ball)).filter(|n| !seen.claimed && **n > 0);
                drop.needs_sub = !seen.claimed && mine.is_none();
                if let Some(n) = mine {
                    *n -= 1;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::campaign::{MOST_DROPS, MOST_MINUTES, claimable, merge};
    use serde_json::json;
    use std::collections::HashMap;

    pub(crate) const EVENTS: &[u8] = include_bytes!("../tests/fixtures/events.json");
    pub(crate) const BADGES: &[u8] = include_bytes!("../tests/fixtures/badges.json");
    const BALL: &str = "25f33753-3118-451a-9344-47a24e5acc6f";
    const CHARMELEON: &str = "574a2f66-b3b0-11f1-937c-0a58a9feac02";
    const PETS: &str = "b258efa5-edd7-11f1-b415-0a58a9feac02";
    const GREAT: &str = "993d88e3-7d02-4dbb-8ef3-31de3838980c";
    const DAY: i64 = 24 * 60 * 60;

    fn at(s: &str) -> i64 {
        s.parse::<jiff::Timestamp>().unwrap().as_second()
    }
    fn time(at: i64) -> String {
        jiff::Timestamp::from_second(at).unwrap().to_string()
    }
    fn now() -> i64 {
        at("2026-12-19T22:00:00Z")
    }
    fn known() -> Vec<Campaign> {
        parse_events(EVENTS, BADGES).unwrap()
    }
    fn with<'a>(all: &'a [Campaign], drop: &str) -> &'a Campaign {
        all.iter().find(|c| c.drops.iter().any(|d| d.id == drop)).unwrap()
    }
    fn told(group: &str, standing: Value) -> Value {
        let running = json!([{"id": "running", "rewardGroups": [{"id": group, "self": standing}]}]);
        json!({"currentUser": {"selectedBadge": null, "inventory": {"viewerRewardDropCampaignsInProgress": running}}, "balls": held(GREAT, 1)})
    }
    fn held(id: &str, count: usize) -> Value {
        json!(vec![json!({"node": {"item": {"id": id, "pool": {"id": "pool"}}}}); count])
    }
    fn great(all: &[Campaign]) -> &Campaign {
        all.iter().find(|c| c.id.starts_with("5d5b49b2")).unwrap()
    }
    fn seen(answer: &Value, now: i64) -> Inventory {
        let mut inventory = Inventory::default();
        inventory.read_events(answer, &known(), "42", now);
        inventory.open_balls(items(&answer["balls"]), &BTreeMap::new());
        inventory
    }
    fn ball(standing: Value, now: i64) -> (Inventory, Campaign) {
        let inventory = seen(&told(BALL, standing), now);
        let ball = with(&inventory.campaigns, BALL).clone();
        (inventory, ball)
    }

    #[test]
    fn events_bring_their_places_days_and_badges() {
        let all = known();
        let event = with(&all, BALL);
        assert!(event.event && event.free() && event.linked.is_none());
        assert_eq!(
            (event.name.as_str(), event.game.name.as_str()),
            ("Pokémon Holiday Collection", "Pokémon Holiday Collection")
        );
        assert!(event.game.cover.contains("/twitch-quests-assets/CAMPAIGN/"));
        assert!(event.spots().iter().any(|g| g.slug == "just-chatting") && event.counts_in("509658"));
        let drop = &event.drops[0];
        assert_eq!((drop.name.as_str(), drop.required, drop.times, drop.every), ("Poké Ball", 20, 3, DAY));
        assert_eq!(drop.rewards.iter().map(|r| (r.name.as_str(), r.badge)).collect::<Vec<_>>(), [("Piplup", true)]);
        assert!(drop.image().contains("/twitch-quests-assets/REWARD/"));
        let chest = all.iter().find(|c| c.id.starts_with("5d5b49b2")).unwrap();
        let inside: Vec<&str> = chest.drops[0].rewards.iter().map(|r| r.name.as_str()).collect();
        assert_eq!((chest.drops.len(), inside), (3, vec!["Munchlax", "Psyduck", "Slowpoke"]));
    }

    #[test]
    fn an_event_of_one_game_belongs_to_that_game() {
        let all = known();
        let pets = with(&all, PETS);
        assert_eq!((pets.game.name.as_str(), pets.game.slug.as_str()), ("Fallout 76", "fallout-76"));
        assert_eq!((pets.drops[0].required, pets.drops[0].times), (60, 1));
        assert!(pets.drops[0].rewards.iter().all(|r| !r.badge));
        assert!(all.iter().filter(|c| c.id.starts_with("027ef9f8")).all(|c| c.drops.iter().all(|d| d.needs_sub)));
    }

    #[test]
    fn a_reward_tells_where_its_code_is_redeemed() {
        let all = known();
        assert_eq!(with(&all, PETS).drops[0].rewards[0].link, "https://bethesda.net/");
        assert!(with(&all, BALL).drops[0].rewards.iter().all(|r| r.link.is_empty()));
        for (own, link) in [
            ("https://shop.example/redeem?a=b", "https://shop.example/redeem?a=b"),
            ("javascript:alert(1)", "https://bethesda.net/"),
            ("http://shop.example/", "https://bethesda.net/"),
            ("https://www.twitch.tv/inventory", "https://bethesda.net/"),
            ("", "https://bethesda.net/"),
        ] {
            let mut v: Value = serde_json::from_slice(EVENTS).unwrap();
            let event = v["campaigns"].as_array_mut().unwrap().iter_mut().find(|c| c["groups"][0]["id"] == PETS);
            event.unwrap()["rewards"][0]["redemptionUrl"] = json!(own);
            let all = parse_events(v.to_string().as_bytes(), BADGES).unwrap();
            assert_eq!(with(&all, PETS).drops[0].rewards[0].link, link, "{own}");
        }
    }

    #[test]
    fn one_broken_event_or_a_missing_badge_list_loses_nothing_else() {
        let mut v: Value = serde_json::from_slice(EVENTS).unwrap();
        let count = known().len();
        v["campaigns"][0]["endAt"] = json!("soon");
        assert_eq!(parse_events(v.to_string().as_bytes(), BADGES).unwrap().len(), count - 1);
        for event in v["campaigns"].as_array_mut().unwrap() {
            event["endsAt"] = event.as_object_mut().unwrap().remove("endAt").unwrap();
        }
        assert!(matches!(parse_events(v.to_string().as_bytes(), BADGES), Err(Error::Data(_))));
        assert!(parse_events(br#"{"campaigns": []}"#, BADGES).unwrap().is_empty());
        assert!(parse_events(b"<html>", BADGES).is_err());
        assert!(parse_events(EVENTS, b"<html>").is_err() && parse_events(EVENTS, br#"{"badges": 5}"#).is_err());
        let plain = parse_events(EVENTS, b"").unwrap();
        assert_eq!((plain.len(), with(&plain, BALL).drops[0].rewards[0].name.as_str()), (count, "Poké Ball"));
    }

    #[test]
    fn nothing_is_earned_before_twitch_told_how_far_it_is() {
        assert!(with(&known(), BALL).next(now()).is_none());
        let fresh = seen(&json!({"currentUser": {"inventory": {}}}), now());
        assert_eq!(with(&fresh.campaigns, BALL).next(now()).unwrap().name, "Poké Ball");
        assert!(with(&fresh.campaigns, PETS).next(now()).is_some());
    }

    #[test]
    fn a_day_counts_and_then_waits_for_the_next() {
        let closes = now() + DAY - 600;
        let window = json!({"expiresAt": time(closes)});
        let running =
            json!({"status": "IN_PROGRESS", "currentMinutesWatched": 7, "grantCount": 0, "currentWindow": window});
        let (_, c) = ball(running, now());
        assert_eq!((c.next(now()).unwrap().minutes, c.need(&c.drops[0])), (7, 13));

        let (inventory, c) = ball(
            json!({"status": "CLAIMABLE", "currentMinutesWatched": 20, "grantCount": 0, "currentWindow": window}),
            now(),
        );
        let claims = claimable(&inventory, now());
        assert_eq!((claims.len(), claims[0].claim_id.as_str()), (1, format!("42#running#{BALL}").as_str()));
        assert_eq!((claims[0].day, claims[0].held), (Some((1, 3)), false));
        assert!(c.next(now()).is_none());

        let paid = json!({"status": "CLAIMED", "currentMinutesWatched": 20, "grantCount": 1, "nextEligibleAt": time(closes), "currentWindow": window});
        let (inventory, c) = ball(paid.clone(), now());
        assert!(claimable(&inventory, now()).is_empty() && !c.drops[0].claimed);
        assert_eq!((c.next(now()).is_none(), c.drops[0].opens, c.drops[0].done), (true, closes, 1));
        assert!(c.next(closes).is_some());
        let (_, c) = ball(paid, closes + 1);
        assert_eq!(c.next(closes + 1).unwrap().minutes, 0);

        let last =
            json!({"status": "CLAIMABLE", "currentMinutesWatched": 20, "grantCount": 2, "currentWindow": window});
        assert_eq!(claimable(&ball(last, now()).0, now())[0].day, None);
        let all = json!({"status": "CLAIMED", "currentMinutesWatched": 20, "grantCount": 3});
        assert!(ball(all, now()).1.drops[0].claimed);
    }

    #[test]
    fn minutes_of_a_closed_window_are_gone() {
        let old = json!({"status": "IN_PROGRESS", "currentMinutesWatched": 15, "grantCount": 1, "currentWindow": {"expiresAt": time(now() - 60)}});
        let (_, c) = ball(old, now());
        assert_eq!(c.next(now()).unwrap().minutes, 0);
    }

    #[test]
    fn a_status_nobody_knows_is_left_alone() {
        assert!(ball(json!({"status": "INELIGIBLE", "grantCount": 0}), now()).1.next(now()).is_none());
        let all = known();
        let chest = all.iter().find(|c| c.id.starts_with("5d5b49b2")).unwrap();
        let answer = told(&chest.drops[0].id, json!({"status": "INELIGIBLE", "grantCount": 0}));
        let event = seen(&answer, now()).campaigns.into_iter().find(|c| c.id == chest.id).unwrap();
        assert_eq!(event.next(now()).map(|d| d.id.clone()), Some(chest.drops[1].id.clone()));
    }

    #[test]
    fn a_reward_that_twitch_handed_out_itself_is_yours() {
        let standing = json!({"status": "IN_PROGRESS", "currentMinutesWatched": 60, "grantCount": 1});
        let inventory = seen(&told(PETS, standing), now());
        assert!(with(&inventory.campaigns, PETS).drops[0].claimed);
        let open = json!({"status": "CLAIMABLE", "currentMinutesWatched": 60, "grantCount": 0});
        assert!(!with(&seen(&told(PETS, open), now()).campaigns, PETS).drops[0].claimed);
    }

    #[test]
    fn all_days_have_to_fit_before_the_end() {
        let fresh = seen(&json!({"currentUser": {"inventory": {}}}), now());
        let event = with(&fresh.campaigns, BALL);
        let late = event.ends_at - 2 * DAY - 20 * 60;
        assert!(event.next(late).is_some() && event.next(late + 1).is_none());
        assert_eq!(event.spare(late), 60);
    }

    #[test]
    fn an_evolved_badge_waits_until_the_earlier_one_is_worn() {
        let mut answer = json!({"currentUser": {"selectedBadge": {"setID": "pichu", "version": "1"}, "inventory": {}}});
        let evolution = |answer: &Value| {
            let all = seen(answer, now()).campaigns;
            let c = with(&all, CHARMELEON);
            let wear = c.drops.iter().find(|d| d.id == CHARMELEON).unwrap().wear.clone().unwrap();
            assert_eq!(wear.name, "Charmander");
            (c.next(now()).map(|d| d.name.clone()), wear.on)
        };
        assert_eq!(evolution(&answer), (Some("Pikachu".into()), false));
        answer["currentUser"]["selectedBadge"]["setID"] = json!("charmander");
        assert_eq!(evolution(&answer), (Some("Charmeleon".into()), true));
        answer["currentUser"]["selectedBadge"] = Value::Null;
        assert_eq!(evolution(&answer), (None, false));
    }

    #[test]
    fn what_you_own_or_completed_is_not_mined_again() {
        let mut answer = json!({"currentUser": {"inventory": {}}, "channelViewer": {"earnedBadges": [
            {"setID": "piplup", "version": "1"}, {"setID": "munchlax", "version": "1"}, {"setID": "psyduck", "version": "1"}]},
            "balls": held(GREAT, 1)});
        let done = |answer: &Value| {
            let all = seen(answer, now()).campaigns;
            let chest = all.iter().find(|c| c.id.starts_with("5d5b49b2")).unwrap().next(now()).is_none();
            (with(&all, BALL).drops[0].claimed, chest, with(&all, PETS).drops[0].claimed)
        };
        assert_eq!(done(&answer), (true, false, false));
        answer["channelViewer"]["earnedBadges"][0]["setID"] = json!("slowpoke");
        assert_eq!(done(&answer), (false, true, false));
        answer["currentUser"]["inventory"]["completedRewardCampaigns"] = json!([{"id": with(&known(), PETS).id}]);
        assert_eq!(done(&answer), (false, true, true));
    }

    fn open(inventory: &Inventory) -> Vec<bool> {
        great(&inventory.campaigns).drops.iter().map(|d| !d.needs_sub).collect()
    }

    #[test]
    fn a_ball_from_a_subscription_is_opened_only_by_who_has_it() {
        assert!(great(&known()).drops.iter().all(|d| d.needs_sub));
        let mut inventory = Inventory::default();
        let plain = parse_events(EVENTS, b"").unwrap();
        let nothing = json!({"currentUser": {"inventory": {}}});
        inventory.read_events(&nothing, &plain, "42", now());
        assert_eq!(open(&inventory), [true; 3]);
        inventory.read_events(&nothing, &known(), "42", now());
        assert_eq!(open(&inventory), [false; 3]);
        assert!(with(&inventory.campaigns, BALL).next(now()).is_some());
        let item = |id: &str, pool: Value| json!([{"node": {"item": {"id": id, "pool": pool}}}]);
        for (balls, count) in [
            (json!([]), 0),
            (item(GREAT, Value::Null), 0),
            (item("other", json!({"id": "pool"})), 0),
            (json!([null, 5, {"node": null}, {"node": {"item": {"id": 5, "pool": {"id": null}}}}]), 0),
            (item("other", json!({ "id": GREAT })), 1),
            (item(GREAT, json!({ "id": GREAT })), 1),
            (held(GREAT, 2), 2),
            (held(GREAT, 9), 3),
        ] {
            inventory.open_balls(items(&balls), &BTreeMap::new());
            inventory.read_events(&nothing, &known(), "42", now());
            assert_eq!(open(&inventory), [count > 0, count > 1, count > 2], "{balls}");
        }
    }

    #[test]
    fn the_ball_goes_to_the_days_that_have_begun_and_not_to_finished_ones() {
        let all = known();
        let ids: Vec<&str> = great(&all).drops.iter().map(|d| d.id.as_str()).collect();
        let day =
            |grants: u32, status: &str| json!({"status": status, "currentMinutesWatched": 7, "grantCount": grants});
        assert_eq!(open(&seen(&told(ids[2], day(1, "IN_PROGRESS")), now())), [false, false, true]);
        assert_eq!(open(&seen(&told(ids[0], day(3, "CLAIMED")), now())), [true, true, false]);
        assert_eq!(open(&seen(&told(ids[0], day(0, "INELIGIBLE")), now())), [false, true, false]);
        let mut inventory = seen(&told(ids[0], day(2, "IN_PROGRESS")), now());
        assert_eq!(open(&inventory), [true, false, false]);
        inventory.open_balls(items(&held(GREAT, 1)), &BTreeMap::from([(format!("{}#2", ids[0]), 0)]));
        assert_eq!(open(&inventory), [true, true, false]);
        let mut inventory = seen(&json!({"currentUser": {"inventory": {}}}), now());
        inventory.open_balls(items(&held(GREAT, 1)), &BTreeMap::from([(format!("{}#0", ids[1]), 0)]));
        assert_eq!(open(&inventory), [false, true, false]);
    }

    #[test]
    fn a_free_reward_next_to_a_badge_from_a_subscription_stays_free() {
        let needs = |subs: u32| json!({"requiredMinutes": 60, "requiredSubs": subs});
        let events = json!({"campaigns": [{"id": "e", "name": "E", "startAt": time(0), "endAt": time(now() + DAY),
            "rewards": [{"id": "r1", "name": "Emote"}, {"id": "r2", "name": "All Of Them"}],
            "groups": [{"id": "g1", "rewardIds": ["r1"], "requirement": needs(0)},
                {"id": "g2", "rewardIds": ["r2"], "requirement": needs(3)}]}]});
        let badges = json!({"badges": [{"setId": "all", "versionId": "1", "title": "All of them",
            "requirement": {"campaignId": "e", "watchTimeOnly": false, "requiredMinutes": 60, "requiredSubs": 3}}]});
        let all = parse_events(events.to_string().as_bytes(), badges.to_string().as_bytes()).unwrap();
        let drops: Vec<(bool, bool)> = all[0].drops.iter().map(|d| (d.needs_sub, d.ball.is_some())).collect();
        assert_eq!(drops, [(false, false), (true, false)]);
    }

    #[test]
    fn minutes_alone_do_not_tell_that_you_have_the_ball() {
        let group = great(&known()).drops[0].id.clone();
        let mut answer = told(&group, json!({"status": "IN_PROGRESS", "currentMinutesWatched": 7, "grantCount": 0}));
        assert_eq!(great(&seen(&answer, now()).campaigns).next(now()).unwrap().minutes, 7);
        answer["balls"] = json!([]);
        assert!(great(&seen(&answer, now()).campaigns).next(now()).is_none());
    }

    #[test]
    fn a_ball_with_a_badge_for_watching_alone_stays_free() {
        let mut badges: Value = serde_json::from_slice(BADGES).unwrap();
        let slowpoke = badges["badges"].as_array_mut().unwrap().iter_mut().find(|b| b["setId"] == "slowpoke").unwrap();
        slowpoke["requirement"]["watchTimeOnly"] = json!(true);
        let all = parse_events(EVENTS, badges.to_string().as_bytes()).unwrap();
        let drop = &great(&all).drops[0];
        let inside: Vec<&str> = drop.rewards.iter().map(|r| r.name.as_str()).collect();
        assert_eq!((drop.needs_sub, inside), (false, vec!["Slowpoke"]));
    }

    #[test]
    fn a_second_ball_waits_until_the_started_one_is_done() {
        let of = |grants: u32, status: &str| {
            let all = known();
            let chest = all.iter().find(|c| c.id.starts_with("5d5b49b2")).unwrap();
            let (first, second) = (chest.drops[0].id.clone(), chest.drops[1].id.clone());
            let opens = time(now() + 3600);
            let standing =
                json!({"status": status, "currentMinutesWatched": 20, "grantCount": grants, "nextEligibleAt": opens});
            let event = seen(&told(&second, standing), now()).campaigns.into_iter().find(|c| c.id == chest.id).unwrap();
            event.next(now()).map(|d| d.id == first)
        };
        assert_eq!((of(1, "CLAIMED"), of(3, "CLAIMED")), (None, Some(true)));
    }

    #[test]
    fn a_ball_that_is_left_out_blocks_the_others_only_for_its_day() {
        let all = known();
        let chest = all.iter().find(|c| c.id.starts_with("5d5b49b2")).unwrap();
        let opens = now() + 3600;
        let standing =
            json!({"status": "CLAIMED", "currentMinutesWatched": 20, "grantCount": 1, "nextEligibleAt": time(opens)});
        let mut answer = told(&chest.drops[0].id, standing);
        answer["balls"] = held(GREAT, 2);
        let mut event = seen(&answer, now()).campaigns.into_iter().find(|c| c.id == chest.id).unwrap();
        event.drops[0].skip = true;
        assert!(event.next(now()).is_none());
        assert_eq!(event.next(opens).map(|d| d.id.clone()), Some(chest.drops[1].id.clone()));
    }

    #[test]
    fn events_join_the_other_campaigns_and_need_no_link() {
        let inventory =
            seen(&told(BALL, json!({"status": "IN_PROGRESS", "currentMinutesWatched": 7, "grantCount": 0})), now());
        let mut drops = crate::campaign::parse_list(crate::campaign::tests::LIST).unwrap();
        let mut other = drops[0].clone();
        (other.id, other.game.id) = ("other".into(), with(&known(), PETS).game.id.clone());
        drops.push(other);
        drops.extend(known());
        let all = merge(drops, &inventory, &HashMap::from([("other".to_owned(), false)]));
        assert_eq!(with(&all, BALL).drops[0].minutes, 7);
        assert!(with(&all, PETS).next(now()).is_some());
        assert_eq!(all.iter().filter(|c| c.event).count(), known().len());
    }

    fn wide(groups: usize, ids: usize, badges: usize) -> (String, String) {
        let group = |n: usize| {
            json!({"id": format!("g{n}"), "rewardIds": vec!["p"; ids], "requirement": {"requiredMinutes": 20},
            "categories": [{"id": format!("c{n}"), "name": "Place", "slug": "place"}]})
        };
        let wide = json!({"id": "wide", "name": "Wide", "startAt": time(0), "endAt": time(now() + DAY),
            "rewards": [{"id": "p", "name": "Prize"}], "groups": (0..groups).map(group).collect::<Vec<_>>()});
        let mut events: Value = serde_json::from_slice(EVENTS).unwrap();
        events["campaigns"].as_array_mut().unwrap().insert(0, wide);
        let badge = |n: usize| {
            json!({"setId": format!("s{n}"), "versionId": "1", "title": format!("Badge {n}"),
            "requirement": {"campaignId": "wide", "watchTimeOnly": true, "requiredMinutes": 30}})
        };
        let mut all: Value = serde_json::from_slice(BADGES).unwrap();
        all["badges"].as_array_mut().unwrap().extend((0..badges).map(badge));
        (events.to_string(), all.to_string())
    }

    #[test]
    fn a_long_event_file_and_a_long_badge_file_are_read_in_one_pass() {
        let (events, badges) = wide(400, 40, 50_000);
        let all = parse_events(events.as_bytes(), badges.as_bytes()).unwrap();
        let wide = &all[0];
        assert_eq!((wide.id.as_str(), wide.drops.len(), wide.places.len()), ("wide", 400, 400));
        assert!(wide.drops.iter().all(|d| d.rewards.len() == 40 && d.rewards.iter().all(|r| !r.badge)));
        assert_eq!(format!("{:?}", &all[1..]), format!("{:?}", known()));
    }

    #[test]
    fn an_event_with_far_too_many_rewards_or_days_is_left_out_and_the_others_stay() {
        for (groups, ids) in [(100, 1000), (MOST_DROPS + 1, 0)] {
            let (events, badges) = wide(groups, ids, 3);
            let all = parse_events(events.as_bytes(), badges.as_bytes()).unwrap();
            assert_eq!(format!("{all:?}"), format!("{:?}", known()), "{groups} {ids}");
        }
        let (events, badges) = wide(MOST_DROPS, 2, 3);
        assert_eq!(parse_events(events.as_bytes(), badges.as_bytes()).unwrap().len(), known().len() + 1);
    }

    #[test]
    fn many_badges_of_one_name_do_not_multiply_with_the_days() {
        let (events, badges) = wide(400, 1, 0);
        let mut all: Value = serde_json::from_str(&badges).unwrap();
        let same = |n: usize| {
            json!({"setId": format!("s{n}"), "versionId": "1", "title": "PRIZE",
            "requirement": {"campaignId": "wide", "watchTimeOnly": true}})
        };
        all["badges"].as_array_mut().unwrap().extend((0..5000).map(same));
        let all = parse_events(events.as_bytes(), all.to_string().as_bytes()).unwrap();
        assert_eq!(format!("{all:?}"), format!("{:?}", known()));
    }

    #[test]
    fn many_events_of_one_name_do_not_gather_the_same_badges_again_and_again() {
        let same = json!({"id": "e", "name": "", "startAt": time(0), "endAt": time(now() + DAY),
            "rewards": [{"id": "r", "name": "x"}], "groups": [{"id": "", "rewardIds": ["r"], "requirement": {}}]});
        let good = json!({"id": "good", "name": "Good", "startAt": time(0), "endAt": time(now() + DAY),
            "rewards": [], "groups": []});
        let mut all = vec![same; 200];
        all.push(good);
        let list = json!({"campaigns": all}).to_string();
        let badge = json!({"setId": "", "versionId": "", "title": "x", "requirement": {"campaignId": "e"}});
        let shelf = |count: usize| json!({"badges": vec![badge.clone(); count]}).to_string();
        let (read, gathered) = counted(list.as_bytes(), shelf(83_800).as_bytes()).unwrap();
        assert_eq!((read.len(), read[0].id.as_str()), (1, "good"));
        assert!((83_800..=500_000).contains(&gathered), "{gathered}");
        let (read, gathered) = counted(list.as_bytes(), shelf(84_000).as_bytes()).unwrap();
        assert_eq!((read.len(), gathered), (1, 0));
    }

    #[test]
    fn an_event_file_never_holds_more_than_five_times_what_an_account_keeps() {
        let one = |n: usize| {
            json!({"id": format!("e{n}"), "name": "E", "startAt": time(0), "endAt": time(now() + DAY),
            "game": {"id": "g", "name": "G", "slug": if n == 0 { "s".repeat(LONGEST_NAME + 1) } else { "s".into() }},
            "rewards": [], "groups": []})
        };
        let list = json!({"campaigns": (0..MOST_LISTED + 5).map(one).collect::<Vec<_>>()}).to_string();
        let read = parse_events(list.as_bytes(), b"").unwrap();
        assert_eq!((read.len(), read[0].game.slug.as_str(), read[1].game.slug.as_str()), (MOST_LISTED, "", "s"));
    }

    #[test]
    fn numbers_of_an_event_stay_in_a_sane_range() {
        let mut v: Value = serde_json::from_slice(EVENTS).unwrap();
        let event = v["campaigns"].as_array_mut().unwrap().iter_mut().find(|c| c["groups"][0]["id"] == BALL).unwrap();
        event["groups"][0]["repeat"] = json!({"everyHours": u32::MAX, "times": u32::MAX});
        event["groups"][0]["requirement"]["requiredMinutes"] = json!(u32::MAX);
        let all = parse_events(v.to_string().as_bytes(), BADGES).unwrap();
        let drop = &with(&all, BALL).drops[0];
        assert_eq!((drop.required, drop.times, drop.every), (MOST_MINUTES, 1000, 8784 * 3600));
        let mut inventory = Inventory::default();
        let standing = json!({"status": "IN_PROGRESS", "currentMinutesWatched": u32::MAX, "grantCount": u32::MAX});
        inventory.read_events(&told(BALL, standing), &all, "42", now());
        let drop = &with(&inventory.campaigns, BALL).drops[0];
        assert_eq!((drop.minutes, drop.done, drop.claimed), (MOST_MINUTES, u32::MAX, true));
        assert!(claimable(&inventory, now()).is_empty() && with(&inventory.campaigns, BALL).next(now()).is_none());
    }

    #[test]
    fn the_standing_of_very_many_event_days_is_read_in_one_pass() {
        let group = |n: usize| json!({"id": format!("g{n}"), "rewardIds": [], "requirement": {"requiredMinutes": 20}});
        let event = |e: usize| {
            json!({"id": format!("e{e}"), "name": "Wide", "startAt": time(0), "endAt": time(now() + DAY),
            "rewards": [], "groups": (e * 400..e * 400 + 400).map(group).collect::<Vec<_>>()})
        };
        let events = json!({"campaigns": (0..300).map(event).collect::<Vec<_>>()}).to_string();
        let known = parse_events(events.as_bytes(), b"").unwrap();
        let mut inventory = Inventory::default();
        let answer = json!({"currentUser": {"inventory": {"completedRewardCampaigns": (0..300).map(|e| json!({"id": format!("x{e}")})).collect::<Vec<_>>()}}});
        inventory.read_events(&answer, &known, "42", now());
        inventory.read_events(&answer, &known, "42", now());
        assert_eq!(inventory.campaigns.iter().map(|c| c.drops.len()).sum::<usize>(), 120_000);
    }

    #[test]
    fn rewards_of_an_event_that_is_left_out_still_use_up_their_room() {
        let event = |id: &str, prize: &str, ids: usize, groups: usize| {
            json!({"id": id, "name": id, "startAt": time(0), "endAt": time(now() + DAY),
            "rewards": [{"id": "r", "name": prize}],
            "groups": vec![json!({"id": "", "rewardIds": vec!["r"; ids], "requirement": {}}); groups]})
        };
        let read = |all: &[&Value], badges: &Value| {
            let list = json!({ "campaigns": all }).to_string();
            let read = parse_events(list.as_bytes(), badges.to_string().as_bytes()).unwrap();
            read.iter().map(|e| e.id.clone()).collect::<Vec<_>>()
        };
        let long = "x".repeat(300);
        let (twice, once, small) =
            (event("twice", &long, 20_000, 2), event("once", &long, 20_000, 1), event("small", "", 0, 0));
        let (held, last) = (event("held", "y", 2000, 1), event("last", "y", 2000, 1));
        let badge = json!({"setId": "", "versionId": "", "title": "y", "requirement": {"campaignId": "held"}});
        let badges = json!({"badges": vec![badge; 4000]});
        assert_eq!(read(&[&once, &last, &small], &badges), ["once", "last", "small"]);
        assert_eq!(read(&[&twice, &once, &small], &badges), ["small"]);
        assert_eq!(read(&[&once, &held, &last, &small], &badges), ["once", "small"]);
    }

    #[test]
    fn an_event_with_a_far_too_long_id_in_it_is_left_out() {
        let read = |place: &str, n: usize| {
            let mut v: Value = serde_json::from_slice(EVENTS).unwrap();
            *v.pointer_mut(place).unwrap() = json!("i".repeat(n));
            parse_events(v.to_string().as_bytes(), BADGES).unwrap().len()
        };
        let places =
            ["/id", "/game/id", "/groups/0/id", "/groups/0/categories/0/id"].map(|p| format!("/campaigns/0{p}"));
        for place in places.iter().map(String::as_str).chain(["/campaigns/1/name"]) {
            assert_eq!((read(place, LONGEST_ID), read(place, LONGEST_ID + 1)), (5, 4), "{place}");
        }
    }

    #[test]
    fn an_event_file_is_read_no_further_after_very_many_entries_that_are_no_events() {
        let v: Value = serde_json::from_slice(EVENTS).unwrap();
        let read = |junk: usize| {
            let list = format!("{{\"campaigns\":[{}{}]}}", "1,".repeat(junk), v["campaigns"][0]);
            parse_events(list.as_bytes(), BADGES).map(|all| all.len()).ok()
        };
        assert_eq!((read(MOST_LISTED), read(MOST_LISTED + 1)), (Some(1), None));
    }
}

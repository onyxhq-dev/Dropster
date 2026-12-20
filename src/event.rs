use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::campaign::{CLAIM_TIME, Campaign, Game, Inventory, Reward, TimedDrop, Worn, picture, seconds, site};
use crate::error::{Error, Result};

pub const UNKNOWN: i64 = i64::MAX;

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
        Game { id: self.id, name: self.name, slug: self.slug, cover: String::new() }
    }
}

impl RawBadge {
    fn key(&self) -> String {
        format!("{}/{}", self.set_id, self.version_id)
    }
}

impl RawEvent {
    fn read(mut self, badges: &[RawBadge]) -> Option<Campaign> {
        let (starts_at, ends_at) = (seconds(&self.start_at)?, seconds(&self.end_at)?);
        let cover = picture(self.image_url);
        for prize in &mut self.rewards {
            prize.redemption_url = site(prize.redemption_url.as_deref()).or_else(|| site(self.external_url.as_deref()));
        }
        let game = match self.game {
            Some(game) => Game { cover, ..game.read() },
            None => Game { id: self.name.clone(), name: self.name.clone(), slug: String::new(), cover },
        };
        let mut places: Vec<Game> = Vec::new();
        let mut drops = Vec::new();
        for mut group in self.groups {
            for place in group.categories.take().unwrap_or_default() {
                if !places.iter().any(|p| p.id == place.id) {
                    places.push(place.read());
                }
            }
            drops.push(group.read(&self.id, starts_at, ends_at, badges, &self.rewards));
        }
        Some(Campaign {
            id: self.id,
            name: self.name,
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
    fn read(self, event: &str, starts_at: i64, ends_at: i64, badges: &[RawBadge], prizes: &[RawPrize]) -> TimedDrop {
        let prizes: Vec<&RawPrize> =
            self.reward_ids.iter().filter_map(|id| prizes.iter().find(|p| p.id == *id)).collect();
        let needs = self.requirement;
        let required = needs.required_minutes.unwrap_or(0);
        let paid = [needs.required_subs, needs.required_turbo_subs, needs.required_events];
        let only_watching = |b: &RawBadge| b.requirement.as_ref().is_some_and(|r| r.watch_time_only == Some(true));
        let here = |b: &&RawBadge| b.requirement.as_ref().is_some_and(|r| r.campaign_id.as_deref() == Some(event));
        let called = |b: &&RawBadge| prizes.iter().any(|r| r.name.to_lowercase() == b.title.to_lowercase());
        let takes = |b: &&RawBadge| b.requirement.as_ref().is_some_and(|r| r.required_minutes == Some(required));
        let mut inside: Vec<&RawBadge> = badges.iter().filter(here).filter(called).collect();
        let needs_sub = paid.into_iter().flatten().any(|n| n > 0) || inside.iter().any(|b| !only_watching(b));
        if inside.is_empty() && required > 0 && !needs_sub {
            inside = badges.iter().filter(here).filter(takes).filter(|b| only_watching(b)).collect();
        }
        let before = match inside[..] {
            [badge] => badge.requirement.as_ref().and_then(|r| r.evolves_from.as_ref()),
            _ => None,
        };
        let wear = before.map(|b| {
            let key = format!("{}/{}", b.set_id, b.version_id);
            let name = badges.iter().find(|b| b.key() == key).map_or(&b.set_id, |b| &b.title).clone();
            Worn { key, name, on: false, yours: false }
        });
        let names: Vec<&str> = prizes.iter().map(|r| r.name.as_str()).collect();
        let name = names.join(", ");
        let image = picture(prizes.iter().find_map(|r| r.thumbnail_url.clone()));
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
            inside.into_iter().map(|b| reward(b.key(), &b.title, true, &None)).collect()
        };
        let (times, hours) = self.repeat.map_or((1, 0), |r| (r.times.max(1), r.every_hours.unwrap_or(24)));
        TimedDrop {
            id: self.id,
            name,
            starts_at,
            ends_at,
            required,
            minutes: 0,
            needs_sub,
            after: Vec::new(),
            rewards,
            claimed: false,
            claim_id: None,
            times,
            every: i64::from(hours) * 3600,
            done: 0,
            opens: UNKNOWN,
            wear,
            skip: false,
        }
    }
}

pub fn parse_events(body: &[u8], badges: &[u8]) -> Result<Vec<Campaign>> {
    let events: RawEvents = serde_json::from_slice(body).map_err(|_| Error::Data("event list"))?;
    let badges = match badges {
        b"" => Vec::new(),
        badges => serde_json::from_slice::<RawBadges>(badges).map_err(|_| Error::Data("badge list"))?.badges,
    };
    let badges = readable(&badges, "badge list", |b| serde_json::from_str::<RawBadge>(b).ok())?;
    readable(&events.campaigns, "event list", |e| serde_json::from_str::<RawEvent>(e).ok()?.read(&badges))
}

fn readable<T>(all: &[&RawValue], name: &'static str, read: impl Fn(&str) -> Option<T>) -> Result<Vec<T>> {
    let good: Vec<T> = all.iter().filter_map(|one| read(one.get())).collect();
    if good.is_empty() && !all.is_empty() { Err(Error::Data(name)) } else { Ok(good) }
}

impl TimedDrop {
    fn stand(&mut self, now: i64, standing: RawStanding, claim_id: String) {
        let at = |time: Option<String>| time.as_deref().and_then(seconds).unwrap_or(0);
        let (next, closes) =
            (at(standing.next_eligible_at), at(standing.current_window.and_then(|window| window.expires_at)));
        let watched = standing.current_minutes_watched.unwrap_or(0);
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
        let gone = old.iter().filter(|o| !known.iter().any(|k| k.id == o.id)).filter(full);
        for event in known.iter().filter(|c| c.event).chain(gone) {
            let mut event = event.clone();
            let nowhere = event.spots().iter().all(|s| s.slug.is_empty());
            let over = event.timed().count() == 1 && completed.iter().any(|c| c["id"] == event.id.as_str());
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
                if let Some(before) = old.iter().flat_map(|c| &c.drops).find(|d| d.id == drop.id) {
                    drop.recall(before, known, now);
                }
                let mine = !drop.rewards.is_empty() && drop.rewards.iter().all(|r| r.badge && owned.contains(&r.id));
                drop.claimed |= drop.claim_id.is_none() && (mine || (over && drop.required > 0 && !drop.needs_sub));
            }
            event.drops.iter_mut().filter(|_| nowhere).for_each(|d| d.opens = UNKNOWN);
            self.campaigns.push(event);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::campaign::{claimable, merge};
    use serde_json::json;
    use std::collections::HashMap;

    pub(crate) const EVENTS: &[u8] = include_bytes!("../tests/fixtures/events.json");
    pub(crate) const BADGES: &[u8] = include_bytes!("../tests/fixtures/badges.json");
    const BALL: &str = "25f33753-3118-451a-9344-47a24e5acc6f";
    const CHARMELEON: &str = "574a2f66-b3b0-11f1-937c-0a58a9feac02";
    const PETS: &str = "b258efa5-edd7-11f1-b415-0a58a9feac02";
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
        json!({"currentUser": {"selectedBadge": null, "inventory": {"viewerRewardDropCampaignsInProgress": running}}})
    }
    fn seen(answer: &Value, now: i64) -> Inventory {
        let mut inventory = Inventory::default();
        inventory.read_events(answer, &known(), "42", now);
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
            {"setID": "piplup", "version": "1"}, {"setID": "munchlax", "version": "1"}, {"setID": "psyduck", "version": "1"}]}});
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
        let answer = told(&chest.drops[0].id, standing);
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
}

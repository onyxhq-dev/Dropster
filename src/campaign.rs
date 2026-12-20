use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::error::{Error, Result};
use crate::event::UNKNOWN;

#[derive(Debug, Clone)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub cover: String,
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub id: String,
    pub login: String,
    pub viewers: u32,
}

#[derive(Debug, Clone)]
pub struct Reward {
    pub id: String,
    pub name: String,
    pub badge: bool,
    pub image: String,
    pub link: String,
}

#[derive(Debug, Clone)]
pub struct TimedDrop {
    pub id: String,
    pub name: String,
    pub starts_at: i64,
    pub ends_at: i64,
    pub required: u32,
    pub minutes: u32,
    pub needs_sub: bool,
    pub after: Vec<String>,
    pub rewards: Vec<Reward>,
    pub claimed: bool,
    pub claim_id: Option<String>,
    pub times: u32,
    pub every: i64,
    pub done: u32,
    pub opens: i64,
    pub wear: Option<Worn>,
    pub skip: bool,
}

#[derive(Debug, Clone)]
pub struct Worn {
    pub key: String,
    pub name: String,
    pub on: bool,
    pub yours: bool,
}

#[derive(Debug, Clone)]
pub struct Campaign {
    pub id: String,
    pub name: String,
    pub game: Game,
    pub starts_at: i64,
    pub ends_at: i64,
    pub linked: Option<bool>,
    pub link_url: Option<String>,
    pub allowed: Vec<String>,
    pub live: Vec<Channel>,
    pub drops: Vec<TimedDrop>,
    pub event: bool,
    pub places: Vec<Game>,
    pub skip: bool,
}

#[derive(Debug, Clone)]
pub struct Award {
    pub at: i64,
    pub count: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Inventory {
    pub campaigns: Vec<Campaign>,
    pub awards: HashMap<String, Award>,
}

impl Inventory {
    fn awarded(&self, reward: &Reward, drop: &TimedDrop) -> bool {
        self.awards.get(&reward.id).is_some_and(|a| (drop.starts_at..drop.ends_at).contains(&a.at))
    }

    pub fn update(&mut self, progress: &Value, known: &[Campaign]) {
        let campaigns = progress["dropCampaignsInProgress"].as_array().into_iter().flatten();
        for counted in campaigns.filter_map(|c| RawCounted::deserialize(c).ok()) {
            if !self.campaigns.iter().any(|c| c.id == counted.id) {
                self.campaigns.extend(known.iter().find(|c| c.id == counted.id).cloned());
            }
            let Some(campaign) = self.campaigns.iter_mut().find(|c| c.id == counted.id) else {
                continue;
            };
            campaign.linked = counted.account.and_then(|a| a.is_account_connected).or(campaign.linked);
            for RawCountedDrop { id, progress } in counted.time_based_drops {
                if let (Some(drop), Some(p)) = (campaign.drops.iter_mut().find(|d| d.id == id), progress) {
                    (drop.minutes, drop.claimed, drop.claim_id) = p.read();
                }
            }
        }
    }
}

pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

#[derive(Deserialize)]
struct RawList<'a> {
    #[serde(borrow, default)]
    games: Vec<RawListGame<'a>>,
    #[serde(borrow, default)]
    campaigns: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawListGame<'a> {
    #[serde(borrow)]
    rewards: Vec<&'a RawValue>,
    #[serde(rename = "gameBoxArtURL")]
    cover: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCampaign {
    id: String,
    name: String,
    status: Option<String>,
    game: RawGame,
    start_at: String,
    end_at: String,
    #[serde(rename = "accountLinkURL", alias = "accountLinkUrl")]
    link_url: Option<String>,
    #[serde(alias = "channels")]
    allow: Option<RawAllow>,
    live_channels: Option<Vec<RawLive>>,
    #[serde(alias = "drops")]
    time_based_drops: Vec<RawDrop>,
    #[serde(rename = "self")]
    account: Option<RawAccount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawGame {
    id: String,
    display_name: Option<String>,
    name: Option<String>,
    slug: Option<String>,
    #[serde(rename = "boxArtURL", alias = "boxArtUrl")]
    cover: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAllow {
    #[serde(alias = "isRestricted")]
    is_enabled: Option<bool>,
    #[serde(alias = "allowed")]
    channels: Option<Vec<RawAllowed>>,
}

#[derive(Deserialize)]
struct RawAllowed {
    #[serde(alias = "login")]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLive {
    id: String,
    login: String,
    viewers: Option<u32>,
    game_id: Option<String>,
    drops_enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAccount {
    is_account_connected: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDrop {
    id: String,
    name: String,
    start_at: String,
    end_at: String,
    #[serde(alias = "requiredMinutes")]
    required_minutes_watched: Option<u32>,
    required_subs: Option<u32>,
    precondition_drops: Option<Vec<RawId>>,
    requires_drop_ids: Option<Vec<String>>,
    benefit_edges: Option<Vec<RawEdge>>,
    rewards: Option<Vec<RawBenefit>>,
    #[serde(rename = "self")]
    progress: Option<RawProgress>,
}

#[derive(Deserialize)]
struct RawId {
    id: String,
}

#[derive(Deserialize)]
struct RawEdge {
    benefit: RawBenefit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBenefit {
    id: String,
    name: Option<String>,
    #[serde(alias = "kind")]
    distribution_type: Option<String>,
    #[serde(rename = "imageAssetURL", alias = "imageUrl")]
    image: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProgress {
    current_minutes_watched: Option<u32>,
    is_claimed: Option<bool>,
    #[serde(rename = "dropInstanceID")]
    claim_id: Option<String>,
}

impl RawProgress {
    fn read(self) -> (u32, bool, Option<String>) {
        (self.current_minutes_watched.unwrap_or(0), self.is_claimed.unwrap_or(false), self.claim_id)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCounted {
    id: String,
    #[serde(rename = "self")]
    account: Option<RawAccount>,
    time_based_drops: Vec<RawCountedDrop>,
}

#[derive(Deserialize)]
struct RawCountedDrop {
    id: String,
    #[serde(rename = "self")]
    progress: Option<RawProgress>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAward {
    id: String,
    last_awarded_at: String,
    total_count: Option<u32>,
}

const PICTURES: &str = "https://static-cdn.jtvnw.net/";

pub(crate) fn picture(address: Option<String>) -> String {
    address.filter(|a| a.starts_with(PICTURES)).unwrap_or_default()
}

pub(crate) fn site(address: Option<&str>) -> Option<String> {
    let url = reqwest::Url::parse(address?).ok()?;
    let twitch = url.host_str().is_none_or(|host| host == "twitch.tv" || host.ends_with(".twitch.tv"));
    (url.scheme() == "https" && !twitch).then(|| url.into())
}

pub(crate) fn seconds(time: &str) -> Option<i64> {
    time.parse::<jiff::Timestamp>().ok().map(|t| t.as_second())
}

impl RawCampaign {
    fn read(self) -> Option<Campaign> {
        let allow = self.allow.filter(|a| a.is_enabled != Some(false));
        let live = self.live_channels.unwrap_or_default().into_iter();
        Some(Campaign {
            starts_at: seconds(&self.start_at)?,
            ends_at: seconds(&self.end_at)?,
            linked: self.account.and_then(|a| a.is_account_connected),
            link_url: self.link_url,
            allowed: allow
                .and_then(|a| a.channels)
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.name.to_lowercase())
                .collect(),
            live: live
                .filter(|c| c.game_id.as_ref() == Some(&self.game.id) && c.drops_enabled != Some(false))
                .map(|c| Channel { id: c.id, login: c.login, viewers: c.viewers.unwrap_or(0) })
                .collect(),
            drops: self.time_based_drops.into_iter().map(RawDrop::read).collect::<Option<_>>()?,
            id: self.id,
            name: self.name,
            game: Game {
                id: self.game.id,
                name: self.game.display_name.or(self.game.name)?,
                slug: self.game.slug.unwrap_or_default(),
                cover: picture(self.game.cover),
            },
            event: false,
            places: Vec::new(),
            skip: false,
        })
    }
}

impl RawDrop {
    fn read(self) -> Option<TimedDrop> {
        let required = self.required_minutes_watched.unwrap_or(0);
        let (minutes, claimed, claim_id) = self.progress.map(RawProgress::read).unwrap_or_default();
        Some(TimedDrop {
            starts_at: seconds(&self.start_at)?,
            ends_at: seconds(&self.end_at)?,
            id: self.id,
            name: self.name,
            required,
            minutes,
            needs_sub: self.required_subs.unwrap_or(0) > 0,
            after: (self.precondition_drops.into_iter().flatten().map(|d| d.id))
                .chain(self.requires_drop_ids.into_iter().flatten())
                .collect(),
            rewards: (self.benefit_edges.into_iter().flatten().map(|e| e.benefit))
                .chain(self.rewards.into_iter().flatten())
                .map(|b| Reward {
                    id: b.id,
                    name: b.name.unwrap_or_default(),
                    badge: matches!(b.distribution_type.as_deref(), Some("BADGE" | "EMOTE")),
                    image: picture(b.image),
                    link: String::new(),
                })
                .collect(),
            claimed,
            claim_id,
            times: 1,
            every: 0,
            done: 0,
            opens: 0,
            wear: None,
            skip: false,
        })
    }
}

pub fn parse_list(body: &[u8]) -> Result<Vec<Campaign>> {
    let list: RawList = serde_json::from_slice(body).map_err(|_| Error::Data("campaign list"))?;
    let mut known = HashSet::new();
    let all: Vec<Campaign> = list
        .games
        .iter()
        .flat_map(|g| g.rewards.iter().map(move |raw| (g.cover.as_ref(), raw)))
        .chain(list.campaigns.iter().map(|raw| (None, raw)))
        .filter_map(|(cover, raw)| {
            let mut campaign = serde_json::from_str::<RawCampaign>(raw.get()).ok()?;
            campaign.game.cover = campaign.game.cover.or_else(|| cover.cloned());
            matches!(campaign.status.as_deref(), Some("ACTIVE" | "UPCOMING")).then(|| campaign.read())?
        })
        .filter(|c| known.insert(c.id.clone()))
        .collect();
    if all.is_empty() { Err(Error::Data("campaign list")) } else { Ok(all) }
}

pub fn parse_inventory(data: &Value) -> Result<Inventory> {
    if !data.is_object() {
        return Err(Error::Data("inventory"));
    }
    let items = |key: &str| data[key].as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(Inventory {
        campaigns: items("dropCampaignsInProgress")
            .iter()
            .filter_map(|c| RawCampaign::deserialize(c).ok()?.read())
            .collect(),
        awards: items("gameEventDrops")
            .iter()
            .filter_map(|a| {
                let a = RawAward::deserialize(a).ok()?;
                Some((a.id, Award { at: seconds(&a.last_awarded_at)?, count: a.total_count.unwrap_or(1) }))
            })
            .collect(),
    })
}

pub fn merge(mut list: Vec<Campaign>, inventory: &Inventory, links: &HashMap<String, bool>) -> Vec<Campaign> {
    let mut uses: HashMap<String, u32> = HashMap::new();
    for drop in list.iter().flat_map(|c| &c.drops) {
        for reward in drop.rewards.iter().filter(|r| inventory.awarded(r, drop)) {
            *uses.entry(reward.id.clone()).or_default() += 1;
        }
    }
    for campaign in &mut list {
        if campaign.event {
            if let Some(known) = inventory.campaigns.iter().find(|c| c.id == campaign.id) {
                *campaign = known.clone();
            }
            continue;
        }
        campaign.linked = links.get(&campaign.id).copied();
        match inventory.campaigns.iter().find(|c| c.id == campaign.id) {
            Some(known) => {
                campaign.linked = known.linked.or(campaign.linked);
                for drop in &mut campaign.drops {
                    if let Some(k) = known.drops.iter().find(|k| k.id == drop.id) {
                        (drop.minutes, drop.claimed, drop.claim_id) = (k.minutes, k.claimed, k.claim_id.clone());
                    }
                }
            }
            None => {
                for drop in &mut campaign.drops {
                    drop.claimed = !drop.rewards.is_empty()
                        && drop.rewards.iter().all(|r| uses.get(&r.id) == Some(&1) && inventory.awarded(r, drop));
                }
            }
        }
    }
    for known in &inventory.campaigns {
        if !list.iter().any(|c| c.id == known.id) {
            let mut campaign = known.clone();
            if campaign.game.slug.is_empty()
                && let Some(same) = list.iter().find(|c| c.game.id == campaign.game.id)
            {
                campaign.game.slug = same.game.slug.clone();
            }
            list.push(campaign);
        }
    }
    let mut links: HashMap<String, bool> = HashMap::new();
    for campaign in &list {
        if let Some(linked) = campaign.linked {
            *links.entry(campaign.game.id.clone()).or_default() |= linked;
        }
    }
    for campaign in list.iter_mut().filter(|c| !c.event) {
        campaign.linked = campaign.linked.or_else(|| links.get(&campaign.game.id).copied());
    }
    list
}

impl TimedDrop {
    pub fn key(&self) -> String {
        if self.times > 1 { format!("{}#{}", self.id, self.done) } else { self.id.clone() }
    }

    pub fn take(&mut self) {
        self.done += 1;
        (self.claimed, self.claim_id) = (self.done >= self.times, None);
        if !self.claimed {
            self.minutes = 0;
        }
    }

    pub fn closes(&self) -> i64 {
        self.ends_at - self.later()
    }

    fn later(&self) -> i64 {
        i64::from(self.times.saturating_sub(self.done + 1)) * self.every
    }

    pub fn image(&self) -> &str {
        self.rewards.first().map_or("", |r| r.image.as_str())
    }

    pub fn full(&self) -> bool {
        self.minutes >= self.required
    }

    fn started(&self) -> bool {
        self.done > 0 || self.minutes > 0 || (1..UNKNOWN).contains(&self.opens)
    }

    pub fn ready(&self) -> bool {
        self.wear.as_ref().is_none_or(|w| w.on)
    }

    pub fn free(&self) -> bool {
        !self.rewards.is_empty() && self.rewards.iter().all(|r| r.badge)
    }
}

impl Campaign {
    pub fn timed(&self) -> impl Iterator<Item = &TimedDrop> {
        self.drops.iter().filter(|d| d.required > 0 && !d.needs_sub)
    }

    pub fn free(&self) -> bool {
        self.event || (self.timed().next().is_some() && self.timed().all(TimedDrop::free))
    }

    pub fn spots(&self) -> &[Game] {
        if self.places.is_empty() { std::slice::from_ref(&self.game) } else { &self.places }
    }

    pub fn closes(&self, now: i64) -> i64 {
        self.ends_at - self.days(now)
    }

    fn days(&self, now: i64) -> i64 {
        let mut open: Vec<&TimedDrop> = self.timed().filter(|d| !d.claimed && !d.skip && d.ready()).collect();
        open.sort_by_key(|d| !d.started());
        let (mut next, mut last) = (0, 0);
        for drop in open {
            let start = next + drop.later();
            if now + start + i64::from(self.need(drop)) * 60 <= self.ends_at {
                (next, last) = (start + drop.every, start);
            }
        }
        last
    }

    fn last(&self, drop: &TimedDrop, now: i64) -> i64 {
        drop.ends_at - drop.later().max(self.days(now))
    }

    pub fn waits(&self, now: i64) -> bool {
        self.drops.iter().any(|d| (now + 1..UNKNOWN).contains(&d.opens) && self.earnable(d, d.opens))
    }

    pub fn title(&self) -> String {
        let mut names: Vec<&str> = Vec::new();
        for drop in self.drops.iter().filter(|d| self.name == self.game.name && !d.claimed && d.ready()) {
            if !names.contains(&drop.name.as_str()) {
                names.push(&drop.name);
            }
        }
        if names.is_empty() { self.name.clone() } else { names.join(", ") }
    }

    pub fn spot(&self, game: &str) -> &Game {
        self.spots().iter().find(|g| g.id == game).unwrap_or(&self.game)
    }

    pub fn counts_in(&self, game: &str) -> bool {
        self.spots().iter().any(|g| g.id == game)
    }

    pub fn need(&self, drop: &TimedDrop) -> u32 {
        self.chain(drop, self.drops.len())
    }

    fn chain(&self, drop: &TimedDrop, depth: usize) -> u32 {
        let before = self.drops.iter().filter(|d| depth > 0 && !d.claimed && drop.after.contains(&d.id));
        drop.required.saturating_sub(drop.minutes) + before.map(|d| self.chain(d, depth - 1)).max().unwrap_or(0)
    }

    pub fn watch(&mut self, target: &TimedDrop, minutes: u32, at: i64) -> Vec<String> {
        let mut path = vec![target.id.clone()];
        for n in 0..self.drops.len() {
            let Some(drop) = path.get(n).and_then(|id| self.drops.iter().find(|d| d.id == *id)) else {
                break;
            };
            let before =
                self.drops.iter().filter(|d| !d.claimed && drop.after.contains(&d.id) && !path.contains(&d.id));
            path.extend(before.map(|d| d.id.clone()).collect::<Vec<_>>());
        }
        let early = |d: &TimedDrop| self.need(d) - d.required.saturating_sub(d.minutes);
        let early: HashMap<String, u32> = self.drops.iter().map(|d| (d.id.clone(), early(d))).collect();
        let waits: Vec<String> = self.drops.iter().filter(|d| !d.claimed).map(|d| d.id.clone()).collect();
        let mut done = Vec::new();
        for drop in self.drops.iter_mut().filter(|d| !d.claimed && d.required > 0) {
            let on_the_way = path.contains(&drop.id);
            let open = !drop.needs_sub && drop.ready() && drop.starts_at.max(drop.opens) <= at;
            if !on_the_way && (self.event || !open || drop.after.iter().any(|id| waits.contains(id))) {
                continue;
            }
            let gained = if on_the_way { minutes.saturating_sub(early[&drop.id]) } else { minutes };
            drop.minutes = drop.required.min(drop.minutes + gained);
            if drop.full() {
                done.push(drop.id.clone());
                drop.take();
                drop.opens = at + drop.every;
            }
        }
        done
    }

    pub fn next(&self, now: i64) -> Option<&TimedDrop> {
        self.drops.iter().filter(|d| self.earnable(d, now)).min_by_key(|d| self.need(d))
    }

    pub fn gives_way(&self, other: &Campaign, now: i64) -> bool {
        other.first_end(now) < self.first_end(now) && self.can_wait(other, now)
    }

    fn first_end(&self, now: i64) -> i64 {
        self.drops.iter().filter(|d| self.earnable(d, now)).map(|d| self.last(d, now)).min().unwrap_or(i64::MAX)
    }

    fn can_wait(&self, first: &Campaign, now: i64) -> bool {
        let whole = first.drops.iter().filter(|d| first.earnable(d, now)).map(|d| first.need(d)).max();
        let later = now + i64::from(whole.unwrap_or(0)) * 60;
        let fits = |d: &TimedDrop| later + i64::from(self.need(d)) * 60 <= self.last(d, now);
        self.drops.iter().filter(|d| self.earnable(d, now)).all(|d| self.earnable(d, later) && fits(d))
    }

    pub fn spare(&self, now: i64) -> i64 {
        let open = self.drops.iter().filter(|d| self.earnable(d, now));
        open.map(|d| (self.last(d, now) - now) / i64::from(self.need(d).max(1))).min().unwrap_or(i64::MAX)
    }

    fn busy(&self, now: i64) -> bool {
        self.event && self.timed().any(|d| d.started() && !d.claimed && d.ready() && (!d.skip || d.opens > now))
    }

    fn earnable(&self, drop: &TimedDrop, now: i64) -> bool {
        !drop.claimed
            && (drop.started() || !self.busy(now))
            && !drop.skip
            && drop.minutes < drop.required
            && !drop.needs_sub
            && drop.starts_at.max(drop.opens) <= now
            && drop.ready()
            && now + i64::from(self.need(drop)) * 60 <= drop.closes()
            && (self.linked != Some(false) || self.event || drop.free())
    }
}

pub const CLAIM_TIME: i64 = 24 * 60 * 60;

#[derive(Debug, Clone)]
pub struct Claim {
    pub claim_id: String,
    pub key: String,
    pub day: Option<(u32, u32)>,
    pub name: String,
    pub game: String,
    pub image: String,
    pub ends_at: i64,
    pub until: i64,
    pub held: bool,
    pub link_url: Option<String>,
}

pub fn claimable(inventory: &Inventory, now: i64) -> Vec<Claim> {
    let open = inventory.campaigns.iter().filter(|c| now < c.ends_at + CLAIM_TIME);
    open.flat_map(|c| c.drops.iter().map(move |d| (c, d)))
        .filter(|(_, d)| !d.claimed && d.minutes >= d.required)
        .filter_map(|(c, d)| {
            Some(Claim {
                claim_id: d.claim_id.clone()?,
                key: d.key(),
                day: (d.done + 1 < d.times).then_some((d.done + 1, d.times)),
                name: d.name.clone(),
                game: c.game.name.clone(),
                image: d.image().to_owned(),
                ends_at: c.ends_at,
                until: c.ends_at + CLAIM_TIME,
                held: c.linked == Some(false) && !d.free(),
                link_url: c.link_url.clone(),
            })
        })
        .collect()
}

pub fn moved(before: &[Campaign], after: &Inventory) -> Vec<String> {
    let far = |d: &TimedDrop| (d.done, d.minutes);
    let was = |drop: &str| before.iter().flat_map(|c| &c.drops).find(|d| d.id == drop).map_or((0, 0), far);
    let rose = |c: &&Campaign| c.drops.iter().any(|d| far(d) > was(&d.id));
    after.campaigns.iter().filter(rose).map(|c| c.id.clone()).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};

    pub(crate) const LIST: &[u8] = include_bytes!("../tests/fixtures/campaign-list.json");
    pub(crate) const COPY: &[u8] = include_bytes!("../tests/fixtures/campaign-copy.json");
    const INVENTORY: &[u8] = include_bytes!("../tests/fixtures/inventory.json");
    static NOW: std::sync::LazyLock<i64> = std::sync::LazyLock::new(|| at("2026-12-19T00:00:00Z"));

    fn at(s: &str) -> i64 {
        s.parse::<jiff::Timestamp>().unwrap().as_second()
    }
    pub(crate) fn named<'a>(all: &'a [Campaign], name: &str) -> &'a Campaign {
        all.iter().find(|c| c.name == name).unwrap()
    }
    fn inventory() -> Inventory {
        parse_inventory(&serde_json::from_slice(INVENTORY).unwrap()).unwrap()
    }
    fn all() -> Vec<Campaign> {
        merge(parse_list(LIST).unwrap(), &inventory(), &HashMap::new())
    }

    #[test]
    fn reads_the_list() {
        let l = parse_list(LIST).unwrap();
        assert_eq!(l.len(), 9);
        assert!(named(&l, "DbD: Terrifier").allowed.is_empty());
        assert_eq!(named(&l, "MCS Madden Bowl Tiebreaks").allowed, ["henry_773", "dez805", "cobo760", "jmhtv_"]);
        assert_eq!(named(&l, "Holidays in Atreia").drops.len(), 7);
    }
    #[test]
    fn the_copy_says_the_same_as_the_list() {
        let mut list = parse_list(LIST).unwrap();
        list.iter_mut().for_each(|c| c.live.clear());
        assert_eq!(format!("{list:#?}"), format!("{:#?}", parse_list(COPY).unwrap()));
    }
    #[test]
    fn announced_campaigns_are_known_and_wait_for_their_start() {
        let mut v: Value = serde_json::from_slice(LIST).unwrap();
        let soon = &mut v["games"][0]["rewards"][0];
        let (id, start) = (soon["id"].as_str().unwrap().to_owned(), "2026-12-20T10:00:00Z");
        (soon["status"], soon["startAt"]) = (json!("UPCOMING"), json!(start));
        for drop in soon["timeBasedDrops"].as_array_mut().unwrap() {
            drop["startAt"] = json!(start);
        }
        let all = parse_list(v.to_string().as_bytes()).unwrap();
        let soon = all.iter().find(|c| c.id == id).unwrap();
        assert_eq!((all.len(), soon.starts_at), (9, at(start)));
        assert!(soon.next(*NOW).is_none() && soon.next(at(start)).is_some());
    }
    #[test]
    fn a_reward_of_an_announced_campaign_does_not_hide_that_you_have_it() {
        let mut list = parse_list(LIST).unwrap();
        let mine = list.iter().position(|c| c.name == "Drop Rush: Season 25").unwrap();
        let mut soon = list[mine].clone();
        soon.id = "soon".into();
        for drop in &mut soon.drops {
            (drop.starts_at, drop.ends_at) = (*NOW + 3600, *NOW + 7200);
        }
        list.push(soon);
        let a = merge(list, &inventory(), &HashMap::new());
        assert!(named(&a, "Drop Rush: Season 25").drops[0].claimed);
        assert!(a.last().unwrap().drops.iter().all(|d| !d.claimed));
    }
    #[test]
    fn one_broken_campaign_does_not_lose_the_others() {
        let mut v: Value = serde_json::from_slice(LIST).unwrap();
        v["games"][0]["rewards"][0]["endAt"] = json!("soon");
        assert_eq!(parse_list(v.to_string().as_bytes()).unwrap().len(), 8);
        assert!(parse_list(b"<html>").is_err());
    }
    #[test]
    fn inventory_decides_progress_and_finished_drops() {
        let a = all();
        let d = &named(&a, "DbD: Terrifier").drops;
        assert_eq!(
            d.iter().map(|d| (d.minutes, d.claimed)).collect::<Vec<_>>(),
            [(60, true), (75, false), (75, false)]
        );
        let r: Vec<bool> = named(&a, "Drop Rush: Season 25").drops.iter().map(|d| d.claimed).collect();
        assert_eq!(r, [true, false, false, false]);
        assert!(named(&a, "DrDynastic 12/18/26").drops.iter().all(|d| !d.claimed));
    }
    #[test]
    fn link_state_carries_over_to_the_same_game() {
        assert_eq!(named(&all(), "MCS Madden Bowl Tiebreaks").linked, Some(false));
        assert_eq!(named(&all(), "Holidays in Atreia").linked, None);
    }
    #[test]
    fn what_channels_say_about_links_fills_the_gaps() {
        let list = parse_list(LIST).unwrap();
        let id = |name| named(&list, name).id.clone();
        let links = HashMap::from([(id("Holidays in Atreia"), true), (id("DbD: Terrifier"), false)]);
        let before = named(&all(), "DbD: Terrifier").linked;
        let a = merge(list.clone(), &inventory(), &links);
        assert_eq!(named(&a, "Holidays in Atreia").linked, Some(true));
        assert_eq!((before, named(&a, "DbD: Terrifier").linked), (Some(true), Some(true)));
    }
    #[test]
    fn rewards_of_a_game_that_is_not_linked_wait_unless_they_are_badges() {
        let mut i = inventory();
        let full = i.campaigns.iter().position(|c| c.name == "DbD: Terrifier").unwrap();
        i.campaigns[full].linked = Some(false);
        i.campaigns[full].drops[0].claimed = false;
        i.campaigns[full].drops[0].claim_id = Some("second".into());
        let held = |i: &Inventory| claimable(i, *NOW).iter().find(|c| c.claim_id == "second").unwrap().held;
        assert!(held(&i));
        i.campaigns[full].drops[0].rewards.iter_mut().for_each(|r| r.badge = true);
        assert!(!held(&i));
        i.campaigns[full].drops[0].rewards.iter_mut().for_each(|r| r.badge = false);
        i.campaigns[full].linked = Some(true);
        assert!(!held(&i));
    }
    #[test]
    fn spare_time_is_counted_per_minute_to_watch() {
        let mut c = named(&parse_list(LIST).unwrap(), "DbD: Terrifier").clone();
        c.drops.truncate(1);
        c.drops[0].ends_at = *NOW + 3 * 3600;
        c.drops[0].required = 60;
        assert_eq!(c.spare(*NOW), 180);
        c.drops[0].minutes = 30;
        assert_eq!(c.spare(*NOW), 360);
        c.drops[0].claimed = true;
        assert_eq!(c.spare(*NOW), i64::MAX);
    }
    #[test]
    fn knows_what_can_be_earned() {
        let a = all();
        let can: Vec<&str> = a.iter().filter(|c| c.next(*NOW).is_some()).map(|c| c.name.as_str()).collect();
        assert_eq!(
            can,
            [
                "DbD: Terrifier",
                "Drop Rush: Season 25",
                "Holidays in Atreia",
                "DrDynastic 12/18/26",
                "Affiliate12/18/26"
            ]
        );
        assert!(named(&a, "DrDynastic 12/18/26").next(at("2026-12-19T13:50:00Z")).is_none());
    }
    #[test]
    fn a_chained_drop_needs_the_time_of_the_ones_before_it() {
        let mut c = named(&parse_list(LIST).unwrap(), "DbD: Terrifier").clone();
        c.drops[1].after = vec![c.drops[0].id.clone()];
        assert_eq!(c.need(&c.drops[1]), 240);
    }
    #[test]
    fn full_drops_are_not_watched_for() {
        let mut c = named(&parse_list(LIST).unwrap(), "DbD: Terrifier").clone();
        c.drops[0].minutes = c.drops[0].required;
        assert_eq!(c.next(*NOW).unwrap().id, c.drops[1].id);
        c.drops.truncate(1);
        assert!(c.next(*NOW).is_none());
    }
    #[test]
    fn claims_cover_every_campaign_until_a_day_after_its_end() {
        let mut i = inventory();
        let full = i.campaigns.iter().position(|c| c.name == "DbD: Terrifier").unwrap();
        i.campaigns[full].drops[0].claimed = false;
        i.campaigns[full].drops[0].claim_id = Some("second".into());
        let end = i.campaigns[full].ends_at;
        let ids = |now| claimable(&i, now).into_iter().map(|c| c.claim_id).collect::<Vec<_>>();
        assert!(ids(end + 86_000).contains(&"second".to_string()));
        assert!(!ids(end + 87_000).contains(&"second".to_string()));
        assert_eq!(claimable(&inventory(), *NOW).len(), 1);
    }
    #[test]
    fn a_short_answer_updates_the_minutes() {
        let (known, mut i) = (all(), inventory());
        let (running, fresh) = (&named(&known, "DbD: Terrifier").clone(), &named(&known, "Holidays in Atreia").clone());
        let drop = |d: &TimedDrop, minutes: u32, claimed: bool| json!({"id": d.id, "self": {"currentMinutesWatched": minutes, "isClaimed": claimed, "dropInstanceID": "claim"}});
        let answer = json!({"dropCampaignsInProgress": [
            {"id": running.id, "self": {"isAccountConnected": false}, "timeBasedDrops": [drop(&running.drops[1], 77, true), {"id": running.drops[2].id, "self": null}]},
            {"id": fresh.id, "self": null, "timeBasedDrops": [drop(&fresh.drops[0], 1, false)]},
            {"id": "never heard of", "self": null, "timeBasedDrops": []}, {"broken": 1}]});
        let before = i.campaigns.len();
        i.update(&answer, &known);
        let c = named(&i.campaigns, "DbD: Terrifier");
        assert_eq!((c.linked, c.drops[1].minutes, c.drops[1].claimed, c.drops[2].minutes), (Some(false), 77, true, 75));
        assert_eq!(c.drops[1].claim_id.as_deref(), Some("claim"));
        assert_eq!((named(&i.campaigns, "Holidays in Atreia").drops[0].minutes, i.campaigns.len()), (1, before + 1));
        assert_eq!(moved(&known, &i), [running.id.clone(), fresh.id.clone()]);
        i.update(&json!(null), &known);
        assert_eq!(i.campaigns.len(), before + 1);
    }
    #[test]
    fn finds_campaigns_that_moved() {
        let (before, mut after) = (all(), inventory());
        assert!(moved(&before, &after).is_empty());
        after.campaigns[0].drops[2].minutes += 10;
        assert_eq!(moved(&before, &after), [after.campaigns[0].id.clone()]);
    }
    #[test]
    fn pictures_only_come_from_twitch() {
        let l = parse_list(LIST).unwrap();
        assert!(l.iter().all(|c| c.game.cover.starts_with("https://static-cdn.jtvnw.net/ttv-boxart/")));
        assert!(l.iter().flat_map(|c| &c.drops).flat_map(|d| &d.rewards).all(|r| r.image.starts_with(PICTURES)));
        for other in [
            "http://static-cdn.jtvnw.net/a.png",
            "https://evil.example/a.png",
            "https://static-cdn.jtvnw.net.evil.example/",
        ] {
            assert_eq!(picture(Some(other.into())), "");
        }
    }
}

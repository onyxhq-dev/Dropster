use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::error::{Error, Result};
use crate::event::UNKNOWN;
use crate::miner::is_login;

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
    pub ball: Option<String>,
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
    #[serde(borrow)]
    campaigns: Vec<&'a RawValue>,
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
    kind: Option<String>,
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
        let minutes = self.current_minutes_watched.unwrap_or(0).min(MOST_MINUTES);
        (minutes, self.is_claimed.unwrap_or(false), self.claim_id)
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
const HOSTS: [&str; 3] = [PICTURES, "https://ext.cdn.kick.com/", "https://files.kick.com/"];
pub const MOST_CAMPAIGNS: usize = 2000;
pub const MOST_LISTED: usize = 5 * MOST_CAMPAIGNS;
pub const MOST_DROPS: usize = 500;
pub const MOST_MINUTES: u32 = 100_000;
const MOST_LIVE: usize = 100;

pub(crate) const LONGEST_NAME: usize = 300;
pub(crate) const LONGEST_ID: usize = 200;
const LONGEST_ADDRESS: usize = 500;
const MOST_AFTER: usize = 10;

pub(crate) fn label(name: &str) -> String {
    name.chars().take(LONGEST_NAME).map(|c| if c.is_control() { ' ' } else { c }).collect()
}

pub(crate) fn picture(address: Option<String>) -> String {
    let plain = |a: &String| a.len() <= LONGEST_ADDRESS && a.bytes().all(|b| b.is_ascii_graphic());
    address.filter(|a| HOSTS.iter().any(|host| a.starts_with(host)) && plain(a)).unwrap_or_default()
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
        if self.time_based_drops.len() > MOST_DROPS || self.id.len().max(self.game.id.len()) > LONGEST_ID {
            return None;
        }
        let allow = self.allow.filter(|a| a.is_enabled != Some(false));
        let live = self.live_channels.unwrap_or_default().into_iter();
        let here = |c: &RawLive| c.game_id.as_ref() == Some(&self.game.id) && c.drops_enabled != Some(false);
        let mut live: Vec<Channel> = live
            .filter(|c| here(c) && is_login(&c.login))
            .map(|c| Channel { id: c.id, login: c.login, viewers: c.viewers.unwrap_or(0) })
            .collect();
        if live.len() > MOST_LIVE {
            live.sort_by_key(|c| std::cmp::Reverse(c.viewers));
            live.truncate(MOST_LIVE);
        }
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
                .filter(|name| is_login(name))
                .collect(),
            live,
            drops: self.time_based_drops.into_iter().map(RawDrop::read).collect::<Option<_>>()?,
            id: self.id,
            name: label(&self.name),
            game: Game {
                id: self.game.id,
                name: label(&self.game.display_name.or(self.game.name)?),
                slug: self.game.slug.filter(|slug| slug.len() <= LONGEST_NAME).unwrap_or_default(),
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
        let required = self.required_minutes_watched.unwrap_or(0).min(MOST_MINUTES);
        let (minutes, claimed, claim_id) = self.progress.map(RawProgress::read).unwrap_or_default();
        let after: Vec<String> = (self.precondition_drops.into_iter().flatten().map(|d| d.id))
            .chain(self.requires_drop_ids.into_iter().flatten())
            .collect();
        if after.len() > MOST_AFTER || after.iter().chain([&self.id]).any(|id| id.len() > LONGEST_ID) {
            return None;
        }
        Some(TimedDrop {
            starts_at: seconds(&self.start_at)?,
            ends_at: seconds(&self.end_at)?,
            id: self.id,
            name: label(&self.name),
            required,
            minutes,
            needs_sub: self.required_subs.unwrap_or(0) > 0,
            ball: None,
            after,
            rewards: (self.benefit_edges.into_iter().flatten().map(|e| e.benefit))
                .chain(self.rewards.into_iter().flatten())
                .map(|b| Reward {
                    id: b.id,
                    name: label(&b.name.unwrap_or_default()),
                    badge: matches!(b.kind.or(b.distribution_type).as_deref(), Some("BADGE" | "EMOTE" | "UNKNOWN")),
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
    let (mut known, mut junk) = (HashSet::new(), 0);
    let all: Vec<Campaign> = list
        .campaigns
        .iter()
        .map(|raw| serde_json::from_str::<RawCampaign>(raw.get()).ok())
        .take_while(|campaign| {
            junk += usize::from(campaign.is_none());
            junk <= MOST_LISTED
        })
        .flatten()
        .filter_map(|campaign| {
            matches!(campaign.status.as_deref(), Some("ACTIVE" | "UPCOMING")).then(|| campaign.read())?
        })
        .filter(|c| known.insert(c.id.clone()))
        .take(MOST_LISTED)
        .collect();
    if all.is_empty() { Err(Error::Data("campaign list")) } else { Ok(all) }
}

pub fn keep(mut list: Vec<Campaign>, first: impl Fn(&Campaign) -> bool) -> Vec<Campaign> {
    if list.len() <= MOST_CAMPAIGNS {
        return list;
    }
    let mut room = [MOST_CAMPAIGNS; 2];
    let mut take = |c: &Campaign, wanted: bool| {
        let room = &mut room[usize::from(c.event)];
        let taken = wanted && *room > 0;
        *room -= usize::from(taken);
        taken
    };
    let ahead: Vec<bool> = list.iter().map(|c| take(c, first(c))).collect();
    let mut ahead = ahead.into_iter();
    list.retain(|c| ahead.next() == Some(true) || take(c, true));
    list
}

pub fn cut(list: &[Campaign]) -> Option<String> {
    let events = list.iter().filter(|c| c.event).count();
    let most = events.max(list.len() - events);
    (most > MOST_CAMPAIGNS).then(|| format!("The list has {most} campaigns, each account keeps {MOST_CAMPAIGNS}"))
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
    let mut mine: HashMap<&str, &Campaign> = HashMap::new();
    for known in &inventory.campaigns {
        mine.entry(&known.id).or_insert(known);
    }
    for campaign in &mut list {
        if campaign.event {
            if let Some(known) = mine.get(campaign.id.as_str()) {
                *campaign = (*known).clone();
            }
            continue;
        }
        campaign.linked = links.get(&campaign.id).copied();
        match mine.get(campaign.id.as_str()) {
            Some(known) => {
                campaign.linked = known.linked.or(campaign.linked);
                if known.link_url.is_some() {
                    campaign.link_url = known.link_url.clone();
                }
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
    let mut listed: HashSet<String> = list.iter().map(|c| c.id.clone()).collect();
    let mut slugs: HashMap<String, String> = HashMap::new();
    for campaign in &list {
        slugs.entry(campaign.game.id.clone()).or_insert_with(|| campaign.game.slug.clone());
    }
    for known in &inventory.campaigns {
        if listed.insert(known.id.clone()) {
            let mut campaign = known.clone();
            if campaign.game.slug.is_empty()
                && let Some(same) = slugs.get(&campaign.game.id)
            {
                campaign.game.slug = same.clone();
            }
            slugs.entry(campaign.game.id.clone()).or_insert_with(|| campaign.game.slug.clone());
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
        self.done = self.done.saturating_add(1);
        (self.claimed, self.claim_id) = (self.done >= self.times, None);
        if !self.claimed {
            self.minutes = 0;
        }
    }

    pub fn take_all(&mut self, claimed: &BTreeMap<String, i64>) {
        while !self.claimed && claimed.contains_key(&self.key()) {
            self.take();
        }
    }

    pub fn closes(&self) -> i64 {
        self.ends_at - self.later()
    }

    fn later(&self) -> i64 {
        i64::from(self.times.saturating_sub(self.done.saturating_add(1))).saturating_mul(self.every)
    }

    pub fn image(&self) -> &str {
        self.rewards.first().map_or("", |r| r.image.as_str())
    }

    fn left(&self) -> u32 {
        self.required.saturating_sub(self.minutes)
    }

    pub fn full(&self) -> bool {
        self.minutes >= self.required
    }

    pub fn started(&self) -> bool {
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
        self.ends_at - self.days(&self.chains(), now)
    }

    fn days(&self, chains: &Chains, now: i64) -> i64 {
        let mut open: Vec<&TimedDrop> = self.timed().filter(|d| !d.claimed && !d.skip && d.ready()).collect();
        open.sort_by_key(|d| !d.started());
        let (mut next, mut last) = (0i64, 0);
        for drop in open {
            let start = next.saturating_add(drop.later());
            if now.saturating_add(start) + i64::from(whole(chains, drop)) * 60 <= self.ends_at {
                (next, last) = (start.saturating_add(drop.every), start);
            }
        }
        last
    }

    pub fn waits(&self, now: i64) -> bool {
        let chains = self.chains();
        let later = |d: &&TimedDrop| (now + 1..UNKNOWN).contains(&d.opens);
        self.drops.iter().filter(later).any(|d| self.earnable(&chains, self.busy(d.opens), d, d.opens))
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
        whole(&self.chains(), drop)
    }

    pub fn needs(&self) -> Vec<u32> {
        let chains = self.chains();
        self.drops.iter().map(|d| whole(&chains, d)).collect()
    }

    fn chains(&self) -> Chains<'_> {
        #[cfg(test)]
        tests::BUILT.with(|b| b.set(b.get() + self.drops.len()));
        let mut open: HashMap<&str, Vec<&TimedDrop>> = HashMap::new();
        for drop in self.drops.iter().filter(|d| !d.claimed) {
            open.entry(&drop.id).or_default().push(drop);
        }
        let of = |id: &str| open.get(id).into_iter().flatten().copied();
        let mut chains: Chains = HashMap::new();
        let mut path: Vec<&str> = open.keys().copied().collect();
        while let Some(&id) = path.last() {
            match chains.get(id) {
                None => {
                    chains.insert(id, None);
                    let before = of(id).flat_map(|d| &d.after).map(String::as_str);
                    path.extend(before.filter(|b| open.contains_key(b) && !chains.contains_key(b)));
                }
                Some(known) => {
                    if known.is_none() {
                        let longest = of(id).map(|d| whole(&chains, d)).max();
                        chains.insert(id, Some(longest.unwrap_or(0)));
                    }
                    path.pop();
                }
            }
        }
        chains
    }

    pub fn watch(&mut self, target: &TimedDrop, minutes: u32, at: i64) -> Vec<String> {
        let chains = self.chains();
        let mut first: HashMap<&str, &TimedDrop> = HashMap::new();
        for drop in &self.drops {
            first.entry(&drop.id).or_insert(drop);
        }
        let mut path: HashSet<&str> = HashSet::from([target.id.as_str()]);
        let mut ahead = vec![target.id.as_str()];
        while let Some(id) = ahead.pop() {
            for before in first.get(id).into_iter().flat_map(|d| &d.after) {
                if chains.contains_key(before.as_str()) && path.insert(before) {
                    ahead.push(before);
                }
            }
        }
        let path: HashSet<String> = path.into_iter().map(str::to_owned).collect();
        let early: HashMap<String, u32> = self.drops.iter().map(|d| (d.id.clone(), before(&chains, d))).collect();
        let waits: HashSet<String> = chains.into_keys().map(str::to_owned).collect();
        let mut done = Vec::new();
        for drop in self.drops.iter_mut().filter(|d| !d.claimed && d.required > 0) {
            let on_the_way = path.contains(&drop.id);
            let open = !drop.needs_sub && drop.ready() && drop.starts_at.max(drop.opens) <= at;
            if !on_the_way && (self.event || !open || drop.after.iter().any(|id| waits.contains(id))) {
                continue;
            }
            let early = early.get(&drop.id).copied().unwrap_or(0);
            let gained = if on_the_way { minutes.saturating_sub(early) } else { minutes };
            drop.minutes = drop.required.min(drop.minutes.saturating_add(gained));
            if drop.full() {
                done.push(drop.id.clone());
                drop.take();
                drop.opens = at.saturating_add(drop.every);
            }
        }
        done
    }

    pub fn next(&self, now: i64) -> Option<&TimedDrop> {
        let chains = self.chains();
        self.open(&chains, now).min_by_key(|d| whole(&chains, d))
    }

    pub fn patience(&self, now: i64) -> Patience {
        let chains = self.chains();
        let lasts: Vec<(&TimedDrop, i64)> = self.lasts(&chains, now).collect();
        let room = |(d, last): &(&TimedDrop, i64)| last.saturating_sub(i64::from(whole(&chains, d)) * 60);
        Patience {
            ends: lasts.iter().map(|(_, last)| *last).min().unwrap_or(i64::MAX),
            room: lasts.iter().map(room).min().unwrap_or(i64::MAX),
        }
    }

    #[cfg(test)]
    pub(crate) fn gave_way(&self, other: &Campaign, now: i64) -> bool {
        other.first_end(now) < self.first_end(now) && self.can_wait(other, now)
    }

    fn open<'a, 'b>(&'a self, chains: &'b Chains, now: i64) -> impl Iterator<Item = &'a TimedDrop> + 'b
    where
        'a: 'b,
    {
        let busy = self.busy(now);
        self.drops.iter().filter(move |d| self.earnable(chains, busy, d, now))
    }

    fn lasts<'a, 'b>(&'a self, chains: &'b Chains, now: i64) -> impl Iterator<Item = (&'a TimedDrop, i64)> + 'b
    where
        'a: 'b,
    {
        let days = self.days(chains, now);
        self.open(chains, now).map(move |d| (d, d.ends_at - d.later().max(days)))
    }

    #[cfg(test)]
    fn first_end(&self, now: i64) -> i64 {
        self.lasts(&self.chains(), now).map(|(_, last)| last).min().unwrap_or(i64::MAX)
    }

    #[cfg(test)]
    fn can_wait(&self, first: &Campaign, now: i64) -> bool {
        let (chains, other) = (self.chains(), first.chains());
        let longest = first.open(&other, now).map(|d| whole(&other, d)).max();
        let later = now + i64::from(longest.unwrap_or(0)) * 60;
        let busy = self.busy(later);
        let fits = |d: &TimedDrop, last: i64| later + i64::from(whole(&chains, d)) * 60 <= last;
        self.lasts(&chains, now).all(|(d, last)| self.earnable(&chains, busy, d, later) && fits(d, last))
    }

    pub fn spare(&self, now: i64) -> i64 {
        let chains = self.chains();
        let spare = |(d, last): (&TimedDrop, i64)| (last - now) / i64::from(whole(&chains, d).max(1));
        self.lasts(&chains, now).map(spare).min().unwrap_or(i64::MAX)
    }

    fn busy(&self, now: i64) -> bool {
        self.event && self.timed().any(|d| d.started() && !d.claimed && d.ready() && (!d.skip || d.opens > now))
    }

    fn earnable(&self, chains: &Chains, busy: bool, drop: &TimedDrop, now: i64) -> bool {
        !drop.claimed
            && (drop.started() || !busy)
            && !drop.skip
            && drop.minutes < drop.required
            && !drop.needs_sub
            && drop.starts_at.max(drop.opens) <= now
            && drop.ready()
            && now + i64::from(whole(chains, drop)) * 60 <= drop.closes()
            && (self.linked != Some(false) || self.event || drop.free())
    }
}

pub struct Patience {
    ends: i64,
    room: i64,
}

impl Patience {
    pub fn gives_way(&self, other: &Campaign, now: i64) -> bool {
        let chains = other.chains();
        let first = other.lasts(&chains, now).map(|(_, last)| last).min().unwrap_or(i64::MAX);
        let longest = other.open(&chains, now).map(|d| whole(&chains, d)).max();
        let later = now + i64::from(longest.unwrap_or(0)) * 60;
        first < self.ends && later <= self.room
    }
}

type Chains<'a> = HashMap<&'a str, Option<u32>>;

fn before(chains: &Chains, drop: &TimedDrop) -> u32 {
    drop.after.iter().filter_map(|id| chains.get(id.as_str()).copied().flatten()).max().unwrap_or(0)
}

fn whole(chains: &Chains, drop: &TimedDrop) -> u32 {
    drop.left().saturating_add(before(chains, drop))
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
                day: (d.done < d.times.saturating_sub(1)).then(|| (d.done + 1, d.times)),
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
    let mut was: HashMap<&str, (u32, u32)> = HashMap::new();
    for drop in before.iter().flat_map(|c| &c.drops) {
        was.entry(&drop.id).or_insert(far(drop));
    }
    let rose = |c: &&Campaign| c.drops.iter().any(|d| far(d) > was.get(d.id.as_str()).copied().unwrap_or((0, 0)));
    after.campaigns.iter().filter(rose).map(|c| c.id.clone()).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};

    pub(crate) const LIST: &[u8] = include_bytes!("../tests/fixtures/campaign-list.json");
    const INVENTORY: &[u8] = include_bytes!("../tests/fixtures/inventory.json");
    static NOW: std::sync::LazyLock<i64> = std::sync::LazyLock::new(|| at("2026-12-19T00:00:00Z"));

    thread_local! {
        pub(crate) static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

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
    fn badges_and_emotes_need_no_link_and_the_list_calls_emotes_unknown() {
        for (kind, free) in [("BADGE", true), ("EMOTE", true), ("UNKNOWN", true), ("IN_GAME_ITEM", false)] {
            let mut v: Value = serde_json::from_slice(LIST).unwrap();
            v["campaigns"][0]["drops"][0]["rewards"][0]["kind"] = json!(kind);
            let all = parse_list(v.to_string().as_bytes()).unwrap();
            assert_eq!(all[0].drops[0].rewards[0].badge, free, "{kind}");
        }
    }
    #[test]
    fn a_reward_may_name_its_kind_in_both_ways_or_in_one() {
        for (names, free) in [
            (json!({"kind": "EMOTE", "distributionType": "EMOTE"}), true),
            (json!({"kind": "UNKNOWN", "distributionType": null}), true),
            (json!({"kind": "IN_GAME_ITEM", "distributionType": "DIRECT_ENTITLEMENT"}), false),
            (json!({"kind": "BADGE"}), true),
            (json!({"distributionType": "BADGE"}), true),
            (json!({"distributionType": "DIRECT_ENTITLEMENT"}), false),
            (json!({}), false),
        ] {
            let mut v: Value = serde_json::from_slice(LIST).unwrap();
            let reward = v["campaigns"][0]["drops"][0]["rewards"][0].as_object_mut().unwrap();
            reward.retain(|key, _| key != "kind" && key != "distributionType");
            reward.extend(names.as_object().unwrap().clone());
            let all = parse_list(v.to_string().as_bytes()).unwrap();
            assert_eq!((all.len(), all[0].drops[0].rewards[0].badge), (9, free), "{names}");
        }
    }
    #[test]
    fn announced_campaigns_are_known_and_wait_for_their_start() {
        let mut v: Value = serde_json::from_slice(LIST).unwrap();
        let soon = &mut v["campaigns"][0];
        let (id, start) = (soon["id"].as_str().unwrap().to_owned(), "2026-12-20T10:00:00Z");
        (soon["status"], soon["startAt"]) = (json!("UPCOMING"), json!(start));
        for drop in soon["drops"].as_array_mut().unwrap() {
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
        v["campaigns"][0]["endAt"] = json!("soon");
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

    fn chained(drops: usize) -> Campaign {
        let mut c = named(&parse_list(LIST).unwrap(), "DbD: Terrifier").clone();
        let first = c.drops[0].clone();
        c.drops = (0..drops).map(|n| TimedDrop { id: format!("d{n}"), required: 10, ..first.clone() }).collect();
        c
    }
    #[test]
    fn many_drops_that_wait_for_all_earlier_ones_are_counted_at_once() {
        let mut c = chained(300);
        for (n, drop) in c.drops.iter_mut().enumerate() {
            drop.after = (0..n).map(|m| format!("d{m}")).collect();
        }
        assert_eq!((c.need(&c.drops[0]), c.need(&c.drops[7]), c.need(&c.drops[299])), (10, 80, 3000));
        assert_eq!(c.next(*NOW).unwrap().id, "d0");
        c.drops[298].claimed = true;
        c.drops[3].minutes = 4;
        assert_eq!(c.need(&c.drops[299]), 2986);
        let last = c.drops[299].clone();
        assert_eq!(c.watch(&last, 2986, *NOW).len(), 299);
    }
    #[test]
    fn drops_that_wait_for_each_other_do_not_hold_the_program() {
        let mut c = chained(80);
        for drop in &mut c.drops {
            drop.after = (0..80).map(|m| format!("d{m}")).collect();
        }
        assert!(c.drops.iter().all(|d| (10..=810).contains(&c.need(d))));
        let first = c.drops[0].clone();
        c.watch(&first, 5, *NOW);
        assert!(c.next(*NOW).is_some() && c.spare(*NOW) > 0 && !c.waits(*NOW));
    }
    #[test]
    fn huge_minutes_do_not_wrap() {
        let mut c = chained(3);
        for (n, drop) in c.drops.iter_mut().enumerate() {
            (drop.required, drop.after) = (u32::MAX - 5, (0..n).map(|m| format!("d{m}")).collect());
        }
        assert_eq!(c.need(&c.drops[2]), u32::MAX);
        c.drops[0].minutes = 7;
        let first = c.drops[0].clone();
        assert_eq!(c.watch(&first, u32::MAX, *NOW), ["d0"]);
        assert_eq!(c.drops[0].minutes, u32::MAX - 5);
        (c.drops[0].done, c.drops[0].times, c.drops[0].claim_id) = (u32::MAX, u32::MAX, Some("x".into()));
        c.drops[0].take();
        assert_eq!((c.drops[0].done, c.drops[0].closes()), (u32::MAX, c.drops[0].ends_at));
        let i = Inventory { campaigns: vec![c], awards: HashMap::new() };
        assert!(claimable(&i, *NOW).is_empty());
    }

    #[test]
    fn a_picture_address_is_plain_visible_text() {
        let good = "https://static-cdn.jtvnw.net/a/b-1_2.png?x=1";
        assert_eq!(picture(Some(good.into())), good);
        for odd in ["a\nb.png", "a b.png", "a\tb.png", "\u{e4}.png", "a\u{7f}.png", "a.png\r\nx: y"] {
            assert_eq!(picture(Some(format!("{PICTURES}{odd}"))), "", "{odd:?}");
        }
        let long = |length: usize| format!("{PICTURES}{}", "a".repeat(length - PICTURES.len()));
        assert_eq!((picture(Some(long(500))).len(), picture(Some(long(501))).len()), (500, 0));
    }

    fn changed(change: impl FnOnce(&mut Value)) -> Vec<Campaign> {
        let mut v: Value = serde_json::from_slice(LIST).unwrap();
        change(&mut v["campaigns"][0]);
        parse_list(v.to_string().as_bytes()).unwrap()
    }
    #[test]
    fn names_from_outside_are_cut_and_lose_their_control_characters() {
        let long = format!("A\nB\u{1b}]0;C\u{7}{}", "\u{e4}".repeat(5000));
        let all = changed(|c| {
            (c["name"], c["game"]["displayName"]) = (json!(long), json!(long));
            (c["drops"][0]["name"], c["drops"][0]["rewards"][0]["name"]) = (json!(long), json!(long));
            c["game"]["slug"] = json!("s".repeat(5000));
        });
        let (c, short) = (&all[0], format!("A B ]0;C {}", "\u{e4}".repeat(291)));
        assert_eq!(
            (&c.name, &c.game.name, &c.drops[0].name, &c.drops[0].rewards[0].name),
            (&short, &short, &short, &short)
        );
        assert_eq!((c.game.slug.as_str(), all.len()), ("", 9));
        assert_eq!(label("Pok\u{e9} Ball"), "Pok\u{e9} Ball");
    }
    #[test]
    fn minutes_from_outside_have_an_upper_limit() {
        let all = changed(|c| c["drops"][0]["requiredMinutes"] = json!(4_190_000_000u32));
        assert_eq!(all[0].drops[0].required, MOST_MINUTES);
        let mut v: Value = serde_json::from_slice(INVENTORY).unwrap();
        let drop = &mut v["dropCampaignsInProgress"][0]["timeBasedDrops"][0];
        (drop["requiredMinutesWatched"], drop["self"]["currentMinutesWatched"]) = (json!(u32::MAX), json!(u32::MAX));
        let drop = &parse_inventory(&v).unwrap().campaigns[0].drops[0];
        assert_eq!((drop.required, drop.minutes), (MOST_MINUTES, MOST_MINUTES));
    }
    #[test]
    fn a_campaign_with_far_too_many_drops_is_left_out() {
        let many = |n: usize| {
            changed(|c| {
                let drop = c["drops"][0].clone();
                let numbered = |n: usize| {
                    let mut drop = drop.clone();
                    drop["id"] = json!(n.to_string());
                    drop
                };
                c["drops"] = (0..n).map(numbered).collect();
            })
        };
        assert_eq!(
            (many(MOST_DROPS).len(), many(MOST_DROPS)[0].drops.len(), many(MOST_DROPS + 1).len()),
            (9, MOST_DROPS, 8)
        );
    }
    #[test]
    fn a_campaign_whose_drop_waits_for_far_too_many_others_is_left_out() {
        let waits = |n: usize| {
            changed(|c| c["drops"][0]["preconditionDrops"] = (0..n).map(|n| json!({"id": n.to_string()})).collect())
        };
        assert_eq!((waits(10).len(), waits(10)[0].drops[0].after.len(), waits(11).len()), (9, 10, 8));
    }
    #[test]
    fn channels_of_the_list_need_a_real_twitch_name() {
        let all = changed(|c| {
            let game = c["game"]["id"].clone();
            let live = |n: usize, login: &str| json!({"id": n.to_string(), "login": login, "viewers": n, "gameId": game, "dropsEnabled": true});
            let odd = ["two words", "line\nbreak", "\u{e4}bc", "", "a_name_that_is_far_too_long_for_twitch"];
            let names = odd.iter().copied().chain(["Good_One", "fine2"]);
            c["channels"] =
                json!({"isRestricted": true, "allowed": names.map(|n| json!({"login": n})).collect::<Vec<_>>()});
            let lives = odd.iter().map(|o| live(9999, o)).chain((0..150).map(|n| live(n, &format!("live{n}"))));
            c["liveChannels"] = lives.collect();
        });
        assert_eq!(all[0].allowed, ["good_one", "fine2"]);
        let live: Vec<&str> = all[0].live.iter().map(|c| c.login.as_str()).collect();
        assert_eq!((live.len(), live[0], live[99]), (100, "live149", "live50"));
    }

    #[test]
    fn the_link_page_that_twitch_names_wins_over_the_one_of_the_list() {
        let mut list = parse_list(LIST).unwrap();
        for c in &mut list {
            c.link_url = Some("https://other.example/link".into());
        }
        let mut mine = inventory();
        let own = named(&mine.campaigns, "DbD: Terrifier").link_url.clone();
        let bare = mine.campaigns.iter_mut().find(|c| c.name == "Madden 27 ZC 12/18").unwrap();
        bare.link_url = None;
        let a = merge(list, &mine, &HashMap::new());
        let link = |name| named(&a, name).link_url.as_deref();
        assert_eq!(
            (own.as_deref(), link("DbD: Terrifier")),
            (Some("https://account.bhvr.com/twitch/dbd"), own.as_deref())
        );
        assert_eq!(link("Madden 27 ZC 12/18"), Some("https://other.example/link"));
        assert_eq!(link("Holidays in Atreia"), Some("https://other.example/link"));
    }
    #[test]
    fn long_lists_and_long_inventories_are_joined_in_one_pass() {
        let list = parse_list(LIST).unwrap();
        let copies = |of: &Campaign| -> Vec<Campaign> {
            (0..30_000).map(|n| Campaign { id: format!("{}-{n}", of.id), ..of.clone() }).collect()
        };
        let (long, mine) = (copies(&list[0]), Inventory { campaigns: copies(&list[1]), awards: HashMap::new() });
        assert_eq!(merge(long, &mine, &HashMap::new()).len(), 60_000);
    }

    #[test]
    fn a_list_that_is_far_too_long_keeps_what_you_want_first_and_its_order() {
        let one = parse_list(LIST).unwrap().remove(0);
        let numbered = |n: usize, event: bool| Campaign { id: format!("{n}"), event, ..one.clone() };
        let long: Vec<Campaign> = (0..5000).map(|n| numbered(n, n % 2 == 1)).collect();
        assert_eq!(cut(&long).unwrap(), "The list has 2500 campaigns, each account keeps 2000");
        let wanted = |c: &Campaign| c.id.parse::<usize>().unwrap() >= 4990;
        let kept = keep(long, wanted);
        let ids: Vec<usize> = kept.iter().map(|c| c.id.parse().unwrap()).collect();
        assert_eq!((ids.len(), kept.iter().filter(|c| c.event).count()), (4000, 2000));
        assert!(ids.is_sorted() && (4990..5000).all(|n| ids.contains(&n)));
        assert_eq!((ids[0], ids[3989], ids.contains(&3990)), (0, 3989, false));
        let short: Vec<Campaign> = (0..2000).map(|n| numbered(n, false)).collect();
        assert_eq!((cut(&short), keep(short, |_| false).len()), (None, 2000));
        let all_wanted: Vec<Campaign> = (0..2600).map(|n| numbered(n, false)).collect();
        assert_eq!(keep(all_wanted, |_| true).last().unwrap().id, "1999");
    }
    #[test]
    fn a_list_never_holds_more_than_five_times_what_an_account_keeps() {
        let one = |n: usize| {
            json!({"id": n.to_string(), "name": "x", "status": "ACTIVE", "game": {"id": "g", "name": "G"},
            "startAt": "2026-12-01T00:00:00Z", "endAt": "2026-12-30T00:00:00Z", "drops": []})
        };
        let long = json!({"campaigns": (0..MOST_LISTED + 50).map(one).collect::<Vec<_>>()});
        assert_eq!(parse_list(long.to_string().as_bytes()).unwrap().len(), MOST_LISTED);
    }

    #[test]
    fn a_campaign_with_a_far_too_long_id_in_it_is_left_out() {
        let long = |n: usize| json!("i".repeat(n));
        for place in ["/id", "/game/id", "/drops/0/id"] {
            let read = |n: usize| changed(|c| *c.pointer_mut(place).unwrap() = long(n)).len();
            assert_eq!((read(LONGEST_ID), read(LONGEST_ID + 1)), (9, 8), "{place}");
        }
        let waits = |n: usize| changed(|c| c["drops"][0]["requiresDropIds"] = json!([long(n)])).len();
        assert_eq!((waits(LONGEST_ID), waits(LONGEST_ID + 1)), (9, 8));
    }

    #[test]
    fn a_list_is_read_no_further_after_very_many_entries_that_are_no_campaigns() {
        let v: Value = serde_json::from_slice(LIST).unwrap();
        let read = |junk: usize| {
            let list = format!("{{\"campaigns\":[{}{}]}}", "1,".repeat(junk), v["campaigns"][0]);
            parse_list(list.as_bytes()).map(|all| all.len()).ok()
        };
        assert_eq!((read(MOST_LISTED), read(MOST_LISTED + 1)), (Some(1), None));
    }
}

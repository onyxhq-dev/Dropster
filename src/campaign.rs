use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::error::{Error, Result};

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
    games: Vec<RawListGame<'a>>,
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
    #[serde(rename = "accountLinkURL")]
    link_url: Option<String>,
    allow: Option<RawAllow>,
    live_channels: Option<Vec<RawLive>>,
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
    #[serde(rename = "boxArtURL")]
    cover: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAllow {
    is_enabled: Option<bool>,
    channels: Option<Vec<RawAllowed>>,
}

#[derive(Deserialize)]
struct RawAllowed {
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
    required_minutes_watched: Option<u32>,
    required_subs: Option<u32>,
    precondition_drops: Option<Vec<RawId>>,
    benefit_edges: Option<Vec<RawEdge>>,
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
    distribution_type: Option<String>,
    #[serde(rename = "imageAssetURL")]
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

fn picture(address: Option<String>) -> String {
    address.filter(|a| a.starts_with(PICTURES)).unwrap_or_default()
}

fn seconds(time: &str) -> Option<i64> {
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
            after: self.precondition_drops.unwrap_or_default().into_iter().map(|d| d.id).collect(),
            rewards: self
                .benefit_edges
                .unwrap_or_default()
                .into_iter()
                .map(|e| Reward {
                    id: e.benefit.id,
                    name: e.benefit.name.unwrap_or_default(),
                    badge: matches!(e.benefit.distribution_type.as_deref(), Some("BADGE" | "EMOTE")),
                    image: picture(e.benefit.image),
                })
                .collect(),
            claimed,
            claim_id,
        })
    }
}

pub fn parse_list(body: &[u8]) -> Result<Vec<Campaign>> {
    let list: RawList = serde_json::from_slice(body).map_err(|_| Error::Data("campaign list"))?;
    let all: Vec<Campaign> = list
        .games
        .iter()
        .flat_map(|g| g.rewards.iter().map(move |raw| (g, raw)))
        .filter_map(|(g, raw)| {
            let mut campaign = serde_json::from_str::<RawCampaign>(raw.get()).ok()?;
            campaign.game.cover = campaign.game.cover.or_else(|| g.cover.clone());
            (campaign.status.as_deref() == Some("ACTIVE")).then(|| campaign.read())?
        })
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
    for reward in list.iter().flat_map(|c| &c.drops).flat_map(|d| &d.rewards) {
        *uses.entry(reward.id.clone()).or_default() += 1;
    }
    for campaign in &mut list {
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
                        && drop.rewards.iter().all(|r| {
                            uses[&r.id] == 1
                                && inventory
                                    .awards
                                    .get(&r.id)
                                    .is_some_and(|a| (drop.starts_at..drop.ends_at).contains(&a.at))
                        });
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
    for campaign in &mut list {
        campaign.linked = campaign.linked.or_else(|| links.get(&campaign.game.id).copied());
    }
    list
}

impl TimedDrop {
    pub fn image(&self) -> &str {
        self.rewards.first().map_or("", |r| r.image.as_str())
    }

    pub fn free(&self) -> bool {
        !self.rewards.is_empty() && self.rewards.iter().all(|r| r.badge)
    }
}

impl Campaign {
    pub fn free(&self) -> bool {
        let mut timed = self.drops.iter().filter(|d| d.required > 0 && !d.needs_sub).peekable();
        timed.peek().is_some() && timed.all(TimedDrop::free)
    }

    pub fn need(&self, drop: &TimedDrop) -> u32 {
        self.chain(drop, self.drops.len())
    }

    fn chain(&self, drop: &TimedDrop, depth: usize) -> u32 {
        let before = self.drops.iter().filter(|d| depth > 0 && !d.claimed && drop.after.contains(&d.id));
        drop.required.saturating_sub(drop.minutes) + before.map(|d| self.chain(d, depth - 1)).max().unwrap_or(0)
    }

    pub fn next(&self, now: i64) -> Option<&TimedDrop> {
        self.drops.iter().filter(|d| self.earnable(d, now)).min_by_key(|d| self.need(d))
    }

    pub fn gives_way(&self, other: &Campaign, now: i64) -> bool {
        other.first_end(now) < self.first_end(now) && self.can_wait(other, now)
    }

    fn first_end(&self, now: i64) -> i64 {
        self.drops.iter().filter(|d| self.earnable(d, now)).map(|d| d.ends_at).min().unwrap_or(i64::MAX)
    }

    fn can_wait(&self, first: &Campaign, now: i64) -> bool {
        let whole = first.drops.iter().filter(|d| first.earnable(d, now)).map(|d| first.need(d)).max();
        let later = now + i64::from(whole.unwrap_or(0)) * 60;
        self.drops.iter().filter(|d| self.earnable(d, now)).all(|d| self.earnable(d, later))
    }

    pub fn spare(&self, now: i64) -> i64 {
        let open = self.drops.iter().filter(|d| self.earnable(d, now));
        open.map(|d| (d.ends_at - now) / i64::from(self.need(d).max(1))).min().unwrap_or(i64::MAX)
    }

    fn earnable(&self, drop: &TimedDrop, now: i64) -> bool {
        !drop.claimed
            && drop.minutes < drop.required
            && !drop.needs_sub
            && drop.starts_at <= now
            && now + i64::from(self.need(drop)) * 60 <= drop.ends_at
            && (self.linked != Some(false) || drop.free())
    }
}

const CLAIM_TIME: i64 = 24 * 60 * 60;

#[derive(Debug, Clone)]
pub struct Claim {
    pub claim_id: String,
    pub drop_id: String,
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
                drop_id: d.id.clone(),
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
    let minutes = |drop: &str| before.iter().flat_map(|c| &c.drops).find(|d| d.id == drop).map_or(0, |d| d.minutes);
    let rose = |c: &&Campaign| c.drops.iter().any(|d| d.minutes > minutes(&d.id));
    after.campaigns.iter().filter(rose).map(|c| c.id.clone()).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};

    pub(crate) const LIST: &[u8] = include_bytes!("../tests/fixtures/campaign-list.json");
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

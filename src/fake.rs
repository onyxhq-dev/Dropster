use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, protocol::Role};

pub const TOKEN: &str = "fake0token0fake0token0fake0tok";
pub const KICK_TOKEN: &str = "kat_fake0token0fake";

pub struct Live {
    pub login: String,
    pub game: String,
    pub on: bool,
    pub dead: bool,
    pub broken: bool,
    pub refuses: bool,
    pub credits: Option<String>,
    pub part: u64,
}

#[derive(Clone)]
pub struct Campaign {
    pub id: String,
    pub game: String,
    pub starts: i64,
    pub ends: i64,
    pub drops_end: Option<i64>,
    pub linked: bool,
    pub badges: bool,
    pub chained: bool,
    pub made_up: bool,
    pub lie: Option<(String, Vec<String>)>,
    pub page: &'static str,
    pub allowed: Vec<String>,
    pub drops: Vec<(String, u32)>,
}

#[derive(Default)]
pub struct Event {
    pub name: String,
    pub places: Vec<String>,
    pub ends: i64,
    pub times: u32,
    pub after: &'static str,
    pub minutes: u32,
    pub grants: u32,
    pub closes: i64,
    pub full: bool,
    pub paid: bool,
    pub balls: u32,
    pub site: &'static str,
    pub sub: bool,
    pub held: u32,
}

impl Event {
    fn group(&self, ball: u32) -> String {
        let more = if ball > 0 { format!("-{ball}") } else { String::new() };
        format!("group-{}{more}", self.name)
    }

    fn all(&self) -> u32 {
        self.times * self.balls.max(1)
    }

    fn grant(&mut self) {
        (self.full, self.paid, self.grants) = (false, true, self.grants + 1);
        self.held = self.held.saturating_sub(u32::from(self.grants.is_multiple_of(self.times)));
    }
}

#[derive(Default)]
pub struct World {
    pub events: Vec<Event>,
    pub mail: Vec<String>,
    pub mail_status: u16,
    pub mail_refuses: &'static str,
    pub chest: &'static str,
    pub opened: Vec<String>,
    pub signals: Vec<Value>,
    pub no_page: bool,
    pub codes: Vec<String>,
    pub code_link: &'static str,
    pub torn: bool,
    pub events_status: u16,
    pub balls_status: u16,
    pub earned: usize,
    pub form: &'static str,
    pub hidden: bool,
    pub worn: &'static str,
    pub now: i64,
    pub channels: Vec<Live>,
    pub campaigns: Vec<Campaign>,
    pub minutes: HashMap<String, u32>,
    pub claimed: HashSet<String>,
    pub counts: bool,
    pub silent: bool,
    pub token_bad: bool,
    pub wrong_401: u32,
    pub down: bool,
    pub list_status: u16,
    pub list_wait: u32,
    pub inventory_status: u16,
    pub refuses_claims: bool,
    pub claim_error: bool,
    pub links_status: u16,
    pub links_error: &'static str,
    pub nameless: bool,
    pub stale_list: bool,
    pub unlisted: bool,
    pub directory_error: &'static str,
    pub empty_list: bool,
    pub delay: u64,
    pub lags_until: i64,
    pub batch: i64,
    told: HashMap<String, u32>,
    pub stale: usize,
    pub confirmed: bool,
    pub user: &'static str,
    pub picture: &'static str,
    pub copies: HashMap<&'static str, String>,
    pub log: Vec<(String, bool)>,
    watched: Option<(String, i64)>,
    rest: i64,
    pub heard: Vec<Value>,
    pub sockets: usize,
    pub hangs_up: bool,
    pub mute: bool,
    pub walled: bool,
    pub unseen: bool,
    pub lag: u32,
    late: u32,
    viewer: Option<(usize, String)>,
}

pub type Shared = Arc<Mutex<World>>;

impl World {
    pub fn new(now: i64) -> World {
        World {
            now,
            counts: true,
            list_status: 200,
            list_wait: 270,
            inventory_status: 200,
            links_status: 200,
            events_status: 200,
            balls_status: 200,
            form: "",
            hidden: false,
            code_link: "",
            torn: false,
            mail_status: 204,
            user: "42",
            ..World::default()
        }
    }

    pub fn channel(&mut self, login: &str, game: &str) -> &mut Live {
        self.channels.push(Live {
            login: login.into(),
            game: game.into(),
            on: true,
            dead: false,
            broken: false,
            refuses: false,
            credits: None,
            part: 1,
        });
        self.channels.last_mut().unwrap()
    }

    pub fn campaign(&mut self, id: &str, game: &str, hours: i64, drops: &[(&str, u32)]) -> &mut Campaign {
        self.campaigns.push(Campaign {
            id: id.into(),
            game: game.into(),
            starts: self.now - 86400 * 3,
            ends: self.now + hours * 3600,
            drops_end: None,
            linked: true,
            badges: false,
            chained: false,
            made_up: false,
            lie: None,
            page: "https://example.com/link",
            allowed: Vec::new(),
            drops: drops.iter().map(|(d, m)| (d.to_string(), *m)).collect(),
        });
        self.campaigns.last_mut().unwrap()
    }

    pub fn event(&mut self, name: &str, places: &[&str], hours: i64, times: u32) -> &mut Event {
        self.events.push(Event {
            name: name.into(),
            places: places.iter().map(|p| p.to_string()).collect(),
            ends: self.now + hours * 3600,
            times,
            ..Event::default()
        });
        self.events.last_mut().unwrap()
    }

    fn rewards(&self) -> Value {
        let time = |at: i64| jiff::Timestamp::from_second(at).unwrap().to_string();
        let place = |p: &String| json!({"id": format!("id-{p}"), "name": p, "slug": p.to_lowercase()});
        let all = self.events.iter().filter(|_| !self.hidden).map(|e| {
            let group = |n: u32| {
                json!({"id": e.group(n), "categories": e.places.iter().map(place).collect::<Vec<_>>(),
                    "repeat": (e.times > 1).then(|| json!({"everyHours": 24, "times": e.times})),
                    "rewardIds": ["ball"], "requirement": {"requiredMinutes": 20, "requiredSubs": 0}})
            };
            json!({
                "id": format!("event-{}", e.name), "name": e.name, "startAt": time(0), "endAt": time(e.ends),
                "game": e.places.first().filter(|_| !e.site.is_empty()).map(place),
                "rewards": [{"id": "ball", "name": format!("Ball {}", e.name), "redemptionUrl": e.site}],
                "groups": (0..e.balls.max(1)).map(group).collect::<Vec<_>>(),
            })
        });
        let all: Vec<Value> = all.collect();
        json!({"campaigns": if self.torn { vec![json!({"title": "another shape"})] } else { all }})
    }

    fn badges(&self) -> Value {
        let all = self.events.iter().filter(|e| e.site.is_empty()).map(|e| {
            let before = (!e.after.is_empty()).then(|| json!({"setId": e.after, "versionId": "1"}));
            let title = if e.sub { format!("Inside {}", e.name) } else { format!("Ball {}", e.name) };
            json!({"setId": format!("badge-{}", e.name), "versionId": "1", "title": title,
                "requirement": {"campaignId": format!("event-{}", e.name), "watchTimeOnly": !e.sub, "requiredMinutes": 20, "requiredSubs": u32::from(e.sub), "evolvesFrom": before}})
        });
        json!({"badges": all.collect::<Vec<_>>()})
    }

    fn count_event(&mut self, game: &str, minutes: u32) {
        let (now, given) = (self.now, self.form == "given");
        for e in &mut self.events {
            if !e.full && (e.closes <= now || e.paid && e.balls > 1 && e.grants % e.times == 0) {
                (e.minutes, e.paid) = (0, false);
            }
            let worn = (e.after.is_empty() || e.after == self.worn) && (!e.sub || e.held > 0);
            if e.full || e.paid || e.grants >= e.all() || !worn || now >= e.ends || !e.places.iter().any(|p| p == game)
            {
                continue;
            }
            if e.minutes == 0 && minutes > 0 {
                e.closes = now + 86400;
            }
            e.minutes = (e.minutes + minutes).min(20);
            e.full = e.minutes == 20;
            if e.full && given {
                e.grant();
            }
        }
    }

    pub fn live(&mut self, login: &str) -> &mut Live {
        self.channels.iter_mut().find(|c| c.login == login).unwrap()
    }

    pub fn pass(&mut self, seconds: i64) {
        self.watch(seconds);
        if self.batch == 0 || self.now / self.batch != (self.now - seconds) / self.batch {
            self.told = self.minutes.clone();
        }
    }

    fn watch(&mut self, seconds: i64) {
        self.now += seconds;
        let recent = |(_, at): &(String, i64)| self.counts && self.now - at <= 40;
        let watched = self.watched.clone().filter(recent).map(|(login, _)| login);
        let viewer = self.viewer.clone().filter(|_| self.counts).map(|(_, login)| login);
        let Some(login) = watched.or(viewer) else {
            return;
        };
        self.rest += seconds;
        let minutes = (self.rest / 60) as u32;
        self.rest %= 60;
        let live = self.channels.iter().find(|c| c.login == login).unwrap();
        let open = |c: &&Campaign| c.drops.iter().any(|(d, _)| !self.claimed.contains(d));
        let game = live.game.clone();
        let found = match &live.credits {
            Some(id) => self.campaigns.iter().find(|c| c.id == *id),
            None => self.campaigns.iter().filter(|c| c.game == live.game && !c.made_up).find(open),
        };
        if let Some(campaign) = found.cloned() {
            let open = campaign.drops.iter().filter(|(d, _)| !self.claimed.contains(d));
            for (drop, required) in open.take(if campaign.chained { 1 } else { usize::MAX }).collect::<Vec<_>>() {
                {
                    let m = self.minutes.entry(drop.clone()).or_default();
                    *m = (*m + minutes).min(*required);
                }
            }
        }
        self.count_event(&game, minutes);
    }

    pub fn asked(&self, part: &str) -> usize {
        self.log.iter().filter(|(what, _)| what.contains(part)).count()
    }

    fn raw(&self, c: &Campaign, mine: bool) -> Value {
        let mut shown = c.clone();
        if let (false, Some((game, allowed))) = (mine, &c.lie) {
            (shown.game, shown.allowed, shown.badges, shown.ends) =
                (game.clone(), allowed.clone(), true, c.ends - 3600);
        }
        let (lies, c) = (shown.game != c.game, &shown);
        let time = |at: i64| jiff::Timestamp::from_second(at).unwrap().to_string();
        let drops: Vec<Value> = c
            .drops
            .iter()
            .enumerate()
            .map(|(n, (id, required))| {
                let before = (c.chained && n > 0).then(|| json!([{"id": c.drops[n - 1].0}]));
                let late = u32::from(self.now < self.lags_until);
                let told = if self.batch == 0 { &self.minutes } else { &self.told };
                let minutes = told.get(id).copied().unwrap_or(0).saturating_sub(late);
                let claimed = self.claimed.contains(id);
                let claim = (minutes >= *required && !claimed).then(|| format!("claim-{id}"));
                let mut drop = json!({
                    "id": id, "name": format!("Drop {id}"), "startAt": time(c.starts), "endAt": time(c.drops_end.unwrap_or(c.ends)),
                    "requiredMinutesWatched": required, "requiredSubs": 0, "preconditionDrops": before,
                    "benefitEdges": [{"benefit": {"id": format!("reward-{id}"), "name": "x", "distributionType": if c.badges { "BADGE" } else { "DIRECT_ENTITLEMENT" },
                        "imageAssetURL": "https://static-cdn.jtvnw.net/x.png"}}],
                });
                if mine {
                    drop["self"] =
                        json!({"currentMinutesWatched": minutes, "isClaimed": claimed, "dropInstanceID": claim});
                }
                drop
            })
            .collect();
        let mut campaign = json!({
            "id": c.id, "name": format!("Campaign {}", c.id), "status": if c.starts > self.now { "UPCOMING" } else { "ACTIVE" },
            "game": {"id": format!("id-{}", c.game), "displayName": c.game, "slug": c.game.to_lowercase(), "boxArtURL": "https://static-cdn.jtvnw.net/ttv-boxart/1-120x160.jpg"},
            "startAt": time(c.starts), "endAt": time(c.ends), "accountLinkURL": "https://example.com/link",
            "allow": {"isEnabled": !c.allowed.is_empty(), "channels": c.allowed.iter().map(|n| json!({"name": n})).collect::<Vec<_>>()},
            "timeBasedDrops": drops,
            "liveChannels": (0..self.stale).map(|n| json!({"id": n.to_string(), "login": format!("stale{n}"), "viewers": 5000,
                "gameId": format!("id-{}", c.game), "dropsEnabled": true}))
                .chain(self.channels.iter().filter(|l| !self.unlisted && !lies && (l.on || self.stale_list) && l.game == c.game).map(|l| json!({"id": format!("ch-{}", l.login),
                    "login": l.login, "viewers": 1, "gameId": format!("id-{}", c.game), "dropsEnabled": true})))
                .collect::<Vec<_>>(),
        });
        if mine {
            campaign["self"] = json!({"isAccountConnected": c.linked});
        }
        campaign
    }

    fn touched(&self, c: &Campaign) -> bool {
        c.drops.iter().any(|(d, _)| self.claimed.contains(d) || self.minutes.get(d).is_some_and(|m| *m > 0))
    }

    fn gql(&mut self, body: &Value) -> Result<Value, u16> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let v = &body["variables"];
        Ok(match body["operationName"].as_str().unwrap() {
            "Inventory" if self.inventory_status != 200 => return Err(self.inventory_status),
            "Inventory" => {
                let mine: Vec<Value> =
                    self.campaigns.iter().filter(|c| self.touched(c)).map(|c| self.raw(c, true)).collect();
                json!({"currentUser": {"inventory": {"dropCampaignsInProgress": mine, "gameEventDrops": []}}})
            }
            "Progress" if self.inventory_status != 200 => return Err(self.inventory_status),
            "Progress" => {
                let lean = |c: &Campaign| {
                    let c = self.raw(c, true);
                    let drops = c["timeBasedDrops"].as_array().unwrap().iter();
                    json!({"id": c["id"], "self": c["self"], "timeBasedDrops": drops.map(|d| json!({"id": d["id"], "self": d["self"]})).collect::<Vec<_>>()})
                };
                let mine = self.campaigns.iter().filter(|c| !self.silent && self.touched(c));
                json!({"currentUser": {"inventory": {"dropCampaignsInProgress": mine.map(lean).collect::<Vec<_>>()}}})
            }
            "Events" if self.events_status != 200 => return Err(self.events_status),
            "Events" => {
                let time = |at: i64| jiff::Timestamp::from_second(at).unwrap().to_string();
                let form = self.form;
                let told = |e: &&Event| (e.minutes > 0 || e.grants > 0) && !(e.paid && form == "gone");
                let running = self.events.iter().filter(told).map(|e| {
                    let last = if e.paid { e.grants - 1 } else { e.grants.min(e.all() - 1) } / e.times;
                    let group = |n: u32| {
                        let (here, window) = (n == last, json!({"expiresAt": time(e.closes)}));
                        let grants = (e.grants - n * e.times).min(e.times);
                        let standing = match (form, e.full, e.paid && here) {
                            _ if !here => json!({"status": "CLAIMED", "currentMinutesWatched": 20, "grantCount": grants}),
                            (_, true, _) => json!({"status": "CLAIMABLE", "currentMinutesWatched": 20, "grantCount": grants, "currentWindow": window}),
                            ("zeroed", _, true) => json!({"status": "IN_PROGRESS", "currentMinutesWatched": 0, "grantCount": grants, "currentWindow": window}),
                            ("given", _, true) => json!({"status": "IN_PROGRESS", "currentMinutesWatched": 20, "grantCount": grants, "currentWindow": window}),
                            ("bare", _, true) => json!({"status": "CLAIMED", "currentMinutesWatched": 20, "grantCount": grants}),
                            (_, _, true) => json!({"status": "CLAIMED", "currentMinutesWatched": 20, "grantCount": grants, "nextEligibleAt": time(e.closes), "currentWindow": window}),
                            _ => json!({"status": "IN_PROGRESS", "currentMinutesWatched": e.minutes, "grantCount": grants, "currentWindow": window}),
                        };
                        json!({"id": e.group(n), "self": standing})
                    };
                    json!({"id": format!("event-{}", e.name), "rewardGroups": (0..=last).map(group).collect::<Vec<_>>()})
                });
                json!({"currentUser": {"selectedBadge": {"setID": self.worn, "version": "1"},
                    "inventory": {"viewerRewardDropCampaignsInProgress": running.collect::<Vec<_>>(), "completedRewardCampaigns": []}},
                    "channelViewer": {"earnedBadges": [{"setID": "charmander", "version": "1"}]}})
            }
            "Balls" if self.balls_status != 200 => return Err(self.balls_status),
            "Balls" => {
                let held = self.events.iter().flat_map(|e| 0..e.held).map(|_| json!({"id": "pool"}));
                let all: Vec<Value> = std::iter::repeat_n(Value::Null, self.earned).chain(held).collect();
                let from = text(&v["after"]).parse().unwrap_or(0);
                let edge =
                    |(n, pool)| json!({"cursor": format!("{}", n + 1), "node": {"item": {"id": "ball", "pool": pool}}});
                let edges: Vec<Value> = all.iter().enumerate().skip(from).take(100).map(edge).collect();
                let more = json!({"hasNextPage": from + 100 < all.len()});
                json!({"currentUser": {"inventory": {"earnedDropRewards": {"edges": edges, "pageInfo": more}}}})
            }
            "DropsPage_ClaimDropRewards" if text(&v["input"]["dropInstanceID"]).contains('#') => {
                let id = text(&v["input"]["dropInstanceID"]);
                let found = self
                    .events
                    .iter_mut()
                    .find(|e| e.full && id == format!("42#event-{}#{}", e.name, e.group(e.grants / e.times)));
                let status = if let Some(e) = found.filter(|_| !self.refuses_claims) {
                    e.grant();
                    "ELIGIBLE_FOR_ALL"
                } else {
                    "INELIGIBLE"
                };
                json!({"claimDropRewards": {"status": status}})
            }
            "DropsPage_ClaimDropRewards" => {
                let id = text(&v["input"]["dropInstanceID"]).replace("claim-", "");
                let of = self.campaigns.iter().find(|c| c.drops.iter().any(|(d, _)| *d == id)).unwrap();
                if self.refuses_claims {
                    json!({"claimDropRewards": {"status": "ACCOUNT_NOT_CONNECTED"}})
                } else if !of.linked && !of.badges {
                    json!({"claimDropRewards": {"status": "ELIGIBLE_FOR_ALL", "isUserAccountConnected": false}})
                } else {
                    self.claimed.insert(id);
                    json!({"claimDropRewards": {"status": "ELIGIBLE_FOR_ALL"}})
                }
            }
            "DirectoryPage_Game" => {
                let live = self.channels.iter().filter(|c| c.on && c.game.to_lowercase() == text(&v["slug"]));
                let edges: Vec<Value> = live
                    .enumerate()
                    .map(|(i, c)| json!({"node": {"viewersCount": 1000 - i, "broadcaster": {"id": format!("ch-{}", c.login), "login": c.login}}}))
                    .collect();
                json!({"game": {"streams": {"edges": edges}}})
            }
            "VideoPlayerStreamInfoOverlayChannel" => {
                let live = self.channels.iter().find(|c| c.on && c.login == text(&v["channel"]));
                json!({"user": {"id": live.map(|c| format!("ch-{}", c.login)), "stream": live.map(|_| json!({"id": "1"})),
                    "broadcastSettings": {"game": live.map(|c| json!({"id": format!("id-{}", c.game), "name": c.game}))}}})
            }
            "Me" if self.picture.is_empty() => return Err(500),
            "Me" => json!({"currentUser": {"profileImageURL": self.picture}}),
            "Links" if self.links_status != 200 => return Err(self.links_status),
            "Links" => {
                let offers = |login: &Value| {
                    let live = self.channels.iter().find(|c| c.on && *login == c.login.as_str())?;
                    let here = self.campaigns.iter().filter(|c| c.game == live.game && !c.made_up && !self.nameless);
                    Some(
                        here.map(|c| json!({"id": c.id, "self": {"isAccountConnected": c.linked}})).collect::<Vec<_>>(),
                    )
                };
                let users = v["logins"].as_array().unwrap().iter();
                json!({"users": users.map(|l| json!({"channel": {"viewerDropCampaigns": offers(l)}})).collect::<Vec<_>>()})
            }
            "Points" => {
                let login = text(&v["login"]);
                let chest = (login == self.chest).then(|| json!({"id": "chest-1"}));
                let points = json!({"balance": 180, "availableClaim": chest});
                json!({"channel": {"id": format!("ch-{login}"), "self": {"communityPoints": points}}})
            }
            "OpenChest" => {
                let (channel, claim) = (text(&v["input"]["channelID"]), text(&v["input"]["claimID"]));
                assert_eq!((channel.as_str(), claim.as_str()), (format!("ch-{}", self.chest).as_str(), "chest-1"));
                self.opened.push(std::mem::take(&mut self.chest).to_owned());
                json!({"claimCommunityPoints": {"currentPoints": 230, "error": null}})
            }
            "Codes" => {
                let one = |body: &String| {
                    json!({"node": {"type": "quests_viewer_reward_campaign_earned_code", "createdAt": "2026-12-19T10:00:00Z",
                        "thumbnailURL": "https://static-cdn.jtvnw.net/x.png", "body": body, "actions": [{"url": self.code_link}]}})
                };
                let badge = json!({"node": {"type": "quests_viewer_reward_campaign_earned_badge", "createdAt": "2026-12-19T10:00:00Z",
                    "thumbnailURL": "", "body": "You have earned a badge: One!"}});
                let edges: Vec<Value> = self.codes.iter().map(one).chain([badge]).collect();
                json!({"currentUser": {"notifications": {"edges": edges}}})
            }
            "Search" => {
                let one = |login: &str, followers: u32, live: bool| {
                    json!({"login": login, "displayName": login.to_uppercase(), "followers": {"totalCount": followers},
                        "stream": live.then(|| json!({"id": "1"})), "profileImageURL": format!("https://static-cdn.jtvnw.net/{login}.png")})
                };
                let near = [one("kaicenat", 22_000_000, false), one("kaise", 310_000, false), one("kai", 5, false)];
                let typed = [one("2xrakai", 3_000_000, true), one("caseoh_", 9_000_000, false)];
                let far = [
                    one("kaicenat", 22_000_000, false),
                    one("koivtuber", 939, true),
                    one("xkaix", 400_000, false),
                    json!({}),
                ];
                let typed = typed.map(|n| json!({"node": {"content": {"user": n}}}));
                json!({"near": {"edges": near.map(|n| json!({"node": n}))}, "typed": {"edges": [typed[0], typed[1], {"node": {"content": {}}}]}, "far": {"channels": {"edges": far.map(|n| json!({"item": n}))}}})
            }
            "Favorites" => {
                let one = |login: &Value| {
                    let live = self.channels.iter().find(|c| c.on && *login == c.login.as_str());
                    let real = |c: &&Campaign| !c.made_up;
                    let drops =
                        live.map(|l| self.campaigns.iter().filter(real).filter(|c| !l.refuses && c.game == l.game));
                    let drops = drops.map(|d| d.map(|c| json!({"id": c.id})).collect::<Vec<_>>());
                    json!({"login": login, "stream": live.map(|_| json!({"id": "1"})), "channel": {"viewerDropCampaigns": drops},
                        "broadcastSettings": {"game": live.map(|l| json!({"id": format!("id-{}", l.game)}))}})
                };
                json!({"users": v["logins"].as_array().unwrap().iter().map(one).collect::<Vec<_>>()})
            }
            "PlaybackAccessToken" => {
                json!({"streamPlaybackAccessToken": {"signature": "SIGNATURE", "value": "PLAYBACK"}})
            }
            other => panic!("unknown operation {other}"),
        })
    }

    fn answer(&mut self, method: &str, path: &str, auth: bool, etag: Option<&str>, body: &[u8]) -> (u16, String) {
        let operation = serde_json::from_slice::<Value>(body).unwrap_or_default();
        let name = operation["operationName"].as_str().unwrap_or_default();
        self.log.push((format!("{method} {path} {name}"), auth));
        if self.down {
            return (503, String::new());
        }
        let file = path.rsplit('/').next().unwrap_or_default();
        let login = file.split(['.', '-']).next().unwrap_or_default().to_owned();
        let ok = |v: Value| (200, v.to_string());
        match path.trim_start_matches('/').split('/').next().unwrap() {
            "api.twitch-alerts.com" if file == "campaigns" => {
                let all: Vec<Value> =
                    self.campaigns.iter().filter(|_| !self.empty_list).map(|c| self.raw(c, false)).collect();
                let tag = format!("{}{}", self.campaigns.len(), self.empty_list);
                match (self.list_status, etag == Some(&tag)) {
                    (200, true) => (304, String::new()),
                    (200, false) => ok(json!({"campaigns": all})),
                    (status, _) => (status, String::new()),
                }
            }
            "www.twitch.tv" if self.no_page => (503, String::new()),
            "www.twitch.tv" => {
                (200, "<script src=\"https://assets.twitch.tv/config/settings.0a1b.js\"></script>".into())
            }
            "assets.twitch.tv" => (200, r#"window.x={"spade_url":"https://spade.twitch.tv/track"}"#.into()),
            "spade.twitch.tv" => {
                let form = reqwest::Url::parse(&format!("http://x/?{}", String::from_utf8_lossy(body))).unwrap();
                let data = form.query_pairs().find(|(name, _)| name == "data").unwrap().1.into_owned();
                let data = BASE64_STANDARD.decode(data).unwrap();
                self.signals.push(serde_json::from_slice(&data).unwrap());
                (204, String::new())
            }
            host @ ("discord.com" | "ntfy.sh") => {
                let text = String::from_utf8_lossy(body);
                let status = if text.contains(self.mail_refuses) { self.mail_status } else { 204 };
                if status < 300 {
                    self.mail.push(format!("{host} {text}"));
                }
                (status, String::new())
            }
            "raw.githubusercontent.com"
                if path != format!("/raw.githubusercontent.com/SunkwiBOT/twitch-drops-api/main/{file}") =>
            {
                (404, String::new())
            }
            "raw.githubusercontent.com" if !self.events.is_empty() && file != "drops.json" => {
                ok(if file == "rewards.json" { self.rewards() } else { self.badges() })
            }
            "raw.githubusercontent.com" => match self.copies.get(file) {
                Some(copy) if etag == Some(&format!("copy{}", copy.len())) => (304, String::new()),
                Some(copy) => (200, copy.clone()),
                None => (404, String::new()),
            },
            "id.twitch.tv" => match file {
                "validate" if self.token_bad => (401, String::new()),
                "validate" => ok(
                    json!({"client_id": crate::account::TV, "user_id": self.user, "login": "someone", "expires_in": 0}),
                ),
                "device" => {
                    ok(json!({"device_code": "DEVICECODE", "user_code": "ABCDEFGH", "interval": 5, "expires_in": 1800,
                    "verification_uri": "https://www.twitch.tv/activate"}))
                }
                "token" if self.confirmed => ok(json!({"access_token": TOKEN})),
                "token" => (400, json!({"message": "authorization_pending"}).to_string()),
                _ => (200, String::new()),
            },
            "gql.twitch.tv" => {
                if self.token_bad || self.wrong_401 > 0 {
                    self.wrong_401 = self.wrong_401.saturating_sub(1);
                    return (401, String::new());
                }
                let directory = name == "DirectoryPage_Game" && operation["variables"]["slug"] == self.directory_error;
                if name == "Links" && !self.links_error.is_empty() {
                    let data = match self.links_error {
                        "service error" => self.gql(&operation).unwrap(),
                        "server error" => json!({ "users": null }),
                        _ => Value::Null,
                    };
                    return ok(json!({"errors": [{"message": self.links_error, "path": ["users", 0]}], "data": data}));
                }
                if directory || (name == "DropsPage_ClaimDropRewards" && self.claim_error) {
                    return ok(json!({"errors": [{"message": "PersistedQueryNotFound"}]}));
                }
                match self.gql(&operation) {
                    Ok(data) => ok(json!({ "data": data })),
                    Err(status) => (status, String::new()),
                }
            }
            "usher.ttvnw.net" => match self.channels.iter().find(|c| c.login == login) {
                Some(c) if c.on && !c.dead => {
                    (200, format!("#EXTM3U\n#EXT-X-STREAM-INF:B=1\nhttps://video.example/{login}.m3u8\n"))
                }
                _ => (404, String::new()),
            },
            "video.example" if self.channels.iter().any(|c| c.login == login && c.broken) => (503, String::new()),
            "video.example" if file.ends_with("m3u8") => match self.channels.iter().find(|c| c.login == login) {
                Some(c) if c.on => (200, format!("#EXTM3U\n#EXTINF:2.0,live\n{login}-{}.ts\n", self.now)),
                _ => (404, String::new()),
            },
            "video.example" => {
                if self.live(&login).refuses {
                    return (403, String::new());
                }
                self.watched = Some((login, self.now));
                (200, String::new())
            }
            other => panic!("unknown host {other}"),
        }
    }
}

fn category(game: &str) -> u64 {
    game.bytes().map(u64::from).sum()
}

impl World {
    fn kick_campaign(&self, c: &Campaign) -> Value {
        let time = |at: i64| jiff::Timestamp::from_second(at).unwrap().to_string();
        let kind = if c.badges { "badge" } else { "none" };
        let reward = |(id, required): &(String, u32)| json!({"id": id, "name": format!("Drop {id}"), "image_url": "drops/x.png", "required_units": required, "in_app_reward_type": kind});
        json!({
            "id": c.id, "name": format!("Campaign {}", c.id), "status": if c.starts > self.now { "upcoming" } else if self.now < c.ends { "active" } else { "expired" },
            "starts_at": time(c.starts), "ends_at": time(c.ends), "rule": {"id": 1, "name": "Watch to redeem"},
            "category": {"id": category(&c.game), "name": c.game, "slug": c.game.to_lowercase(), "image_url": "https://files.kick.com/images/x.jpg"},
            "channels": c.allowed.iter().map(|slug| json!({"id": category(slug), "slug": slug})).collect::<Vec<_>>(),
            "connect_url": if c.badges { "" } else { c.page },
            "rewards": c.drops.iter().map(reward).collect::<Vec<_>>(),
        })
    }

    fn kick_claim(&mut self, wish: &Value) -> (u16, Value) {
        let (campaign, reward) = (wish["campaign_id"].as_str().unwrap(), wish["reward_id"].as_str().unwrap());
        let of = self.campaigns.iter().find(|c| c.id == campaign).unwrap();
        let required = of.drops.iter().find(|(id, _)| id == reward).unwrap().1;
        assert!(self.minutes.get(reward).is_some_and(|m| *m >= required), "claimed too early");
        if !of.linked && !of.badges {
            return (400, json!({"data": {"type": "ACCOUNT_NOT_CONNECTED", "connect_url": of.page}}));
        }
        if self.refuses_claims {
            return (400, json!({"data": {"type": "INVALID_CLAIM"}}));
        }
        if !self.claimed.insert(reward.to_owned()) {
            return (400, json!({"data": {"type": "REWARD_ALREADY_CLAIMED"}}));
        }
        self.late = self.lag;
        (200, json!({"data": {"id": "1"}, "message": "Success"}))
    }

    fn kick(&mut self, parts: &Parts, body: &[u8]) -> (u16, Value) {
        let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let path = parts.uri.path();
        self.log.push((format!("{} {path}", parts.method), parts.headers.contains_key("authorization")));
        let signed = header("authorization") == format!("Bearer {KICK_TOKEN}") && !self.token_bad;
        let file = |start: &str| path.strip_prefix(start).map(|rest| rest.trim_end_matches("/livestream").to_owned());
        let private = ["/drops/progress", "/drops/claim", "/viewer/v1/token"].iter().any(|end| path.ends_with(end));
        match path {
            _ if self.down => return (503, Value::Null),
            _ if self.walled => return (403, json!("<html>Just a moment...</html>")),
            _ if self.unseen && path.ends_with("/viewer/v1/token") => {
                return (403, json!({"data": {}, "message": "Forbidden"}));
            }
            _ if private && !signed => return (403, json!({"data": {"type": "Forbidden"}})),
            "/kick.com/api/v1/user" if signed => {
                return (
                    200,
                    json!({"id": 42, "username": "Some_One", "profilepic": "https://files.kick.com/images/user/42/me.webp"}),
                );
            }
            "/kick.com/api/v1/user" => return (200, json!({})),
            "/web.kick.com/api/v1/drops/campaigns" => {
                let all: Vec<Value> = self.campaigns.iter().map(|c| self.kick_campaign(c)).collect();
                return (self.list_status, json!({"data": all, "message": "Success"}));
            }
            "/web.kick.com/api/v1/drops/progress" => {
                let part = |id: &String, required: u32| {
                    f64::from(self.minutes.get(id).copied().unwrap_or(0)) / f64::from(required)
                };
                let reward = |(id, required): &(String, u32)| json!({"id": id, "required_units": required, "progress": part(id, *required), "claimed": self.late == 0 && self.claimed.contains(id)});
                let mine = self.campaigns.iter().filter(|c| self.touched(c));
                let mine = mine.map(|c| json!({"id": c.id, "rewards": c.drops.iter().map(reward).collect::<Vec<_>>()}));
                let mine: Vec<Value> = mine.collect();
                self.late = self.late.saturating_sub(1);
                let mine = if mine.is_empty() { json!({}) } else { mine.into() };
                return (self.inventory_status, json!({"data": mine, "message": "Success"}));
            }
            "/web.kick.com/api/v1/drops/claim" => return self.kick_claim(&serde_json::from_slice(body).unwrap()),
            "/web.kick.com/api/v1/livestreams" => {
                let asked = |c: &&Live| {
                    parts.uri.query().unwrap().split('&').any(|p| p == format!("category_id={}", category(&c.game)))
                };
                let live = self.channels.iter().filter(|c| c.on).filter(asked);
                let live =
                    live.map(|c| json!({"viewer_count": 5, "channel": {"id": category(&c.login), "slug": c.login}}));
                return (200, json!({"data": {"livestreams": live.collect::<Vec<_>>()}}));
            }
            "/websockets.kick.com/viewer/v1/token" => {
                assert_eq!(header("x-user-id"), "42");
                assert!(self.channels.iter().any(|c| category(&c.login).to_string() == header("x-chatroom")));
                return (200, json!({"data": {"token": "VIEWER"}}));
            }
            _ => {}
        }
        if let Some(slug) = file("/kick.com/api/v2/channels/") {
            let Some(c) = self.channels.iter().find(|c| c.login == slug) else {
                return (404, json!({"message": "Channel not found."}));
            };
            let live = c.on.then(
                || json!({"id": c.part, "is_live": true, "categories": [{"id": category(&c.game), "name": c.game}]}),
            );
            return (200, json!({"id": category(&slug), "slug": slug, "livestream": live}));
        }
        let slug = file("/web.kick.com/api/v1/channels/").unwrap_or_else(|| panic!("unknown address {path}"));
        let c = self.live(&slug);
        let live = c.on.then(|| json!({"livestream": {"id": format!("vod-{}", c.part)}}));
        (200, json!({"data": live.unwrap_or_else(|| json!({}))}))
    }

    fn hear(&mut self, socket: usize, said: Value) -> Option<&'static str> {
        self.heard.push(said.clone());
        let of = &said["data"]["message"];
        match said["type"].as_str().unwrap_or_default() {
            "ping" => return Some(r#"{"type":"pong"}"#),
            "channel_handshake" => return Some(r#"{"type":"channel_handshake"}"#),
            "user_event" => {
                let right = |c: &&Live| {
                    c.on && of["channel_id"] == category(&c.login)
                        && of["livestream_id"] == c.part
                        && of["vod_id"] == format!("vod-{}", c.part)
                };
                assert_eq!(of["name"], "tracking.user.watch.livestream");
                self.viewer = self.channels.iter().find(right).map(|c| (socket, c.login.clone()));
            }
            _ => {}
        }
        None
    }
}

async fn socket(State(world): State<Shared>, mut request: Request) -> Response {
    let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    assert_eq!(
        (request.uri().query(), header("upgrade"), header("origin")),
        (Some("token=VIEWER"), "websocket", "https://kick.com")
    );
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let mut socket =
            WebSocketStream::from_raw_socket(TokioIo::new(upgrade.await.unwrap()), Role::Server, None).await;
        let number = {
            let mut world = world.lock().unwrap();
            world.sockets += 1;
            world.sockets
        };
        let _ = socket.send(Message::text("{}")).await;
        while let Some(Ok(message)) = socket.next().await {
            let Message::Text(text) = message else { continue };
            let (reply, over) = {
                let mut world = world.lock().unwrap();
                let reply = world.hear(number, serde_json::from_str(&text).unwrap()).filter(|_| !world.mute);
                (reply, world.hangs_up)
            };
            if over {
                break;
            }
            if let Some(reply) = reply {
                let _ = socket.send(Message::text(reply)).await;
            }
        }
        world.lock().unwrap().viewer.take_if(|(of, _)| *of == number);
    });
    let answer = Response::builder().status(101).header("connection", "upgrade").header("upgrade", "websocket");
    answer.body(Body::empty()).unwrap()
}

async fn handle(State(world): State<Shared>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 1 << 20).await.unwrap();
    if parts.uri.path().split('/').nth(1).is_some_and(|host| host.ends_with("kick.com")) {
        let (status, answer) = world.lock().unwrap().kick(&parts, &body);
        return (StatusCode::from_u16(status).unwrap(), answer.to_string()).into_response();
    }
    let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let (path, auth) = (parts.uri.path(), header("authorization").is_some());
    let delay = world.lock().unwrap().delay;
    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    let mut world = world.lock().unwrap();
    let (status, text) = world.answer(parts.method.as_str(), path, auth, header("if-none-match"), &body);
    let tag = match path.contains("githubusercontent") {
        true => format!("copy{}", text.len()),
        false => format!("{}{}", world.campaigns.len(), world.empty_list),
    };
    let wait = world.list_wait.to_string();
    (StatusCode::from_u16(status).unwrap(), [("etag", tag), ("retry-after", wait)], text).into_response()
}

pub async fn serve(world: &Shared) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let connect = "/websockets.kick.com/viewer/v1/connect";
    let app = Router::new().route(connect, get(socket)).fallback(handle).with_state(world.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    at
}

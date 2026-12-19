use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

pub const TOKEN: &str = "fake0token0fake0token0fake0tok";

pub struct Live {
    pub login: String,
    pub game: String,
    pub on: bool,
    pub dead: bool,
    pub broken: bool,
    pub refuses: bool,
    pub credits: Option<String>,
}

#[derive(Clone)]
pub struct Campaign {
    pub id: String,
    pub game: String,
    pub ends: i64,
    pub drops_end: Option<i64>,
    pub linked: bool,
    pub badges: bool,
    pub chained: bool,
    pub allowed: Vec<String>,
    pub drops: Vec<(String, u32)>,
}

#[derive(Default)]
pub struct World {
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
    pub inventory_status: u16,
    pub refuses_claims: bool,
    pub claim_error: bool,
    pub links_status: u16,
    pub links_error: &'static str,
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
    pub log: Vec<(String, bool)>,
    watched: Option<(String, i64)>,
    rest: i64,
}

pub type Shared = Arc<Mutex<World>>;

impl World {
    pub fn new(now: i64) -> World {
        World {
            now,
            counts: true,
            list_status: 200,
            inventory_status: 200,
            links_status: 200,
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
        });
        self.channels.last_mut().unwrap()
    }

    pub fn campaign(&mut self, id: &str, game: &str, hours: i64, drops: &[(&str, u32)]) -> &mut Campaign {
        self.campaigns.push(Campaign {
            id: id.into(),
            game: game.into(),
            ends: self.now + hours * 3600,
            drops_end: None,
            linked: true,
            badges: false,
            chained: false,
            allowed: Vec::new(),
            drops: drops.iter().map(|(d, m)| (d.to_string(), *m)).collect(),
        });
        self.campaigns.last_mut().unwrap()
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
        let Some((login, _)) = self.watched.clone().filter(recent) else {
            return;
        };
        self.rest += seconds;
        let minutes = (self.rest / 60) as u32;
        self.rest %= 60;
        let live = self.channels.iter().find(|c| c.login == login).unwrap();
        let open = |c: &&Campaign| c.drops.iter().any(|(d, _)| !self.claimed.contains(d));
        let found = match &live.credits {
            Some(id) => self.campaigns.iter().find(|c| c.id == *id),
            None => self.campaigns.iter().filter(|c| c.game == live.game).find(open),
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
    }

    pub fn asked(&self, part: &str) -> usize {
        self.log.iter().filter(|(what, _)| what.contains(part)).count()
    }

    fn raw(&self, c: &Campaign, mine: bool) -> Value {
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
                    "id": id, "name": format!("Drop {id}"), "startAt": time(self.now - 86400 * 3), "endAt": time(c.drops_end.unwrap_or(c.ends)),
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
            "id": c.id, "name": format!("Campaign {}", c.id), "status": "ACTIVE",
            "game": {"id": format!("id-{}", c.game), "displayName": c.game, "slug": c.game.to_lowercase()},
            "startAt": time(self.now - 86400 * 3), "endAt": time(c.ends), "accountLinkURL": "https://example.com/link",
            "allow": {"isEnabled": !c.allowed.is_empty(), "channels": c.allowed.iter().map(|n| json!({"name": n})).collect::<Vec<_>>()},
            "timeBasedDrops": drops,
            "liveChannels": (0..self.stale).map(|n| json!({"id": n.to_string(), "login": format!("stale{n}"), "viewers": 5000,
                "gameId": format!("id-{}", c.game), "dropsEnabled": true}))
                .chain(self.channels.iter().filter(|l| !self.unlisted && (l.on || self.stale_list) && l.game == c.game).map(|l| json!({"id": format!("ch-{}", l.login),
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
                    "broadcastSettings": {"game": live.map(|c| json!({"id": format!("id-{}", c.game)}))}}})
            }
            "Me" if self.picture.is_empty() => return Err(500),
            "Me" => json!({"currentUser": {"profileImageURL": self.picture}}),
            "Links" if self.links_status != 200 => return Err(self.links_status),
            "Links" => {
                let offers = |login: &Value| {
                    let live = self.channels.iter().find(|c| c.on && *login == c.login.as_str())?;
                    let here = self.campaigns.iter().filter(|c| c.game == live.game);
                    Some(
                        here.map(|c| json!({"id": c.id, "self": {"isAccountConnected": c.linked}})).collect::<Vec<_>>(),
                    )
                };
                let users = v["logins"].as_array().unwrap().iter();
                json!({"users": users.map(|l| json!({"channel": {"viewerDropCampaigns": offers(l)}})).collect::<Vec<_>>()})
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
            "dropsalerts.com" => {
                let all: Vec<Value> =
                    self.campaigns.iter().filter(|_| !self.empty_list).map(|c| self.raw(c, false)).collect();
                let tag = format!("{}{}", self.campaigns.len(), self.empty_list);
                match (self.list_status, etag == Some(&tag)) {
                    (200, true) => (304, String::new()),
                    (200, false) => ok(
                        json!({"games": [{"gameBoxArtURL": "https://static-cdn.jtvnw.net/ttv-boxart/1-120x160.jpg", "rewards": all}]}),
                    ),
                    (status, _) => (status, String::new()),
                }
            }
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

async fn handle(State(world): State<Shared>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 1 << 20).await.unwrap();
    let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let (path, auth) = (parts.uri.path(), header("authorization").is_some());
    let delay = world.lock().unwrap().delay;
    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    let mut world = world.lock().unwrap();
    let (status, text) = world.answer(parts.method.as_str(), path, auth, header("if-none-match"), &body);
    let tag = format!("{}{}", world.campaigns.len(), world.empty_list);
    (StatusCode::from_u16(status).unwrap(), [("etag", tag), ("retry-after", "270".into())], text).into_response()
}

pub async fn serve(world: &Shared) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let app = Router::new().fallback(handle).with_state(world.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    at
}

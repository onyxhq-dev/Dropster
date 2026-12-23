use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use tokio::time::sleep;

use crate::account::{Account, TV, identity, new_device_id};
use crate::campaign::{
    Campaign, Channel, Inventory, MOST_LISTED, cut, label, now, parse_inventory, parse_list, picture, seconds, site,
};
use crate::error::{Error, Result};
use crate::event::parse_events;
use crate::http::{Answer, Http};
use crate::miner::is_login;
use crate::vault::write_file;

struct Op(&'static str, &'static str);

const INVENTORY: Op = Op("Inventory", "d86775d0ef16a63a33ad52e80eaff963b2d5b72fada7c991504a57496e1d8e4b");
const CLAIM: Op = Op("DropsPage_ClaimDropRewards", "a455deea71bdc9015b78eb49f4acfbce8baa7ccbedd28e549bb025bd0f751930");
const DIRECTORY: Op = Op("DirectoryPage_Game", "cb5dc816e139dcb8a118f14b4b677d59abc224a4b016c4bc2bb00a47fe0ddec4");
const STREAM: Op =
    Op("VideoPlayerStreamInfoOverlayChannel", "198492e0857f6aedead9665c81c5a06d67b25b58034649687124083ff288597d");
const PLAYBACK: Op = Op("PlaybackAccessToken", "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9");

const PROGRESS: &str = "query Progress { currentUser { inventory { dropCampaignsInProgress { id self { isAccountConnected } timeBasedDrops { id self { currentMinutesWatched isClaimed dropInstanceID } } } } } }";
const ME: &str = "query Me { currentUser { profileImageURL(width: 70) } }";
const LINKS: &str = "query Links($logins: [String!]) { users(logins: $logins) { channel { viewerDropCampaigns { id self { isAccountConnected } } } } }";
const FAVORITES: &str = "query Favorites($logins: [String!]) { users(logins: $logins) { login stream { id } broadcastSettings { game { id } } channel { viewerDropCampaigns { id } } } }";
const POINTS: &str = "query Points($login: String!) { channel(name: $login) { id self { communityPoints { balance availableClaim { id } } } } }";
const OPEN_CHEST: &str = "mutation OpenChest($input: ClaimCommunityPointsInput!) { claimCommunityPoints(input: $input) { currentPoints error { code } } }";
const CODES: &str = "query Codes { currentUser { notifications(first: 100, language: \"en\") { edges { node { type createdAt body thumbnailURL actions { url } } } } } }";
const SEARCH: &str = "query Search($name: String!) { near: searchUsers(userQuery: $name, first: 20) { edges { node { ...Who } } } typed: searchSuggestions(queryFragment: $name, requestID: \"search\", withOfflineChannelContent: true) { edges { node { content { ... on SearchSuggestionChannel { user { ...Who } } } } } } far: searchFor(userQuery: $name, platform: \"web\", target: {index: CHANNEL}) { channels { edges { item { ...Who } } } } } fragment Who on User { login displayName profileImageURL(width: 50) followers { totalCount } stream { id } }";
const MOST_FOUND: usize = 8;
const STANDING: &str = "query Events($login: String!) { currentUser { selectedBadge { setID version } inventory { viewerRewardDropCampaignsInProgress { id rewardGroups { id self { status currentMinutesWatched grantCount nextEligibleAt currentWindow { expiresAt } } } } completedRewardCampaigns { id } } } channelViewer(userLogin: $login, channelLogin: $login) { earnedBadges { setID version } } }";
const BALLS: &str = "query Balls($after: Cursor) { currentUser { inventory { earnedDropRewards(first: 100, after: $after) { edges { cursor node { item { id pool { id } } } } pageInfo { hasNextPage } } } } }";
const MOST_PAGES: usize = 50;
const MOST_LOGINS: usize = 100;
const MOST_POINTS: i64 = 100_000;

const GQL: &str = "https://gql.twitch.tv/gql";
const LIST: &str = "https://api.twitch-alerts.com/drops/campaigns";
const COPY: &str = "https://raw.githubusercontent.com/SunkwiBOT/twitch-drops-api/main";
const DROPS: &str = "cache/campaigns.json";
const EVENTS: &str = "cache/rewards.json";
const BADGES: &str = "cache/badges.json";
const OLD: i64 = 60 * 60;
const SILENT: i64 = 24 * 60 * 60;
const NET_PAUSE: i64 = 10;
pub const LIST_PAUSE: i64 = 5 * 60;
const LONGEST_WAIT: u32 = 3600;
const PACE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 200 });

pub struct Friend {
    pub login: String,
    pub game: String,
    pub campaigns: Vec<String>,
}

pub struct Show {
    pub game: String,
    pub game_name: String,
    channel: String,
    broadcast: String,
}

#[derive(Default, Serialize)]
pub struct Voucher {
    pub at: i64,
    pub name: String,
    pub code: String,
    pub image: String,
    pub game: String,
    pub link: String,
}

#[derive(Serialize)]
pub struct Found {
    pub login: String,
    pub name: String,
    pub image: String,
    pub followers: u64,
    pub live: bool,
}

pub fn login_in(text: &str) -> String {
    text.trim().rsplit('/').next().unwrap_or_default().trim_start_matches('@').to_lowercase()
}

pub async fn search(http: &Http, text: &str) -> Result<Vec<Found>> {
    let name: String = login_in(text).chars().take(25).collect();
    if name.is_empty() {
        return Ok(Vec::new());
    }
    let body = json!({"operationName": "Search", "query": SEARCH, "variables": {"name": name}}).to_string();
    let headers = identity(TV, &new_device_id());
    http.turn(PACE).await;
    let (status, answer) = http.send(|c| c.post(GQL).headers(headers.clone()).body(body.clone())).await?;
    let answer = check_answer("Search", status, &answer)?;
    let edges = |list: &Value| list["edges"].as_array().cloned().unwrap_or_default();
    let near = edges(&answer["data"]["near"]).into_iter().map(|e| e["node"].clone());
    let typed = edges(&answer["data"]["typed"]).into_iter().map(|e| e["node"]["content"]["user"].clone());
    let far = edges(&answer["data"]["far"]["channels"]).into_iter().map(|e| e["item"].clone());
    let mut found: Vec<Found> = Vec::new();
    for user in near.chain(typed).chain(far).filter_map(|u| read_found(&u)) {
        let fits = user.login.contains(&name) || user.name.to_lowercase().contains(&name);
        if fits && !found.iter().any(|f| f.login == user.login) {
            found.push(user);
        }
    }
    found.sort_by_key(|f| (f.login != name, Reverse(f.followers)));
    found.truncate(MOST_FOUND);
    Ok(found)
}

pub struct Twitch {
    pub http: Http,
    pub account: Account,
    spade: OnceCell<String>,
}

impl Twitch {
    pub fn new(http: Http, account: Account) -> Twitch {
        Twitch { http, account, spade: OnceCell::new() }
    }

    pub async fn inventory(&self) -> Result<Inventory> {
        let answer = self.gql(&INVENTORY, json!({"fetchRewardCampaigns": false})).await?;
        parse_inventory(&answer["data"]["currentUser"]["inventory"])
    }

    pub async fn progress(&self) -> Result<Value> {
        let mut answer = self.ask("Progress", json!({"operationName": "Progress", "query": PROGRESS})).await?;
        match answer.pointer_mut("/data/currentUser") {
            Some(Value::Object(user)) => Ok(user.remove("inventory").unwrap_or_default()),
            _ => Err(Error::Data("progress")),
        }
    }

    pub async fn events(&self) -> Result<Value> {
        let body = json!({"operationName": "Events", "query": STANDING, "variables": {"login": self.account.login}});
        let mut answer = self.ask("Events", body).await?;
        let whole = answer.pointer("/data/currentUser/inventory").is_some_and(Value::is_object);
        answer.get_mut("data").filter(|_| whole).map(Value::take).ok_or(Error::Data("events"))
    }

    pub async fn balls(&self) -> Option<Vec<Value>> {
        let (mut all, mut after) = (Vec::new(), Value::Null);
        for _ in 0..MOST_PAGES {
            let body = json!({"operationName": "Balls", "query": BALLS, "variables": {"after": after}});
            let answer = self.ask("Balls", body).await.ok()?;
            let page = answer.pointer("/data/currentUser/inventory/earnedDropRewards")?;
            let edges = page["edges"].as_array()?;
            let last = edges.last().map(|e| e["cursor"].clone()).unwrap_or_default();
            if last == after && !last.is_null() {
                break;
            }
            all.extend_from_slice(edges);
            if last.is_null() || page["pageInfo"]["hasNextPage"] != true {
                break;
            }
            after = last;
        }
        Some(all)
    }

    pub async fn picture(&self) -> Option<String> {
        let answer = self.ask("Me", json!({"operationName": "Me", "query": ME})).await.ok()?;
        answer["data"]["currentUser"]["profileImageURL"].as_str().map(Into::into)
    }

    pub async fn claim(&self, claim_id: &str) -> Result<bool> {
        match self.gql(&CLAIM, json!({"input": {"dropInstanceID": claim_id}})).await {
            Ok(answer) => Ok(read_claim(&answer)),
            Err(Error::Twitch(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn channels(&self, slug: &str) -> Result<Vec<Channel>> {
        let variables = json!({
            "slug": slug, "limit": 30, "imageWidth": 50, "includeCostreaming": false, "sortTypeIsRecency": false,
            "options": {
                "broadcasterLanguages": [], "freeformTags": null, "includeRestricted": ["SUB_ONLY_LIVE"],
                "recommendationsContext": {"platform": "web"}, "sort": "RELEVANCE",
                "systemFilters": ["DROPS_ENABLED"], "tags": [], "requestID": "JIRA-VXP-2397",
            },
        });
        Ok(read_channels(&self.gql(&DIRECTORY, variables).await?))
    }

    pub async fn links(&self, logins: &[String]) -> Result<HashMap<String, bool>> {
        let mut links = HashMap::new();
        for part in logins.chunks(MOST_LOGINS) {
            let body = json!({"operationName": "Links", "query": LINKS, "variables": {"logins": part}});
            let answer = self.ask("Links", body).await?;
            if !answer["data"]["users"].is_array() {
                return Err(Error::Data("links"));
            }
            links.extend(read_links(&answer));
        }
        Ok(links)
    }

    pub async fn open_chest(&self, login: &str) -> Result<i64> {
        let body = json!({"operationName": "Points", "query": POINTS, "variables": {"login": login}});
        let answer = self.ask("Points", body).await?;
        let channel = &answer["data"]["channel"];
        let points = &channel["self"]["communityPoints"];
        let (Some(channel), Some(chest)) = (channel["id"].as_str(), points["availableClaim"]["id"].as_str()) else {
            return Ok(0);
        };
        let input = json!({"input": {"channelID": channel, "claimID": chest}});
        let body = json!({"operationName": "OpenChest", "query": OPEN_CHEST, "variables": input});
        let answer = self.ask("OpenChest", body).await?;
        let after = answer["data"]["claimCommunityPoints"]["currentPoints"].as_i64();
        Ok(after
            .zip(points["balance"].as_i64())
            .map_or(0, |(after, before)| after.saturating_sub(before).clamp(0, MOST_POINTS)))
    }

    pub async fn codes(&self) -> Result<Vec<Voucher>> {
        let answer = self.ask("Codes", json!({"operationName": "Codes", "query": CODES})).await?;
        let edges = answer["data"]["currentUser"]["notifications"]["edges"].as_array().ok_or(Error::Data("codes"))?;
        Ok(edges.iter().filter_map(|edge| read_code(&edge["node"])).collect())
    }

    pub async fn favorites(&self, logins: &[String]) -> Result<Vec<Friend>> {
        let body = json!({"operationName": "Favorites", "query": FAVORITES, "variables": {"logins": logins}});
        let answer = self.ask("Favorites", body).await?;
        let users = answer["data"]["users"].as_array().ok_or(Error::Data("favorites"))?;
        Ok(users.iter().filter_map(read_friend).collect())
    }

    pub async fn live(&self, login: &str) -> Result<Option<Show>> {
        let answer = self.gql(&STREAM, json!({"channel": login})).await?;
        let user = &answer["data"]["user"];
        let game = &user["broadcastSettings"]["game"];
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        Ok(game["id"].as_str().filter(|_| !user["stream"].is_null()).map(|id| Show {
            game: id.to_owned(),
            game_name: text(&game["name"]),
            channel: text(&user["id"]),
            broadcast: text(&user["stream"]["id"]),
        }))
    }

    pub async fn live_game(&self, login: &str) -> Result<Option<String>> {
        Ok(self.live(login).await?.map(|show| show.game))
    }

    pub async fn signal(&self, login: &str, show: &Show, now: i64) -> Result<()> {
        let spade = self.spade.get_or_try_init(|| self.find_spade(login)).await?;
        let at = jiff::Timestamp::from_second(now).map_err(|_| Error::Data("time"))?.to_string();
        let data = json!([{"event": "minute-watched", "properties": {
            "broadcast_id": show.broadcast, "channel_id": show.channel, "channel": login, "client_time": at,
            "game": show.game_name, "game_id": show.game, "hidden": false, "is_live": true, "live": true,
            "location": "channel", "logged_in": true, "minutes_logged": 1, "muted": false, "player": "site",
            "user_id": self.account.user_id,
        }}]);
        let data = BASE64_STANDARD.encode(data.to_string());
        let agent = &identity(&self.account.client_id, &self.account.device_id)["user-agent"];
        let send = |c: &reqwest::Client| c.post(spade).header("user-agent", agent).form(&[("data", &data)]);
        match self.http.send(send).await?.0 {
            200..=299 => Ok(()),
            status => Err(Error::Status(status)),
        }
    }

    async fn find_spade(&self, login: &str) -> Result<String> {
        let page = self.page(&format!("https://www.twitch.tv/{login}")).await?;
        if let Some(spade) = read_spade(&page) {
            return Ok(spade);
        }
        let script = page.split('"').find(|part| part.starts_with("https://") && part.contains("/config/settings."));
        read_spade(&self.page(script.ok_or(Error::Data("channel page"))?).await?).ok_or(Error::Data("channel page"))
    }

    async fn page(&self, address: &str) -> Result<String> {
        let agent = &identity(&self.account.client_id, &self.account.device_id)["user-agent"];
        match self.http.send(|c| c.get(address).header("user-agent", agent)).await? {
            (200, body) => Ok(String::from_utf8_lossy(&body).into_owned()),
            (status, _) => Err(Error::Status(status)),
        }
    }

    pub async fn playback(&self, login: &str) -> Result<(String, String)> {
        let variables = json!({
            "login": login, "isLive": true, "isVod": false, "vodID": "", "platform": "web", "playerType": "site",
        });
        let answer = self.gql(&PLAYBACK, variables).await?;
        let pass = &answer["data"]["streamPlaybackAccessToken"];
        match (pass["signature"].as_str(), pass["value"].as_str()) {
            (Some(signature), Some(token)) => Ok((signature.to_owned(), token.to_owned())),
            _ => Err(Error::Data("playback token")),
        }
    }

    async fn gql(&self, op: &Op, variables: Value) -> Result<Value> {
        let body = json!({
            "operationName": op.0,
            "variables": variables,
            "extensions": {"persistedQuery": {"version": 1, "sha256Hash": op.1}},
        });
        self.ask(op.0, body).await
    }

    async fn ask(&self, name: &'static str, body: Value) -> Result<Value> {
        let body = body.to_string();
        let mut headers = identity(&self.account.client_id, &self.account.device_id);
        let token = format!("OAuth {}", self.account.access_token);
        headers.insert("authorization", token.parse().map_err(|_| Error::Login)?);

        let mut again = true;
        loop {
            self.http.turn(PACE).await;
            let (status, answer) = self.http.send(|c| c.post(GQL).headers(headers.clone()).body(body.clone())).await?;
            match check_answer(name, status, &answer) {
                Err(Error::Outdated(_)) if again => {
                    again = false;
                    sleep(PACE * 25).await;
                }
                answer => return answer,
            }
        }
    }
}

pub fn check_answer(op: &'static str, status: u16, body: &[u8]) -> Result<Value> {
    const BUSY: [&str; 5] =
        ["service error", "service timeout", "service unavailable", "request cancelled", "context deadline exceeded"];
    match status {
        200 => {}
        401 => return Err(Error::Login),
        _ => return Err(Error::Status(status)),
    }
    let answer: Value = serde_json::from_slice(body).map_err(|_| Error::Data(op))?;
    for error in answer["errors"].as_array().into_iter().flatten() {
        match error["message"].as_str().unwrap_or("no reason given") {
            "PersistedQueryNotFound" => return Err(Error::Outdated(op)),
            _ if ["Links", "Favorites"].contains(&op) && answer["data"]["users"].is_array() => {}
            m if BUSY.contains(&m) => return Err(Error::Busy),
            "server error" if ![INVENTORY.0, "Events", "Balls"].contains(&op) && answer["data"].is_object() => {}
            "server error" => return Err(Error::Busy),
            m => return Err(Error::Twitch(m.to_owned())),
        }
    }
    Ok(answer)
}

fn read_claim(answer: &Value) -> bool {
    let status = answer["data"]["claimDropRewards"]["status"].as_str();
    matches!(status, Some("ELIGIBLE_FOR_ALL" | "DROP_INSTANCE_ALREADY_CLAIMED"))
}

fn read_links(answer: &Value) -> HashMap<String, bool> {
    let users = answer["data"]["users"].as_array().into_iter().flatten();
    let campaigns = users.filter_map(|u| u["channel"]["viewerDropCampaigns"].as_array()).flatten();
    campaigns.filter_map(|c| Some((c["id"].as_str()?.to_owned(), c["self"]["isAccountConnected"].as_bool()?))).collect()
}

fn read_spade(page: &str) -> Option<String> {
    let found = page.split_once(r#""spade_url":""#)?.1.split_once('"')?.0;
    found.starts_with("https://").then(|| found.to_owned())
}

fn read_found(user: &Value) -> Option<Found> {
    let login = user["login"].as_str()?;
    Some(Found {
        login: login.to_owned(),
        name: label(user["displayName"].as_str().unwrap_or(login)),
        image: picture(user["profileImageURL"].as_str().map(str::to_owned)),
        followers: user["followers"]["totalCount"].as_u64().unwrap_or(0),
        live: user["stream"].is_object(),
    })
}

fn read_code(node: &Value) -> Option<Voucher> {
    let body = node["body"].as_str().filter(|_| node["type"].as_str().is_some_and(|t| t.ends_with("_earned_code")))?;
    let known = body
        .split_once("! Click here to redeem:")
        .and_then(|(name, code)| Some((name.split_once(':')?.1.trim(), code.trim().trim_end_matches('.'))));
    let (name, code) = known.unwrap_or((body, ""));
    let links = node["actions"].as_array();
    Some(Voucher {
        at: node["createdAt"].as_str().and_then(seconds)?,
        name: label(name),
        code: code.to_owned(),
        image: picture(node["thumbnailURL"].as_str().map(str::to_owned)),
        game: String::new(),
        link: links.into_iter().flatten().find_map(|a| site(a["url"].as_str())).unwrap_or_default(),
    })
}

fn read_friend(user: &Value) -> Option<Friend> {
    let campaigns = user["channel"]["viewerDropCampaigns"].as_array().into_iter().flatten();
    Some(Friend {
        login: user["login"].as_str().filter(|_| user["stream"].is_object())?.to_owned(),
        game: user["broadcastSettings"]["game"]["id"].as_str()?.to_owned(),
        campaigns: campaigns.filter_map(|c| Some(c["id"].as_str()?.to_owned())).collect(),
    })
}

fn read_channels(answer: &Value) -> Vec<Channel> {
    let edges = answer["data"]["game"]["streams"]["edges"].as_array();
    let channel = |edge: &Value| {
        let owner = &edge["node"]["broadcaster"];
        Some(Channel {
            id: owner["id"].as_str()?.to_owned(),
            login: owner["login"].as_str().filter(|login| is_login(login))?.to_owned(),
            viewers: edge["node"]["viewersCount"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
        })
    };
    edges.into_iter().flatten().filter_map(channel).take(MOST_LOGINS).collect()
}

pub struct List {
    dir: PathBuf,
    all: Vec<Campaign>,
    turn: u32,
    read: i64,
    heard: i64,
    next: i64,
    failed: bool,
    copied: bool,
}

impl List {
    pub fn load(dir: &Path) -> List {
        let mut list = List {
            dir: dir.to_owned(),
            all: Vec::new(),
            turn: 0,
            read: 0,
            heard: 0,
            next: 0,
            failed: false,
            copied: false,
        };
        match parse_list(&list.stored(DROPS)) {
            Ok(drops) => {
                let written = std::fs::metadata(dir.join(DROPS)).and_then(|file| file.modified()).ok();
                let age = written.and_then(|at| at.elapsed().ok()).map_or(0, |age| age.as_secs() as i64);
                (list.all, list.turn, list.read) = (drops, 1, now() - age);
            }
            Err(_) => list.forget(&[DROPS]),
        }
        match parse_events(&list.stored(EVENTS), &list.stored(BADGES)) {
            Ok(events) => list.join(events),
            Err(_) => list.forget(&[EVENTS, BADGES]),
        }
        list.tell_cut();
        list
    }

    fn tell_cut(&self) {
        if let Some(text) = cut(&self.all) {
            println!("{text}");
        }
    }

    fn stored(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.join(name)).unwrap_or_default()
    }

    fn forget(&self, names: &[&str]) {
        for name in names {
            let _ = std::fs::remove_file(self.dir.join(name).with_extension("etag"));
        }
    }

    pub fn news(&self, seen: &mut u32) -> Option<Vec<Campaign>> {
        let new = *seen != self.turn;
        *seen = self.turn;
        new.then(|| self.all.clone())
    }

    pub fn silent(&self, now: i64) -> bool {
        self.heard > 0 && now - self.heard > SILENT
    }

    pub async fn fetch(&mut self, http: &Http, now: i64, seen: &mut u32) -> Result<Option<Vec<Campaign>>> {
        let wait = self.next - now;
        if !(1..=i64::from(LONGEST_WAIT)).contains(&wait) {
            let (done, pause) = match self.ask(http, now).await {
                Err(Error::Net(text)) => (Err(Error::Net(text)), NET_PAUSE),
                Err(Error::Wait(seconds)) => (Err(Error::Wait(seconds)), i64::from(seconds)),
                Err(e) => (Err(e), LIST_PAUSE),
                Ok(pause) => (Ok(()), pause),
            };
            (self.next, self.failed) = (now + pause, done.is_err());
            done?;
        } else if self.failed && *seen == self.turn {
            return Err(Error::Wait(wait as u32));
        }
        Ok(self.news(seen))
    }

    async fn ask(&mut self, http: &Http, now: i64) -> Result<i64> {
        let (mut pause, turn) = (LIST_PAUSE, self.turn);
        match self.ask_drops(http, LIST).await {
            Ok(()) => self.read = now,
            Err(e) if now - self.read < OLD => return Err(e),
            Err(e) => {
                if self.ask_drops(http, &format!("{COPY}/drops.json")).await.is_err() {
                    return Err(e);
                }
                if let Error::Wait(seconds) = e {
                    pause = pause.max(i64::from(seconds));
                }
            }
        }
        if self.ask_events(http).await || self.heard == 0 {
            self.heard = now;
        }
        if self.turn != turn {
            self.tell_cut();
        }
        Ok(pause)
    }

    async fn ask_drops(&mut self, http: &Http, address: &str) -> Result<()> {
        let answer = self.get(http, address, DROPS).await?;
        let mut drops = match &answer {
            Some(answer) => parse_list(&answer.body)?,
            None if self.copied => parse_list(&self.stored(DROPS))?,
            None => return Ok(()),
        };
        self.copied = address != LIST;
        if let Some(answer) = answer.filter(|_| !self.copied) {
            self.keep(DROPS, &answer)?;
        }
        let (events, old): (Vec<_>, Vec<_>) = std::mem::take(&mut self.all).into_iter().partition(|c| c.event);
        if self.copied {
            let lives: HashMap<&str, &Vec<Channel>> = old.iter().map(|c| (c.id.as_str(), &c.live)).collect();
            for drop in &mut drops {
                drop.live = lives.get(drop.id.as_str()).map(|live| (*live).clone()).unwrap_or_default();
            }
            let known: HashSet<String> = drops.iter().map(|d| d.id.clone()).collect();
            drops.extend(old.into_iter().filter(|c| !known.contains(&c.id)));
            drops.truncate(MOST_LISTED);
        }
        self.all = drops;
        self.join(events);
        self.turn += 1;
        Ok(())
    }

    async fn ask_events(&mut self, http: &Http) -> bool {
        let (mut new, mut heard) = (false, true);
        for name in [EVENTS, BADGES] {
            let address = format!("{COPY}/{}", name.trim_start_matches("cache/"));
            let answer = match self.get(http, &address, name).await {
                Ok(Some(answer)) => answer,
                unchanged => {
                    heard &= unchanged.is_ok();
                    continue;
                }
            };
            let events = match name {
                EVENTS => parse_events(&answer.body, b""),
                _ => parse_events(&self.stored(EVENTS), &answer.body),
            };
            let kept = events.is_ok() && self.keep(name, &answer).is_ok();
            (new, heard) = (new | kept, heard & kept);
        }
        if new && let Ok(events) = parse_events(&self.stored(EVENTS), &self.stored(BADGES)) {
            self.all.retain(|c| !c.event);
            self.join(events);
            self.turn += 1;
        }
        heard
    }

    fn join(&mut self, mut events: Vec<Campaign>) {
        let mut covers: HashMap<&str, &str> = HashMap::new();
        for game in self.all.iter().map(|c| &c.game).filter(|game| !game.cover.is_empty()) {
            covers.entry(&game.id).or_insert(&game.cover);
        }
        for event in events.iter_mut().filter(|e| !e.game.slug.is_empty()) {
            if let Some(cover) = covers.get(event.game.id.as_str()) {
                event.game.cover = (*cover).to_owned();
            }
        }
        self.all.append(&mut events);
    }

    fn keep(&self, name: &str, answer: &Answer) -> Result<()> {
        write_file(&self.dir.join(name), &answer.body)?;
        let etag = answer.etag.as_deref().unwrap_or_default();
        write_file(&self.dir.join(name).with_extension("etag"), etag.as_bytes())
    }

    async fn get(&self, http: &Http, address: &str, name: &str) -> Result<Option<Answer>> {
        let etag = std::fs::read_to_string(self.dir.join(name).with_extension("etag")).unwrap_or_default();
        let make = |c: &reqwest::Client| {
            let request = c.get(address).header("user-agent", "rust-client");
            if etag.is_empty() { request } else { request.header("if-none-match", &etag) }
        };
        let answer = http.answer(make).await?;
        match answer.status {
            200 => Ok(Some(answer)),
            304 => Ok(None),
            429 => Err(Error::Wait(answer.wait.unwrap_or(300).clamp(10, LONGEST_WAIT))),
            status => Err(Error::Net(format!("the campaign list service answered with status {status}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn answers_become_the_right_errors() {
        let c = |s, b: &str| check_answer("Inventory", s, b.as_bytes());
        assert!(matches!(c(401, "{}"), Err(Error::Login)));
        assert!(matches!(c(502, "<html>"), Err(Error::Status(502))));
        assert!(matches!(c(200, "<html>"), Err(Error::Data(_))));
        assert!(matches!(
            c(200, r#"{"errors":[{"message":"PersistedQueryNotFound"}]}"#),
            Err(Error::Outdated("Inventory"))
        ));
        for busy in [
            "service error",
            "service timeout",
            "service unavailable",
            "request cancelled",
            "context deadline exceeded",
        ] {
            assert!(matches!(c(200, &format!(r#"{{"errors":[{{"message":"{busy}"}}]}}"#)), Err(Error::Busy)));
        }
        assert!(matches!(
            c(200, r#"{"errors":[{"message":"failed integrity check"}],"data":{}}"#),
            Err(Error::Twitch(_))
        ));
        let partial = r#"{"errors":[{"message":"server error"}],"data":{"user":null}}"#;
        assert!(check_answer("DirectoryPage_Game", 200, partial.as_bytes()).is_ok());
        assert!(matches!(c(200, partial), Err(Error::Busy)));
        assert!(matches!(check_answer("Balls", 200, partial.as_bytes()), Err(Error::Busy)));
        assert!(matches!(c(200, r#"{"errors":[{"message":"server error"}]}"#), Err(Error::Busy)));
    }

    #[test]
    fn reads_claims() {
        let claim = |s: &str| read_claim(&json!({"data":{"claimDropRewards":{"status":s}}}));
        assert!(claim("ELIGIBLE_FOR_ALL") && claim("DROP_INSTANCE_ALREADY_CLAIMED") && !claim("ACCOUNT_NOT_CONNECTED"));
        assert!(!read_claim(&json!({"data":{"claimDropRewards":null}})));
    }

    #[test]
    fn reads_channels() {
        let v = json!({"data":{"game":{"streams":{"edges":[
        {"node":{"viewersCount":678,"broadcaster":{"id":"1","login":"one"}}},
        {"node":{"viewersCount":5,"broadcaster":null}}]}}}});
        assert_eq!(read_channels(&v).iter().map(|c| (c.login.as_str(), c.viewers)).collect::<Vec<_>>(), [("one", 678)]);
        assert!(read_channels(&json!({"data":{"game":null}})).is_empty());
    }

    #[test]
    fn reads_links() {
        let v = json!({"data":{"users":[
            {"channel":{"viewerDropCampaigns":[{"id":"a","self":{"isAccountConnected":true}},{"id":"b","self":{"isAccountConnected":false}},{"id":"c","self":null}]}},
            {"channel":{"viewerDropCampaigns":null}}, null]}});
        assert_eq!(read_links(&v), HashMap::from([("a".to_owned(), true), ("b".to_owned(), false)]));
        assert!(read_links(&json!({"data":{"users":null}})).is_empty());
    }

    #[tokio::test]
    async fn an_unchanged_list_is_not_read_again() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let body = crate::campaign::tests::LIST;
        let asked = std::thread::spawn(move || {
            let mut heads = Vec::new();
            for answer in ["200 OK\r\netag: W/\"one\"", "304 Not Modified", "503 Busy"] {
                let mut s = l.accept().unwrap().0;
                let mut head = [0; 4096];
                let mut n = s.read(&mut head).unwrap();
                while head[..n].windows(6).any(|w| w == b"github") {
                    write!(s, "HTTP/1.1 404 Not Found\r\nconnection: close\r\ncontent-length: 0\r\n\r\n").unwrap();
                    s = l.accept().unwrap().0;
                    n = s.read(&mut head).unwrap();
                }
                heads.push(String::from_utf8_lossy(&head[..n]).to_lowercase());
                let body = if answer.starts_with("200") { body } else { b"" };
                write!(s, "HTTP/1.1 {answer}\r\nconnection: close\r\ncontent-length: {}\r\n\r\n", body.len()).unwrap();
                s.write_all(body).unwrap();
            }
            heads
        });
        let dir = crate::account::tests::temp_dir();
        let http = Http::fake(at);
        let (mut list, mut one, mut two) = (List::load(&dir), 0, 0);
        assert!(list.news(&mut one).is_none());
        assert_eq!(list.fetch(&http, 0, &mut one).await.unwrap().unwrap().len(), 9);
        assert_eq!(list.fetch(&http, 1, &mut two).await.unwrap().unwrap().len(), 9);
        assert!(list.fetch(&http, 299, &mut two).await.unwrap().is_none());
        let (mut list, mut one) = (List::load(&dir), 0);
        assert_eq!(list.news(&mut one).unwrap().len(), 9);
        assert!(list.fetch(&http, 0, &mut one).await.unwrap().is_none());
        assert!(list.fetch(&http, 300, &mut one).await.unwrap_err().retryable());
        let heads = asked.join().unwrap();
        assert!(!heads[0].contains("if-none-match") && heads[1].contains("if-none-match: w/\"one\""));
        crate::vault::tests::put(dir.join("cache/campaigns.json"), b"half").unwrap();
        let list = List::load(&dir);
        assert!(list.all.is_empty() && !dir.join("cache/campaigns.etag").exists());
    }

    const DAY: i64 = 24 * 60 * 60;

    async fn offered() -> (crate::fake::Shared, Http, PathBuf) {
        let now = crate::campaign::now();
        let mut world = crate::fake::World::new(now);
        world.channel("one", "Rust");
        world.campaign("a", "Rust", 100, &[("d1", 30)]);
        let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
        world.copies.insert("rewards.json", text(crate::event::tests::EVENTS));
        world.copies.insert("badges.json", text(crate::event::tests::BADGES));
        world.copies.insert("drops.json", text(crate::campaign::tests::LIST));
        let world = std::sync::Arc::new(std::sync::Mutex::new(world));
        let http = Http::fake(crate::fake::serve(&world).await);
        (world, http, crate::account::tests::temp_dir())
    }

    fn events(all: &[Campaign]) -> usize {
        all.iter().filter(|c| c.event).count()
    }

    #[tokio::test]
    async fn events_come_with_the_list_and_are_read_again_only_when_they_change() {
        let (world, http, dir) = offered().await;
        let (mut list, mut seen, now) = (List::load(&dir), 0, crate::campaign::now());
        let all = list.fetch(&http, now, &mut seen).await.unwrap().unwrap();
        assert_eq!((all.len() - events(&all), events(&all)), (1, 5));
        assert_eq!(events(&List::load(&dir).all), 5);
        assert!(list.fetch(&http, now + 300, &mut seen).await.unwrap().is_none());
        assert_eq!(world.lock().unwrap().asked("rewards.json"), 2);

        let gone = r#"{"campaigns": []}"#.to_owned();
        world.lock().unwrap().copies.insert("rewards.json", gone);
        assert_eq!(events(&list.fetch(&http, now + 600, &mut seen).await.unwrap().unwrap()), 0);
    }

    #[tokio::test]
    async fn a_broken_event_list_changes_nothing() {
        let (world, http, dir) = offered().await;
        let (mut list, mut seen, now) = (List::load(&dir), 0, crate::campaign::now());
        list.fetch(&http, now, &mut seen).await.unwrap();
        for (n, broken) in ["<html>", r#"{"campaigns": 5}"#].into_iter().enumerate() {
            world.lock().unwrap().copies.insert("rewards.json", broken.to_owned());
            list.fetch(&http, now + 300 * (n as i64 + 1), &mut seen).await.unwrap();
            assert_eq!((events(&list.all), events(&List::load(&dir).all)), (5, 5), "{broken}");
        }
        world.lock().unwrap().copies.clear();
        world.lock().unwrap().copies.insert("badges.json", "<html>".to_owned());
        list.fetch(&http, now + 900, &mut seen).await.unwrap();
        assert_eq!((badges(&list.all), badges(&List::load(&dir).all)), (12, 12));
    }

    fn badges(all: &[Campaign]) -> usize {
        all.iter().flat_map(|c| &c.drops).flat_map(|d| &d.rewards).filter(|r| r.badge).count()
    }

    #[tokio::test]
    async fn a_half_written_badge_list_is_read_again() {
        let (_world, http, dir) = offered().await;
        let (mut list, mut seen, now) = (List::load(&dir), 0, crate::campaign::now());
        list.fetch(&http, now, &mut seen).await.unwrap();
        crate::vault::tests::put(dir.join("cache/badges.json"), b"{\"badg").unwrap();
        let (mut list, mut seen) = (List::load(&dir), 0);
        assert_eq!(badges(&list.fetch(&http, now, &mut seen).await.unwrap().unwrap()), 12);
    }

    #[tokio::test]
    async fn the_copy_steps_in_when_the_list_is_an_hour_old() {
        let (world, http, dir) = offered().await;
        let (mut list, mut seen, now) = (List::load(&dir), 0, crate::campaign::now());
        list.fetch(&http, now, &mut seen).await.unwrap();
        for (later, status) in [(600, 503), (1200, 429)] {
            world.lock().unwrap().list_status = status;
            let before = world.lock().unwrap().asked("drops/campaigns");
            assert!(list.fetch(&http, now + later, &mut seen).await.is_err());
            assert_eq!(world.lock().unwrap().asked("drops/campaigns"), before + 1);
        }
        assert_eq!(world.lock().unwrap().asked("drops.json"), 0);
        let copied = list.fetch(&http, now + 3 * 3600, &mut seen).await.unwrap().unwrap();
        assert_eq!((copied.len() - events(&copied), events(&copied)), (10, 5));
        assert!(copied.iter().any(|c| c.id == "a"));
        for hour in 4..8 {
            assert!(list.fetch(&http, now + hour * 3600, &mut seen).await.is_ok());
            assert!(list.fetch(&http, now + hour * 3600 + 1800, &mut seen).await.is_ok());
        }
        assert_eq!(List::load(&dir).all.len() - 5, 1);
        world.lock().unwrap().list_status = 200;
        let again = list.fetch(&http, now + 2 * DAY, &mut seen).await.unwrap().unwrap();
        assert_eq!(again.len() - events(&again), 1);
    }

    #[tokio::test]
    async fn events_that_cannot_be_read_stay_and_are_reported_after_a_day() {
        let (world, http, dir) = offered().await;
        let (mut list, mut seen, now) = (List::load(&dir), 0, crate::campaign::now());
        assert!(!list.silent(now));
        list.fetch(&http, now, &mut seen).await.unwrap();
        assert_eq!((events(&list.all), list.silent(now)), (5, false));
        let good = world.lock().unwrap().copies["rewards.json"].clone();
        world.lock().unwrap().copies.insert("rewards.json", good.replace("endAt", "finish"));
        for (later, silent) in [(3600, false), (DAY - 60, false), (DAY + 60, true)] {
            list.fetch(&http, now + later, &mut seen).await.unwrap();
            assert_eq!((events(&list.all), list.silent(now + later)), (5, silent), "{later}");
        }
        assert_eq!(events(&List::load(&dir).all), 5);
        world.lock().unwrap().copies.insert("rewards.json", good);
        list.fetch(&http, now + DAY + 3600, &mut seen).await.unwrap();
        assert!(!list.silent(now + DAY + 3600));
    }

    #[test]
    fn a_code_brings_its_own_link_when_twitch_gives_one() {
        let link = |actions: Value| {
            read_code(&json!({"type": "x_earned_code", "createdAt": "2026-12-19T10:00:00Z", "actions": actions,
                "body": "You received a reward for : Blue Suit! Click here to redeem: ABCD."}))
            .unwrap()
            .link
        };
        let one = |address: &str| link(json!([{"url": address}]));
        assert_eq!(one("https://shop.example/r?c=ABCD"), "https://shop.example/r?c=ABCD");
        assert_eq!(
            link(json!([{"url": "https://www.twitch.tv/"}, {"url": "https://shop.example/"}])),
            "https://shop.example/"
        );
        for no in
            ["https://www.twitch.tv/drops/inventory", "https://twitch.tv", "http://shop.example/", "/inventory", ""]
        {
            assert_eq!(one(no), "", "{no}");
        }
        for no in [Value::Null, json!([]), json!([{}]), json!("https://shop.example/")] {
            assert_eq!(link(no.clone()), "", "{no}");
        }
    }

    #[tokio::test]
    async fn channels_are_found_by_a_part_of_their_name_without_the_login() {
        let (world, http, _) = offered().await;
        let found = search(&http, " @KAI ").await.unwrap();
        let names: Vec<&str> = found.iter().map(|f| f.login.as_str()).collect();
        assert_eq!(names, ["kai", "kaicenat", "2xrakai", "xkaix", "kaise"]);
        let rakai = &found[2];
        assert_eq!((rakai.name.as_str(), rakai.followers, rakai.live), ("2XRAKAI", 3_000_000, true));
        assert_eq!(rakai.image, "https://static-cdn.jtvnw.net/2xrakai.png");
        assert_eq!(search(&http, "https://www.twitch.tv/KaiCenat").await.unwrap().len(), 1);
        for none in ["", "  ", "https://www.twitch.tv/"] {
            assert!(search(&http, none).await.unwrap().is_empty());
        }
        let world = world.lock().unwrap();
        assert!(world.log.iter().filter(|(what, _)| what.contains("Search")).all(|(_, signed)| !signed));
        assert_eq!(world.asked("Search"), 2);
    }

    #[tokio::test]
    async fn the_wait_the_list_asks_for_holds_when_the_copy_steps_in() {
        let (world, http, dir) = offered().await;
        world.lock().unwrap().list_status = 429;
        world.lock().unwrap().list_wait = 3600;
        let (mut list, mut one, mut two, now) = (List::load(&dir), 0, 0, crate::campaign::now());
        list.fetch(&http, now, &mut one).await.unwrap();
        let asked = world.lock().unwrap().asked("drops/campaigns");
        assert!(list.fetch(&http, now + 3000, &mut two).await.unwrap().is_some());
        assert_eq!(world.lock().unwrap().asked("drops/campaigns"), asked);
        list.fetch(&http, now + 3601, &mut one).await.unwrap();
        assert_eq!(world.lock().unwrap().asked("drops/campaigns"), asked + 1);
    }

    #[tokio::test]
    async fn the_copy_is_used_at_once_when_there_is_no_list_yet() {
        let (world, http, dir) = offered().await;
        world.lock().unwrap().list_status = 429;
        let (mut list, mut seen) = (List::load(&dir), 0);
        let copied = list.fetch(&http, crate::campaign::now(), &mut seen).await.unwrap().unwrap();
        assert_eq!(copied.len() - events(&copied), 9);
    }

    #[tokio::test]
    async fn after_a_restart_the_stored_list_is_kept_and_the_copy_keeps_the_known_channels() {
        let (world, http, dir) = offered().await;
        let (mut list, mut seen, now) = (List::load(&dir), 0, crate::campaign::now());
        list.fetch(&http, now, &mut seen).await.unwrap();
        let live = list.all[0].live.len();
        let copy =
            std::fs::read_to_string(dir.join("cache/campaigns.json")).unwrap().replace("liveChannels", "nothing");
        world.lock().unwrap().list_status = 429;
        world.lock().unwrap().copies.insert("drops.json", copy);
        let (mut list, mut seen) = (List::load(&dir), 0);
        assert!(list.fetch(&http, now + 60, &mut seen).await.is_err());
        assert_eq!(list.fetch(&http, now + 2 * 3600, &mut seen).await.unwrap().unwrap()[0].live.len(), live);
        assert!(live > 0);
    }

    #[test]
    fn names_that_twitch_sends_are_cut_and_cleaned_too() {
        let long = format!("A\nB{}", "x".repeat(5000));
        let found = read_found(&json!({"login": "kai", "displayName": long})).unwrap();
        assert_eq!(found.name, format!("A B{}", "x".repeat(297)));
        let body = format!("You have earned a code: {long}! Click here to redeem: ABC.");
        let code = read_code(&json!({"type": "x_earned_code", "createdAt": "2026-12-19T10:00:00Z", "body": body}));
        assert_eq!(code.unwrap().name, format!("A B{}", "x".repeat(297)));
        let one = |login: &str| json!({"node": {"viewersCount": 5, "broadcaster": {"id": "1", "login": login}}});
        let edges = json!([one("fine_1"), one("two words"), one("line\nbreak"), one(&long)]);
        let channels = read_channels(&json!({"data": {"game": {"streams": {"edges": edges}}}}));
        assert_eq!(channels.iter().map(|c| c.login.as_str()).collect::<Vec<_>>(), ["fine_1"]);
    }

    fn says(body: &'static str) -> Http {
        use std::io::{Read, Write};
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = door.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut caller in door.incoming().flatten() {
                let (mut heard, mut part) = (Vec::new(), [0; 4096]);
                let whole = |heard: &[u8]| {
                    let text = String::from_utf8_lossy(heard).to_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        return false;
                    };
                    let length = head.lines().find_map(|line| line.strip_prefix("content-length: "));
                    body.len() >= length.and_then(|n| n.trim().parse().ok()).unwrap_or(0)
                };
                while !whole(&heard) {
                    match caller.read(&mut part) {
                        Ok(n) if n > 0 => heard.extend(&part[..n]),
                        _ => break,
                    }
                }
                let _ = write!(
                    caller,
                    "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Http::fake(at)
    }

    #[tokio::test]
    async fn an_answer_of_another_shape_is_an_error_and_never_a_crash() {
        let account = || Account {
            client_id: TV.into(),
            access_token: "token".into(),
            user_id: "1".into(),
            login: "someone".into(),
            device_id: "DEVICE".into(),
        };
        for odd in [
            "[]",
            "5",
            "\"text\"",
            r#"{"data":[]}"#,
            r#"{"data":7}"#,
            r#"{"data":{"currentUser":"x"}}"#,
            r#"{"data":{"currentUser":[1]}}"#,
            r#"{"data":{"currentUser":{"inventory":[2]}}}"#,
            r#"{"data":{"near":{"edges":[1,"x",[3]]},"typed":{"edges":[1,{"node":5},{"node":{"content":[4]}}]},"far":{"channels":{"edges":[[1],6]}}}}"#,
            r#"{"data":{"near":[],"typed":"x","far":{"channels":1}}}"#,
            r#"{"data":{"users":[1,"x",{"channel":[]}],"game":{"streams":{"edges":[1,{"node":[]}]}},"user":[],"channel":3}}"#,
        ] {
            let http = says(odd);
            assert!(search(&http, "kai").await.unwrap().is_empty(), "{odd}");
            let twitch = Twitch::new(http, account());
            assert!(matches!(twitch.inventory().await, Err(Error::Data(_))), "{odd}");
            assert!(!matches!(twitch.progress().await, Ok(Value::Object(_))), "{odd}");
            assert!(matches!(twitch.events().await, Err(Error::Data(_))), "{odd}");
            assert!(twitch.picture().await.is_none() && !twitch.claim("x").await.unwrap(), "{odd}");
            assert!(twitch.channels("rust").await.unwrap().is_empty(), "{odd}");
            assert!(twitch.links(&["one".into()]).await.is_ok_and(|links| links.is_empty()) || !odd.contains("users"));
            assert!(twitch.favorites(&["one".into()]).await.is_ok_and(|all| all.is_empty()) || !odd.contains("users"));
            assert_eq!(twitch.open_chest("one").await.unwrap(), 0, "{odd}");
            assert!(twitch.codes().await.is_err() && twitch.playback("one").await.is_err(), "{odd}");
            assert!(twitch.live("one").await.unwrap().is_none(), "{odd}");
        }
        let chest = r#"{"data":{"channel":{"id":"c","self":{"communityPoints":{"balance":-5,"availableClaim":{"id":"x"}}}},"claimCommunityPoints":{"currentPoints":9223372036854775807}}}"#;
        assert_eq!(Twitch::new(says(chest), account()).open_chest("one").await.unwrap(), MOST_POINTS);
    }

    #[tokio::test]
    async fn old_campaigns_do_not_pile_up_while_the_copy_keeps_changing() {
        let (world, http, dir) = offered().await;
        let (mut list, mut seen, now) = (List::load(&dir), 0, crate::campaign::now());
        list.fetch(&http, now, &mut seen).await.unwrap();
        world.lock().unwrap().list_status = 503;
        for round in 0..4 {
            let one = |n: usize| {
                json!({"id": format!("{round}-{n}"), "name": "x", "status": "ACTIVE", "game": {"id": "g", "name": "G"},
                "startAt": "2026-12-01T00:00:00Z", "endAt": "2036-12-30T00:00:00Z", "drops": []})
            };
            let copy = json!({"campaigns": (0..4000 + round).map(one).collect::<Vec<_>>()}).to_string();
            world.lock().unwrap().copies.insert("drops.json", copy);
            list.fetch(&http, now + (3 + round as i64) * 3600, &mut seen).await.unwrap();
        }
        assert_eq!((list.all.len() - events(&list.all), events(&list.all)), (crate::campaign::MOST_LISTED, 5));
        assert!(list.all.iter().any(|c| c.id == "3-0") && crate::campaign::cut(&list.all).is_some());
    }

    #[test]
    fn an_event_of_a_game_gets_the_cover_that_the_list_has_for_that_game() {
        let mut list = List::load(&crate::account::tests::temp_dir());
        list.all = parse_list(crate::campaign::tests::LIST).unwrap();
        let (first, mut bare) = (list.all[0].clone(), list.all[0].clone());
        bare.game.cover.clear();
        list.all.insert(0, bare.clone());
        let event = |slug: &str| {
            let game = crate::campaign::Game { slug: slug.into(), ..bare.game.clone() };
            Campaign { event: true, game, ..bare.clone() }
        };
        list.join(vec![event("game"), event("")]);
        let covers: Vec<&str> = list.all.iter().filter(|c| c.event).map(|c| c.game.cover.as_str()).collect();
        assert_eq!((covers, first.game.cover.is_empty()), (vec![first.game.cover.as_str(), ""], false));
    }
}

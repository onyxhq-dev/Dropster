use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, Method, RequestBuilder, Upgraded, Url};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval_at, timeout_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use crate::account::Account;
use crate::campaign::{
    CLAIM_TIME, Campaign, Channel, Game, Inventory, LONGEST_ID, MOST_DROPS, MOST_LISTED, MOST_MINUTES, Reward,
    TimedDrop, label, picture, seconds, site,
};
use crate::error::{Error, Result};
use crate::http::Http;
use crate::twitch::{Friend, Show};
use crate::watch::Poll;

pub const KICK: &str = "kick";

const HOME: &str = "https://kick.com";
const API: &str = "https://web.kick.com/api/v1";
const SOCKET: &str = "https://websockets.kick.com/viewer/v1";
const PICTURES: &str = "https://ext.cdn.kick.com";
const PAGE: &str = "e1393935a959b4020a4491574f6490129f678acdaa92760471263db43487f823";

const WATCHING: u64 = 1;
const LONGEST_TOKEN: usize = 2000;
const LONGEST_SLUG: usize = 60;
const MOST_LIVE: usize = 100;
const MOST_LOST: u8 = 2;
const LONGEST_MESSAGE: usize = 64 * 1024;

const SECOND: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 1000 });
const HELLO_EVERY: u32 = 15;
const PING_EVERY: u32 = 30;
const SEEN_EVERY: u32 = 120;
const SILENCE: u32 = 90;

pub fn token_in(text: &str) -> Option<String> {
    let cookie = text.split(';').find_map(|part| part.trim().strip_prefix("session_token="));
    let token = cookie.unwrap_or(text).trim().trim_matches('"');
    let token = token.strip_prefix("Bearer ").unwrap_or(token).trim().replace("%7C", "|").replace("%7c", "|");
    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    let right = match token.split_once('|') {
        Some((id, secret)) => word(id) && word(secret),
        None => token.strip_prefix("kat_").is_some_and(word),
    };
    (right && token.len() <= LONGEST_TOKEN).then_some(token)
}

pub fn is_slug(name: &str) -> bool {
    let letter = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-';
    (1..=LONGEST_SLUG).contains(&name.len()) && name.bytes().all(letter)
}

async fn send(http: &Http, token: Option<&str>, make: impl Fn(&Client) -> RequestBuilder) -> Result<(u16, Value)> {
    let (status, body) = http.send(|c| dress(make(c), token)).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or_default()))
}

fn dress(request: RequestBuilder, token: Option<&str>) -> RequestBuilder {
    let request = request.header("user-agent", "rust-client").header("origin", HOME).header("x-client-token", PAGE);
    match token {
        Some(token) => request.header("authorization", format!("Bearer {token}")),
        None => request,
    }
}

fn check_answer(status: u16, answer: Value) -> Result<Value> {
    match status {
        200..=299 => Ok(answer),
        _ if signed_out(status, &answer) => Err(Error::Login),
        _ => Err(Error::Status(status)),
    }
}

fn signed_out(status: u16, answer: &Value) -> bool {
    status == 401 || status == 403 && (answer["data"]["type"] == "Forbidden" || answer["message"] == "Forbidden")
}

async fn ask(http: &Http, token: Option<&str>, address: &str) -> Result<Value> {
    let (status, answer) = send(http, token, |c| c.get(address)).await?;
    check_answer(status, answer)
}

pub async fn campaigns(http: &Http, now: i64) -> Result<Vec<Campaign>> {
    read_list(&ask(http, None, &format!("{API}/drops/campaigns")).await?, now)
}

pub async fn sign_in(http: &Http, token: String) -> Result<Account> {
    let user = user(http, &token).await?;
    Ok(Account {
        client_id: KICK.into(),
        access_token: token,
        user_id: format!("{KICK}:{}", user["id"].as_u64().ok_or(Error::Data("login check"))?),
        login: user["username"].as_str().map(label).ok_or(Error::Data("login check"))?,
        device_id: String::new(),
    })
}

async fn user(http: &Http, token: &str) -> Result<Value> {
    match ask(http, Some(token), &format!("{HOME}/api/v1/user")).await? {
        Value::Object(user) if user.is_empty() => Err(Error::Login),
        user @ Value::Object(_) => Ok(user),
        _ => Err(Error::Data("login check")),
    }
}

fn read_list(answer: &Value, now: i64) -> Result<Vec<Campaign>> {
    let list = answer["data"].as_array().ok_or(Error::Data("campaign list"))?;
    let read = |raw: &Value| {
        let campaign = read_campaign(raw)?;
        let over = campaign.ends_at + CLAIM_TIME <= now || (raw["status"] == "expired" && now < campaign.ends_at);
        (!over).then_some(campaign)
    };
    Ok(list.iter().filter_map(read).take(MOST_LISTED).collect())
}

fn read_campaign(raw: &Value) -> Option<Campaign> {
    let id = |v: &Value| v.as_str().filter(|id| (1..=LONGEST_ID / 2).contains(&id.len())).map(str::to_owned);
    let (own, game) = (id(&raw["id"])?, &raw["category"]);
    let (starts_at, ends_at) = (seconds(raw["starts_at"].as_str()?)?, seconds(raw["ends_at"].as_str()?)?);
    let free = raw["connect_url"].as_str().unwrap_or_default().is_empty();
    let more = raw["rule"]["id"].as_u64().is_some_and(|rule| rule != WATCHING);
    let rewards = raw["rewards"].as_array().filter(|all| all.len() <= MOST_DROPS)?;
    let drop = |reward: &Value| {
        let name = label(reward["name"].as_str().unwrap_or_default());
        let badge = free || matches!(reward["in_app_reward_type"].as_str(), Some("badge" | "emote"));
        let image = reward["image_url"].as_str().map(|path| format!("{PICTURES}/{path}"));
        let required = reward["required_units"].as_u64().unwrap_or(0).min(MOST_MINUTES.into()) as u32;
        let id = id(&reward["id"])?;
        Some(TimedDrop {
            id: format!("{own}/{id}"),
            name: name.clone(),
            starts_at,
            ends_at,
            required,
            minutes: 0,
            needs_sub: more,
            ball: None,
            after: Vec::new(),
            rewards: vec![Reward { id, name, badge, image: picture(image), link: String::new() }],
            claimed: false,
            claim_id: None,
            times: 1,
            every: 0,
            done: 0,
            opens: 0,
            wear: None,
            skip: false,
        })
    };
    let channels = raw["channels"].as_array().into_iter().flatten();
    let category = game["id"].as_u64()?.to_string();
    Some(Campaign {
        name: label(raw["name"].as_str()?),
        game: Game {
            id: category.clone(),
            name: label(game["name"].as_str()?),
            slug: category,
            cover: picture(game["image_url"].as_str().map(str::to_owned)),
        },
        starts_at,
        ends_at,
        linked: None,
        link_url: site(raw["connect_url"].as_str()),
        allowed: channels.filter_map(|c| c["slug"].as_str()).filter(|slug| is_slug(slug)).map(str::to_owned).collect(),
        live: Vec::new(),
        drops: rewards.iter().map(drop).collect::<Option<_>>()?,
        event: false,
        places: Vec::new(),
        skip: false,
        id: own,
    })
}

fn read_progress(raw: &Value) -> Option<Value> {
    let id = raw["id"].as_str()?;
    let drop = |reward: &Value| {
        let part = reward["progress"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0);
        let minutes = (part * reward["required_units"].as_f64()? + 0.01) as u32;
        let drop = format!("{id}/{}", reward["id"].as_str()?);
        let standing =
            json!({"currentMinutesWatched": minutes, "isClaimed": reward["claimed"] == true, "dropInstanceID": drop});
        Some(json!({"id": drop, "self": standing}))
    };
    let drops: Vec<Value> = raw["rewards"].as_array()?.iter().filter_map(drop).collect();
    Some(json!({"id": id, "timeBasedDrops": drops}))
}

pub struct Kick {
    http: Http,
    pub account: Account,
}

impl Kick {
    pub fn new(http: Http, account: Account) -> Kick {
        Kick { http, account }
    }

    fn token(&self) -> Option<&str> {
        Some(&self.account.access_token)
    }

    pub async fn check(&self) -> Result<()> {
        user(&self.http, &self.account.access_token).await.map(drop)
    }

    pub async fn picture(&self) -> Option<String> {
        let user = user(&self.http, &self.account.access_token).await.ok()?;
        Some(picture(user["profilepic"].as_str().map(str::to_owned))).filter(|address| !address.is_empty())
    }

    pub async fn inventory(&self, known: &[&[Campaign]]) -> Result<Inventory> {
        let (progress, mut mine) = (self.progress().await?, Inventory::default());
        known.iter().for_each(|list| mine.update(&progress, list));
        Ok(mine)
    }

    pub async fn progress(&self) -> Result<Value> {
        let answer = ask(&self.http, self.token(), &format!("{API}/drops/progress")).await?;
        let mine: Vec<Value> = match &answer["data"] {
            Value::Array(all) => all.iter().filter_map(read_progress).collect(),
            Value::Null if answer.is_object() => Vec::new(),
            Value::Object(none) if none.is_empty() => Vec::new(),
            _ => return Err(Error::Data("progress")),
        };
        Ok(json!({"dropCampaignsInProgress": mine}))
    }

    pub async fn claim(&self, id: &str) -> Result<bool> {
        let (campaign, reward) = id.split_once('/').ok_or(Error::Data("claim"))?;
        let body = json!({"reward_id": reward, "campaign_id": campaign}).to_string();
        let post = |c: &Client| {
            c.post(format!("{API}/drops/claim")).header("content-type", "application/json").body(body.clone())
        };
        let (status, answer) = send(&self.http, self.token(), post).await?;
        let told = &answer["data"];
        if signed_out(status, &answer) {
            self.check().await?;
            return Ok(false);
        }
        if told["connect_url"].as_str().is_some_and(|address| !address.is_empty()) {
            return Err(Error::Unlinked);
        }
        match told["type"].as_str() {
            Some(kind) if kind.to_uppercase().contains("ALREADY") => Ok(true),
            Some(_) => Ok(false),
            None => {
                check_answer(status, answer)?;
                let progress = self.progress().await?;
                let mine = progress["dropCampaignsInProgress"].as_array().into_iter().flatten();
                let mut drops = mine.filter_map(|c| c["timeBasedDrops"].as_array()).flatten();
                Ok(drops.any(|d| d["id"] == id && d["self"]["isClaimed"] == true))
            }
        }
    }

    pub async fn channels(&self, category: &str) -> Result<Vec<Channel>> {
        let query = format!("limit={MOST_LIVE}&sort=viewer_count_desc&category_id={category}");
        let answer = ask(&self.http, None, &format!("{API}/livestreams?{query}")).await?;
        let list = answer["data"]["livestreams"].as_array().ok_or(Error::Data("live channels"))?;
        let channel = |live: &Value| {
            Some(Channel {
                id: live["channel"]["id"].as_u64()?.to_string(),
                login: live["channel"]["slug"].as_str().filter(|slug| is_slug(slug))?.to_owned(),
                viewers: live["viewer_count"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
            })
        };
        Ok(list.iter().filter_map(channel).take(MOST_LIVE).collect())
    }

    pub async fn live(&self, slug: &str) -> Result<Option<Show>> {
        if !is_slug(slug) {
            return Ok(None);
        }
        let answer = match ask(&self.http, None, &format!("{HOME}/api/v2/channels/{slug}")).await {
            Err(Error::Status(404)) => return Ok(None),
            answer => answer?,
        };
        let (channel, live) = (answer["id"].as_u64().ok_or(Error::Data("channel"))?, &answer["livestream"]);
        let game = &live["categories"][0];
        Ok(live["id"].as_u64().filter(|_| live["is_live"] == true).map(|part| Show {
            game: game["id"].as_u64().map(|id| id.to_string()).unwrap_or_default(),
            game_name: label(game["name"].as_str().unwrap_or_default()),
            channel: channel.to_string(),
            broadcast: part.to_string(),
        }))
    }

    pub async fn favorites(&self, slugs: &[String]) -> Vec<Friend> {
        let mut live = Vec::new();
        for slug in slugs {
            match self.live(slug).await {
                Ok(Some(show)) => live.push(Friend { login: slug.clone(), game: show.game, campaigns: Vec::new() }),
                Err(e) if e.retryable() => break,
                _ => {}
            }
        }
        live
    }

    async fn connect(&self, channel: &str) -> Result<Upgraded> {
        let user = self.account.user_id.trim_start_matches(KICK).trim_start_matches(':');
        let who = |c: &Client| c.get(format!("{SOCKET}/token")).header("x-chatroom", channel).header("x-user-id", user);
        let (status, answer) = send(&self.http, self.token(), who).await?;
        if signed_out(status, &answer) {
            self.check().await?;
            return Err(Error::Status(status));
        }
        let answer = check_answer(status, answer)?;
        let pass = answer["data"]["token"].as_str().ok_or(Error::Data("viewer token"))?;
        let address = Url::parse_with_params(&format!("{SOCKET}/connect"), [("token", pass)])
            .map_err(|_| Error::Data("viewer token"))?;
        let mut key = [0; 16];
        getrandom::fill(&mut key).map_err(|_| Error::Data("random numbers"))?;
        let key = BASE64_STANDARD.encode(key);
        let open = |c: &Client| {
            dress(c.request(Method::GET, address.clone()), None)
                .header("connection", "Upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", &key)
        };
        self.http.upgrade(open).await
    }
}

pub struct Viewer {
    slug: String,
    part: String,
    lost: u8,
    task: Option<JoinHandle<()>>,
}

impl Viewer {
    pub fn new(slug: &str) -> Viewer {
        Viewer { slug: slug.to_owned(), part: String::new(), lost: 0, task: None }
    }

    pub async fn poll(&mut self, kick: &Kick) -> Result<Poll> {
        if let Some(task) = &self.task {
            if !task.is_finished() {
                self.lost = 0;
                return Ok(Poll::Watched(1));
            }
            self.task = None;
            self.lost += 1;
        }
        if self.lost > MOST_LOST {
            return Err(Error::Data("viewer connection"));
        }
        let Some(show) = kick.live(&self.slug).await? else {
            return Ok(Poll::Ended);
        };
        let own = ask(&kick.http, None, &format!("{API}/channels/{}/livestream", self.slug)).await?;
        let Some(stream) = own["data"]["livestream"]["id"].as_str() else {
            return Ok(Poll::Ended);
        };
        let number = |id: &str| id.parse::<u64>().unwrap_or(0);
        let channel = number(&show.channel);
        let hello = json!({"type": "channel_handshake", "data": {"message": {"channelId": channel}}});
        let seen = json!({"type": "user_event", "data": {"message": {
            "name": "tracking.user.watch.livestream", "channel_id": channel,
            "livestream_id": number(&show.broadcast), "vod_id": stream,
        }}});
        let refused = |e| if matches!(e, Error::Login) { e } else { Error::Busy };
        let line = kick.connect(&show.channel).await.map_err(refused)?;
        self.part = show.broadcast;
        self.task = Some(tokio::spawn(stay(line, hello.to_string(), seen.to_string())));
        Ok(Poll::Refused)
    }

    pub fn follow(&mut self, part: &str) {
        if self.part != part {
            self.stop();
        }
    }

    fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn stay(line: Upgraded, hello: String, seen: String) {
    let limits =
        WebSocketConfig::default().max_message_size(Some(LONGEST_MESSAGE)).max_frame_size(Some(LONGEST_MESSAGE));
    let mut socket = WebSocketStream::from_raw_socket(line, Role::Client, Some(limits)).await;
    let now = Instant::now();
    let every = |seconds: u32, first: Instant| {
        let mut clock = interval_at(first, SECOND * seconds);
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        clock
    };
    let (mut hellos, mut events) = (every(HELLO_EVERY, now), every(SEEN_EVERY, now));
    let mut pings = every(PING_EVERY, now + SECOND * PING_EVERY);
    let mut heard = now;
    loop {
        let text = tokio::select! {
            biased;
            _ = hellos.tick() => hello.as_str(),
            _ = events.tick() => seen.as_str(),
            _ = pings.tick() => r#"{"type":"ping"}"#,
            got = timeout_at(heard + SECOND * SILENCE, socket.next()) => {
                let Ok(Some(Ok(message))) = got else {
                    return;
                };
                heard = Instant::now();
                match message {
                    Message::Text(text) if text.trim() == "{}" => "{}",
                    _ => continue,
                }
            }
        };
        if socket.send(Message::text(text)).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{KICK_TOKEN, Shared, World, serve};
    use std::sync::{Arc, Mutex};
    use tokio::time::sleep;

    const LIST: &[u8] = include_bytes!("../tests/fixtures/kick-campaigns.json");
    const NOW: i64 = 1_798_000_000;

    async fn kick(world: World) -> (Shared, Kick) {
        let world = Arc::new(Mutex::new(world));
        let http = Http::fake(serve(&world).await);
        let account = Account {
            client_id: KICK.into(),
            access_token: KICK_TOKEN.into(),
            user_id: "kick:42".into(),
            login: "Some_One".into(),
            device_id: String::new(),
        };
        (world, Kick::new(http, account))
    }

    fn rust() -> World {
        let mut w = World::new(1_800_000_000);
        w.campaign("rust", "Rust", 48, &[("r1", 15), ("r2", 30)]);
        w.channel("rust-one", "Rust");
        w
    }

    fn list() -> Vec<Campaign> {
        read_list(&serde_json::from_slice(LIST).unwrap(), NOW).unwrap()
    }

    #[test]
    fn reads_the_list_without_what_is_over() {
        let all = list();
        assert_eq!(
            all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["Rustmas 2026", "Sunset Drop", "Coming soon"]
        );
        let rust = &all[0];
        assert_eq!((rust.game.name.as_str(), rust.game.slug.as_str(), rust.linked), ("Rust", "13", None));
        assert_eq!(rust.game.cover, "https://files.kick.com/images/subcategories/13/banner/coajjj.jpg");
        assert_eq!(rust.link_url.as_deref(), Some("https://kick.facepunch.com/"));
        let drop = &rust.drops[1];
        assert_eq!((drop.name.as_str(), drop.required, drop.free()), ("Christmas Cookie Knife", 120, false));
        assert_eq!(drop.id, "01M9XNPQMCG988YK7G7R974AQZ/01M9XNAYFVEAHXXAD2QSH40RSD");
        assert!(drop.image().starts_with("https://ext.cdn.kick.com/drops/reward-image/"), "{}", drop.image());
        assert!(all[1].free() && all[1].link_url.is_none());
        assert_eq!(all[2].allowed, ["valorant", "some-channel_2"]);
        assert!(all[2].starts_at > rust.starts_at);
        let mut raw: Value = serde_json::from_slice(LIST).unwrap();
        let ended = seconds("2026-10-06T11:00:00Z").unwrap();
        assert_eq!(read_list(&raw, ended + 60).unwrap().len(), 4);
        assert_eq!(read_list(&raw, ended + CLAIM_TIME).unwrap().len(), 3);
        raw["data"][0]["status"] = "expired".into();
        assert_eq!(read_list(&raw, NOW).unwrap()[0].name, "Sunset Drop");
    }

    #[test]
    fn a_reward_that_needs_more_than_watching_is_not_mined() {
        let mut raw: Value = serde_json::from_slice(LIST).unwrap();
        raw["data"][0]["rule"] = serde_json::json!({"id": 2, "name": "Gift to redeem"});
        let all = read_list(&raw, NOW).unwrap();
        assert!(all[0].drops.iter().all(|d| d.needs_sub) && all[1].drops.iter().all(|d| !d.needs_sub));
    }

    #[test]
    fn a_strange_list_is_an_error_and_a_strange_campaign_is_left_out() {
        for bad in ["{}", "[]", r#"{"data": {}}"#, "null"] {
            assert!(read_list(&serde_json::from_str(bad).unwrap(), NOW).is_err(), "{bad}");
        }
        let mut raw: Value = serde_json::from_slice(LIST).unwrap();
        raw["data"][0]["id"] = Value::from("x".repeat(300));
        raw["data"][1]["ends_at"] = Value::Null;
        assert_eq!(read_list(&raw, NOW).unwrap().len(), 1);
        let mut raw: Value = serde_json::from_slice(LIST).unwrap();
        raw["data"][0]["connect_url"] = Value::from("javascript:alert(1)");
        raw["data"][0]["category"]["image_url"] = Value::from("https://evil.example/x.jpg");
        raw["data"][0]["rewards"][0]["image_url"] = Value::from("x\" onerror=1");
        let bad = &read_list(&raw, NOW).unwrap()[0];
        assert_eq!((bad.link_url.as_deref(), bad.game.cover.as_str(), bad.drops[0].image()), (None, "", ""));
        assert!(!bad.free());
    }

    #[test]
    fn the_login_is_found_in_what_people_paste() {
        for text in [
            "kat_Ab-1_2",
            "  kat_Ab-1_2\n",
            "session_token=kat_Ab-1_2",
            "Bearer kat_Ab-1_2",
            "a=1; session_token=kat_Ab-1_2; b=2",
            "\"kat_Ab-1_2\"",
        ] {
            assert_eq!(token_in(text).as_deref(), Some("kat_Ab-1_2"), "{text}");
        }
        assert_eq!(token_in("123%7CaB9").as_deref(), Some("123|aB9"));
        assert_eq!(token_in("123|aB9").as_deref(), Some("123|aB9"));
        for bad in [
            "",
            "hello",
            "kat_",
            "kat_a b",
            "kat_a\r\nx: y",
            "|",
            "12|",
            "a|b\u{e9}",
            &format!("kat_{}", "x".repeat(3000)),
        ] {
            assert_eq!(token_in(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn names_on_kick_may_have_a_dash() {
        assert!(is_slug("rust-one") && is_slug("korekore_ch") && is_slug("7"));
        for bad in ["", "Rust", "a b", "a/b", "..", "a?b", &"x".repeat(100)] {
            assert!(!is_slug(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_login_names_the_account_and_an_empty_answer_is_a_guest() {
        let (world, kick) = kick(rust()).await;
        let account = sign_in(&kick.http, KICK_TOKEN.into()).await.unwrap();
        assert_eq!(
            (account.client_id.as_str(), account.user_id.as_str(), account.login.as_str()),
            (KICK, "kick:42", "Some_One")
        );
        assert!(matches!(sign_in(&kick.http, "kat_other".into()).await, Err(Error::Login)));
        assert_eq!(kick.picture().await.as_deref(), Some("https://files.kick.com/images/user/42/me.webp"));
        kick.check().await.unwrap();
        world.lock().unwrap().token_bad = true;
        assert!(matches!(kick.check().await, Err(Error::Login)));
        assert!(matches!(kick.progress().await, Err(Error::Login)));
    }

    #[tokio::test]
    async fn a_blocked_request_does_not_end_the_login() {
        let (world, kick) = kick(rust()).await;
        world.lock().unwrap().walled = true;
        assert!(matches!(kick.check().await, Err(Error::Status(403))));
        assert!(matches!(kick.progress().await, Err(Error::Status(403))));
        assert!(matches!(kick.claim("rust/r1").await, Err(Error::Status(403))));
    }

    #[tokio::test]
    async fn progress_is_told_in_minutes() {
        let (world, kick) = kick(rust()).await;
        let known = campaigns(&kick.http, 1_800_000_000).await.unwrap();
        assert!(kick.inventory(&[&known]).await.unwrap().campaigns.is_empty());
        for minutes in 1..=30 {
            world.lock().unwrap().minutes.insert("r2".into(), minutes);
            let mine = kick.inventory(&[&known]).await.unwrap();
            assert_eq!(mine.campaigns[0].drops[1].minutes, minutes);
        }
        world.lock().unwrap().claimed.insert("r2".into());
        let mine = kick.inventory(&[&known]).await.unwrap();
        assert_eq!(mine.campaigns[0].drops.iter().map(|d| d.claimed).collect::<Vec<_>>(), [false, true]);
        assert_eq!((mine.campaigns[0].name.as_str(), mine.campaigns[0].linked), ("Campaign rust", None));
    }

    #[tokio::test]
    async fn a_claim_counts_once_kick_shows_it() {
        let (world, kick) = kick(rust()).await;
        let change = |to: fn(&mut World)| to(&mut world.lock().unwrap());
        change(|w| w.minutes.extend([("r1".into(), 15)]));
        change(|w| w.campaigns[0].linked = false);
        assert!(matches!(kick.claim("rust/r1").await, Err(Error::Unlinked)));
        change(|w| (w.campaigns[0].linked, w.refuses_claims) = (true, true));
        assert!(!kick.claim("rust/r1").await.unwrap());
        change(|w| w.refuses_claims = false);
        assert!(kick.claim("rust/r1").await.unwrap());
        assert!(kick.claim("rust/r1").await.unwrap());
        assert!(kick.claim("rust").await.is_err());
        change(|w| w.token_bad = true);
        assert!(matches!(kick.claim("rust/r1").await, Err(Error::Login)));
    }

    #[tokio::test]
    async fn finds_who_is_live() {
        let (world, kick) = kick(rust()).await;
        world.lock().unwrap().channel("other", "Other");
        world.lock().unwrap().channel("off", "Rust").on = false;
        let game = campaigns(&kick.http, 1_800_000_000).await.unwrap()[0].game.clone();
        let live = kick.channels(&game.slug).await.unwrap();
        assert_eq!(live.iter().map(|c| (c.login.as_str(), c.viewers)).collect::<Vec<_>>(), [("rust-one", 5)]);
        let show = kick.live("rust-one").await.unwrap().unwrap();
        assert_eq!((show.game.as_str(), show.game_name.as_str()), (game.id.as_str(), "Rust"));
        assert!(kick.live("off").await.unwrap().is_none() && kick.live("nobody").await.unwrap().is_none());
        let asked = ["off", "rust-one", "nobody", "other"].map(str::to_owned);
        let live: Vec<String> = kick.favorites(&asked).await.into_iter().map(|f| f.login).collect();
        assert_eq!(live, ["rust-one", "other"]);
        let public =
            |(what, auth): &(String, bool)| !auth || !what.contains("channels") && !what.contains("livestreams");
        assert!(world.lock().unwrap().log.iter().all(public), "the login goes only where it is needed");
    }

    async fn until(world: &Shared, what: &str, right: impl Fn(&World) -> bool) {
        for _ in 0..600 {
            if right(&world.lock().unwrap()) {
                return;
            }
            sleep(Duration::from_millis(20)).await;
        }
        panic!("{what} never happened");
    }

    fn told(world: &World, kind: &str) -> usize {
        world.heard.iter().filter(|said| said["type"] == kind).count()
    }

    #[tokio::test]
    async fn watching_says_it_again_and_again_until_it_is_left() {
        let (world, kick) = kick(rust()).await;
        let mut viewer = Viewer::new("rust-one");
        assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Refused));
        until(&world, "the first signs", |w| told(w, "channel_handshake") > 0 && told(w, "user_event") > 0).await;
        assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Watched(_)));
        until(&world, "the answer to the heartbeat", |w| w.heard.iter().any(|said| *said == serde_json::json!({})))
            .await;
        sleep(Duration::from_secs(11)).await;
        assert!(
            matches!(viewer.poll(&kick).await.unwrap(), Poll::Watched(_)),
            "ended with the time limit of a request"
        );
        assert!(told(&world.lock().unwrap(), "user_event") > 1 && told(&world.lock().unwrap(), "ping") > 1);
        assert!(told(&world.lock().unwrap(), "channel_handshake") > 4);
        assert_eq!(world.lock().unwrap().sockets, 1);
        drop(viewer);
        sleep(Duration::from_millis(200)).await;
        let before = world.lock().unwrap().heard.len();
        sleep(SECOND * 20).await;
        assert_eq!(world.lock().unwrap().heard.len(), before, "still watching after it was left");
    }

    #[tokio::test]
    async fn a_new_part_of_the_stream_gets_a_new_connection() {
        let (world, kick) = kick(rust()).await;
        let mut viewer = Viewer::new("rust-one");
        viewer.poll(&kick).await.unwrap();
        viewer.follow("1");
        assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Watched(_)));
        world.lock().unwrap().channels[0].part = 2;
        viewer.follow("2");
        assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Refused));
        until(&world, "the new connection", |w| w.heard.iter().any(|s| s["data"]["message"]["vod_id"] == "vod-2"))
            .await;
        world.lock().unwrap().channels[0].on = false;
        viewer.follow("3");
        assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Ended));
    }

    #[tokio::test]
    async fn a_connection_that_always_breaks_is_given_up() {
        let (world, kick) = kick(rust()).await;
        world.lock().unwrap().hangs_up = true;
        let mut viewer = Viewer::new("rust-one");
        for n in 1..=3 {
            assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Refused), "{n}");
            until(&world, "the connection", |w| w.sockets == n).await;
            sleep(Duration::from_millis(200)).await;
        }
        assert!(viewer.poll(&kick).await.is_err());
    }

    #[tokio::test]
    async fn a_silent_connection_is_opened_again() {
        let (world, kick) = kick(rust()).await;
        world.lock().unwrap().mute = true;
        let mut viewer = Viewer::new("rust-one");
        viewer.poll(&kick).await.unwrap();
        sleep(SECOND * 60).await;
        assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Watched(_)));
        sleep(SECOND * 45).await;
        assert!(matches!(viewer.poll(&kick).await.unwrap(), Poll::Refused));
        until(&world, "the second connection", |w| w.sockets == 2).await;
    }

    #[tokio::test]
    async fn no_error_shows_the_login() {
        let (_, kick) = kick(rust()).await;
        let mut bad = kick.account.clone();
        bad.access_token = "kat_SECRET\n".into();
        let e = Kick::new(Http::new(), bad).progress().await.unwrap_err();
        assert!(!format!("{e} {e:?}").contains("SECRET"));
    }

    #[tokio::test]
    async fn favorites_stop_when_kick_does_not_answer() {
        let (world, kick) = kick(rust()).await;
        world.lock().unwrap().down = true;
        assert!(kick.favorites(&["a", "b", "c"].map(str::to_owned)).await.is_empty());
        assert_eq!(world.lock().unwrap().asked("/channels/"), 1);
    }
}

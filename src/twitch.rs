use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::sleep;

use crate::account::{Account, identity, write_file};
use crate::campaign::{Campaign, Channel, Inventory, parse_inventory, parse_list};
use crate::error::{Error, Result};
use crate::http::Http;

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
const MOST_LOGINS: usize = 100;

const GQL: &str = "https://gql.twitch.tv/gql";
const LIST: &str = "https://dropsalerts.com/api/twitch/drops";
const LIST_FILE: &str = "campaigns.json";
const ETAG_FILE: &str = "campaigns.etag";
const NET_PAUSE: i64 = 10;
pub const LIST_PAUSE: i64 = 5 * 60;
const LONGEST_WAIT: u32 = 3600;
const PACE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 200 });

pub struct Twitch {
    pub http: Http,
    pub account: Account,
}

impl Twitch {
    pub fn new(http: Http, account: Account) -> Twitch {
        Twitch { http, account }
    }

    pub async fn inventory(&self) -> Result<Inventory> {
        let mut answer = self.gql(&INVENTORY, json!({"fetchRewardCampaigns": false})).await?;
        parse_inventory(&answer["data"]["currentUser"]["inventory"].take())
    }

    pub async fn progress(&self) -> Result<Value> {
        let mut answer = self.ask("Progress", json!({"operationName": "Progress", "query": PROGRESS})).await?;
        match answer["data"]["currentUser"].take() {
            Value::Object(mut user) => Ok(user.remove("inventory").unwrap_or_default()),
            _ => Err(Error::Data("progress")),
        }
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

    pub async fn live_game(&self, login: &str) -> Result<Option<String>> {
        let answer = self.gql(&STREAM, json!({"channel": login})).await?;
        let user = &answer["data"]["user"];
        if user["stream"].is_null() {
            return Ok(None);
        }
        Ok(user["broadcastSettings"]["game"]["id"].as_str().map(str::to_owned))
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
            _ if op == "Links" && answer["data"]["users"].is_array() => {}
            m if BUSY.contains(&m) => return Err(Error::Busy),
            "server error" if op != INVENTORY.0 && answer["data"].is_object() => {}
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

fn read_channels(answer: &Value) -> Vec<Channel> {
    let edges = answer["data"]["game"]["streams"]["edges"].as_array();
    let channel = |edge: &Value| {
        let owner = &edge["node"]["broadcaster"];
        Some(Channel {
            id: owner["id"].as_str()?.to_owned(),
            login: owner["login"].as_str()?.to_owned(),
            viewers: edge["node"]["viewersCount"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
        })
    };
    edges.into_iter().flatten().filter_map(channel).collect()
}

pub struct List {
    dir: PathBuf,
    etag: Option<String>,
    all: Vec<Campaign>,
    turn: u32,
    next: i64,
    failed: bool,
}

impl List {
    pub fn load(dir: &Path) -> List {
        let stored = std::fs::read(dir.join(LIST_FILE)).ok().and_then(|body| parse_list(&body).ok());
        let etag = stored.is_some().then(|| std::fs::read_to_string(dir.join(ETAG_FILE)).ok()).flatten();
        let turn = u32::from(stored.is_some());
        List { dir: dir.to_owned(), etag, all: stored.unwrap_or_default(), turn, next: 0, failed: false }
    }

    pub fn news(&self, seen: &mut u32) -> Option<Vec<Campaign>> {
        let new = *seen != self.turn;
        *seen = self.turn;
        new.then(|| self.all.clone())
    }

    pub async fn fetch(&mut self, http: &Http, now: i64, seen: &mut u32) -> Result<Option<Vec<Campaign>>> {
        let wait = self.next - now;
        if !(1..=i64::from(LONGEST_WAIT)).contains(&wait) {
            let (done, pause) = match self.ask(http).await {
                Err(Error::Net(text)) => (Err(Error::Net(text)), NET_PAUSE),
                Err(Error::Wait(seconds)) => (Err(Error::Wait(seconds)), i64::from(seconds)),
                done => (done, LIST_PAUSE),
            };
            (self.next, self.failed) = (now + pause, done.is_err());
            done?;
        } else if self.failed && *seen == self.turn {
            return Err(Error::Wait(wait as u32));
        }
        Ok(self.news(seen))
    }

    async fn ask(&mut self, http: &Http) -> Result<()> {
        let make = |c: &reqwest::Client| {
            let request = c.get(LIST).header("user-agent", "rust-client");
            match &self.etag {
                Some(etag) => request.header("if-none-match", etag),
                None => request,
            }
        };
        let answer = http.answer(make).await?;
        match answer.status {
            200 => {
                let list = parse_list(&answer.body)?;
                write_file(&self.dir.join(LIST_FILE), &answer.body)?;
                write_file(&self.dir.join(ETAG_FILE), answer.etag.as_deref().unwrap_or_default().as_bytes())?;
                (self.etag, self.all) = (answer.etag, list);
                self.turn += 1;
                Ok(())
            }
            304 => Ok(()),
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
                let n = s.read(&mut head).unwrap();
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
        std::fs::write(dir.join("campaigns.json"), b"half").unwrap();
        let list = List::load(&dir);
        assert!(list.all.is_empty() && list.etag.is_none());
    }
}

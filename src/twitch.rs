//! Everything that is asked from Twitch's GraphQL service, and the public campaign list.

use std::cell::Cell;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::{Instant, sleep, sleep_until};

use crate::account::{Account, identity, write_file};
use crate::campaign::{Campaign, Channel, Inventory, parse_inventory, parse_list};
use crate::error::{Error, Result};
use crate::http::Http;

struct Op(&'static str, &'static str);

// Twitch changes these from time to time. An old one is answered with `PersistedQueryNotFound`.
const INVENTORY: Op = Op("Inventory", "d86775d0ef16a63a33ad52e80eaff963b2d5b72fada7c991504a57496e1d8e4b");
const SESSION: Op = Op("DropCurrentSessionContext", "4d06b702d25d652afb9ef835d2a550031f1cf762b193523a92166f40ea3d142b");
const CLAIM: Op = Op("DropsPage_ClaimDropRewards", "a455deea71bdc9015b78eb49f4acfbce8baa7ccbedd28e549bb025bd0f751930");
const DIRECTORY: Op = Op("DirectoryPage_Game", "cb5dc816e139dcb8a118f14b4b677d59abc224a4b016c4bc2bb00a47fe0ddec4");
const STREAM: Op =
    Op("VideoPlayerStreamInfoOverlayChannel", "198492e0857f6aedead9665c81c5a06d67b25b58034649687124083ff288597d");
const PLAYBACK: Op = Op("PlaybackAccessToken", "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9");

const GQL: &str = "https://gql.twitch.tv/gql";
const LIST: &str = "https://dropsalerts.com/api/twitch/drops";
const LIST_AGE: Duration = Duration::from_secs(30 * 60);
/// At most 5 requests per second.
const PACE: Duration = Duration::from_millis(200);

/// Twitch's own minute counter for the drop it currently credits.
pub struct Session {
    pub drop_id: String,
    pub minutes: u32,
    pub required: u32,
}

pub struct Twitch {
    pub http: Http,
    pub account: Account,
    next: Cell<Option<Instant>>,
}

impl Twitch {
    pub fn new(http: Http, account: Account) -> Twitch {
        Twitch { http, account, next: Cell::new(None) }
    }

    /// The answer as Twitch sent it, and what it means.
    pub async fn inventory(&self) -> Result<(Value, Inventory)> {
        let mut answer = self.gql(&INVENTORY, json!({"fetchRewardCampaigns": false})).await?;
        let raw = answer["data"]["currentUser"]["inventory"].take();
        let inventory = parse_inventory(&raw)?;
        Ok((raw, inventory))
    }

    pub async fn session(&self, channel_id: &str) -> Result<Option<Session>> {
        read_session(&self.gql(&SESSION, json!({"channelID": channel_id, "channelLogin": ""})).await?)
    }

    /// True when the drop is theirs, also if it already was.
    pub async fn claim(&self, claim_id: &str) -> Result<bool> {
        Ok(read_claim(&self.gql(&CLAIM, json!({"input": {"dropInstanceID": claim_id}})).await?))
    }

    /// Live channels of a game with drops enabled.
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

    /// Channel id and game id, `None` when the channel is offline.
    pub async fn live_game(&self, login: &str) -> Result<Option<(String, String)>> {
        let answer = self.gql(&STREAM, json!({"channel": login})).await?;
        let user = &answer["data"]["user"];
        if user["stream"].is_null() {
            return Ok(None);
        }
        let text = |v: &Value| v.as_str().map(str::to_owned);
        Ok(text(&user["id"]).zip(text(&user["broadcastSettings"]["game"]["id"])))
    }

    /// Signature and token that open the stream's playlist.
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
        })
        .to_string();
        let mut headers = identity(&self.account.client_id, &self.account.device_id);
        let token = format!("OAuth {}", self.account.access_token);
        headers.insert("authorization", token.parse().map_err(|_| Error::Login)?);

        let mut waits = [5, 15, 45].into_iter();
        let mut outdated = [5].into_iter(); // Twitch sometimes says so by mistake, once more settles it
        loop {
            if let Some(next) = self.next.get() {
                sleep_until(next).await;
            }
            self.next.set(Some(Instant::now() + PACE));
            let sent = self.http.send(|c| c.post(GQL).headers(headers.clone()).body(body.clone())).await;
            let answer = sent.and_then(|(status, body)| check_answer(op.0, status, &body));
            let wait = match &answer {
                Err(Error::Outdated(_)) => outdated.next(),
                Err(e) if e.retryable() => waits.next(),
                _ => None,
            };
            match wait {
                Some(seconds) => sleep(Duration::from_secs(seconds)).await,
                None => return answer,
            }
        }
    }
}

/// Twitch reports most problems inside an answer with status 200.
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
            m if BUSY.contains(&m) => return Err(Error::Busy),
            // One part of the answer is missing, the rest is usable.
            "server error" if answer["data"].is_object() => {}
            m => return Err(Error::Twitch(m.to_owned())),
        }
    }
    Ok(answer)
}

fn read_session(answer: &Value) -> Result<Option<Session>> {
    let user = &answer["data"]["currentUser"];
    if !user.is_object() {
        return Err(Error::Data("drop session"));
    }
    let session = &user["dropCurrentSession"];
    let number = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    Ok((|| {
        Some(Session {
            drop_id: session["dropID"].as_str()?.to_owned(),
            minutes: number(&session["currentMinutesWatched"])?,
            required: number(&session["requiredMinutesWatched"])?,
        })
    })())
}

fn read_claim(answer: &Value) -> bool {
    let status = answer["data"]["claimDropRewards"]["status"].as_str();
    matches!(status, Some("ELIGIBLE_FOR_ALL" | "DROP_INSTANCE_ALREADY_CLAIMED"))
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

/// The public campaign list, from the data folder when that copy is younger than 30 minutes.
pub async fn campaigns(http: &Http, dir: &Path) -> Result<Vec<Campaign>> {
    let path = dir.join("campaigns.json");
    let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let stored = || parse_list(&std::fs::read(&path)?);
    if changed.is_some_and(|t| t.elapsed().is_ok_and(|age| age < LIST_AGE))
        && let Ok(list) = stored()
    {
        return Ok(list);
    }
    let fresh = match http.send(|c| c.get(LIST).header("user-agent", "rust-client")).await {
        Ok((200, body)) => parse_list(&body).map(|list| (body, list)),
        Ok((status, _)) => Err(Error::Net(format!("the campaign list service answered with status {status}"))),
        Err(e) => Err(e),
    };
    match fresh {
        Ok((body, list)) => {
            write_file(&path, &body)?;
            Ok(list)
        }
        Err(e) => {
            let list = stored().map_err(|_| e)?;
            let from = changed.and_then(|t| jiff::Timestamp::try_from(t).ok());
            println!("The campaign list is from {}, the service did not answer", from.unwrap_or_default());
            Ok(list)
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
        assert!(c(200, r#"{"errors":[{"message":"server error"}],"data":{"user":null}}"#).is_ok()); // partial answer
    }

    #[test]
    fn reads_session_and_claim() {
        let s = read_session(&json!({"data":{"currentUser":{"dropCurrentSession":{"dropID":"d","currentMinutesWatched":7,"requiredMinutesWatched":60}}}})).unwrap().unwrap();
        assert_eq!((s.drop_id.as_str(), s.minutes, s.required), ("d", 7, 60));
        assert!(read_session(&json!({"data":{"currentUser":{"dropCurrentSession":null}}})).unwrap().is_none());
        assert!(read_session(&json!({"data":{"currentUser":null}})).is_err());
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
}

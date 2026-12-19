//! Who we are for Twitch: the stored login, signing in with a code, checking and renewing it.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use reqwest::header::{HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};

use crate::campaign::now;
use crate::error::{Error, Result};
use crate::http::Http;

/// Twitch's TV app. The only one that still signs in with a code.
pub const TV: &str = "ue6666qo983tsx6so1t0vnawi233wa";
/// Twitch's Android app. The original TwitchDropsMiner signs in as this one.
pub const ANDROID: &str = "kd1unb4b3q4t58fwlpcbzcbnm76a8fp";

const TV_ORIGIN: &str = "https://android.tv.twitch.tv";
const TV_AGENT: &str =
    "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36";
const ANDROID_AGENT: &str =
    "Dalvik/2.1.0 (Linux; U; Android 16; SM-S911B Build/TP1A.220624.014) tv.twitch.android.app/31.8.0/3108006";
const OAUTH: &str = "https://id.twitch.tv/oauth2";
const FILE: &str = "account.json";

/// No `Debug`, so that it cannot be printed by accident.
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub user_id: String,
    pub login: String,
    pub device_id: String,
}

#[derive(Deserialize)]
pub struct Tokens {
    #[serde(rename = "access_token")]
    pub access: String,
    #[serde(rename = "refresh_token")]
    pub refresh: Option<String>,
}

pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub uri: String,
    pub interval: u64,
    pub expires_at: i64,
}

#[derive(Deserialize)]
pub struct Who {
    pub client_id: String,
    pub user_id: String,
    pub login: String,
    pub expires_in: u64,
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("DATA_DIR").map_or_else(|| "data".into(), PathBuf::from)
}

/// Writes a file so that a crash never leaves half of it, readable by its owner only.
pub fn write_file(path: &Path, body: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&partial)?;
    file.write_all(body)?;
    file.sync_all()?;
    drop(file);
    Ok(fs::rename(&partial, path)?)
}

/// The stored login. An unreadable file means signed out and is put aside, not deleted.
pub fn load(dir: &Path) -> Option<Account> {
    let path = dir.join(FILE);
    let body = fs::read(&path).ok()?;
    let account = serde_json::from_slice(&body).ok();
    if account.is_none() {
        let _ = fs::rename(&path, dir.join(format!("{FILE}.broken")));
    }
    account
}

impl Account {
    pub fn save(&self, dir: &Path) -> Result<()> {
        write_file(&dir.join(FILE), &serde_json::to_vec(self).expect("plain texts"))
    }
}

/// The headers that go with a client. A token only works together with the client it was made for.
pub fn identity(client_id: &str, device_id: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let mut set = |name, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    set("client-id", client_id);
    set("x-device-id", device_id);
    if client_id == ANDROID {
        set("user-agent", ANDROID_AGENT);
    } else {
        set("user-agent", TV_AGENT);
        set("origin", TV_ORIGIN);
        set("referer", &format!("{TV_ORIGIN}/"));
    }
    headers
}

pub fn new_device_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn post(http: &Http, path: &str, headers: HeaderMap, form: &[(&str, &str)]) -> Result<(u16, Vec<u8>)> {
    http.send(|c| c.post(format!("{OAUTH}/{path}")).headers(headers.clone()).form(form)).await
}

pub async fn start_login(http: &Http, device_id: &str) -> Result<DeviceCode> {
    #[derive(Deserialize)]
    struct Answer {
        device_code: String,
        user_code: String,
        verification_uri: String,
        interval: u64,
        expires_in: i64,
    }
    let (status, body) = post(http, "device", identity(TV, device_id), &[("client_id", TV), ("scopes", "")]).await?;
    if status != 200 {
        return Err(Error::Status(status));
    }
    let a: Answer = serde_json::from_slice(&body).map_err(|_| Error::Data("login code"))?;
    let uri = if a.verification_uri.contains("device-code=") {
        a.verification_uri
    } else {
        format!("{}?device-code={}", a.verification_uri, a.user_code)
    };
    Ok(DeviceCode {
        device_code: a.device_code,
        user_code: a.user_code,
        uri,
        interval: a.interval.clamp(1, 60),
        expires_at: now() + a.expires_in,
    })
}

/// `None` while the user has not confirmed the code yet.
pub async fn poll_login(http: &Http, device_id: &str, code: &DeviceCode) -> Result<Option<Tokens>> {
    let form = [
        ("client_id", TV),
        ("device_code", code.device_code.as_str()),
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
    ];
    let (status, body) = post(http, "token", identity(TV, device_id), &form).await?;
    read_poll(status, &body)
}

fn read_poll(status: u16, body: &[u8]) -> Result<Option<Tokens>> {
    match status {
        200 => serde_json::from_slice(body).map(Some).map_err(|_| Error::Data("login")),
        400 if ["authorization_pending", "slow_down"].contains(&message(body).as_str()) => Ok(None),
        400 => Err(Error::Login),
        _ => Err(Error::Status(status)),
    }
}

fn message(body: &[u8]) -> String {
    let answer: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    answer["message"].as_str().unwrap_or("no reason given").to_owned()
}

/// Asks Twitch whose login this is and how long it lasts.
pub async fn check(http: &Http, token: &str) -> Result<Who> {
    let (status, body) =
        http.send(|c| c.get(format!("{OAUTH}/validate")).header("authorization", format!("OAuth {token}"))).await?;
    match status {
        200 => serde_json::from_slice(&body).map_err(|_| Error::Data("login check")),
        401 => Err(Error::Login),
        _ => Err(Error::Status(status)),
    }
}

pub async fn renew(http: &Http, account: &Account) -> Result<Tokens> {
    let refresh = account.refresh_token.as_deref().ok_or(Error::Login)?;
    let form = [("client_id", account.client_id.as_str()), ("grant_type", "refresh_token"), ("refresh_token", refresh)];
    let (status, body) = post(http, "token", identity(&account.client_id, &account.device_id), &form).await?;
    match status {
        200 => serde_json::from_slice(&body).map_err(|_| Error::Data("renewal")),
        400 | 401 => Err(Error::Twitch(message(&body))),
        _ => Err(Error::Status(status)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("drop-miner-test-{}", new_device_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample() -> Account {
        Account {
            client_id: TV.into(),
            access_token: "a".into(),
            refresh_token: None,
            user_id: "1".into(),
            login: "someone".into(),
            device_id: new_device_id(),
        }
    }

    #[test]
    fn a_broken_account_file_means_signed_out_and_is_kept() {
        let dir = temp_dir();
        assert!(load(&dir).is_none());
        std::fs::write(dir.join("account.json"), b"{\"client_id\":\"ue").unwrap();
        assert!(load(&dir).is_none());
        assert!(dir.join("account.json.broken").exists());
        sample().save(&dir).unwrap();
        assert_eq!(load(&dir).unwrap().login, "someone");
    }

    #[test]
    fn each_client_gets_its_own_headers() {
        let tv = identity(TV, "d");
        let app = identity(ANDROID, "d");
        assert_eq!(tv["origin"], "https://android.tv.twitch.tv");
        assert_eq!(tv["referer"], "https://android.tv.twitch.tv/");
        assert!(app.get("origin").is_none() && app.get("referer").is_none());
        assert!(app["user-agent"].to_str().unwrap().contains("tv.twitch.android.app"));
        assert_eq!(app["client-id"], ANDROID);
        assert_eq!(app["x-device-id"], "d");
    }

    #[test]
    fn login_answers() {
        assert!(read_poll(400, br#"{"status":400,"message":"authorization_pending"}"#).unwrap().is_none());
        assert!(matches!(read_poll(400, br#"{"message":"invalid device code"}"#), Err(Error::Login)));
        assert!(matches!(read_poll(503, b""), Err(Error::Status(503))));
        let t = read_poll(200, br#"{"access_token":"a","refresh_token":"r"}"#).unwrap().unwrap();
        assert_eq!((t.access.as_str(), t.refresh.as_deref()), ("a", Some("r")));
    }
}

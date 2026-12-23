use std::fs;
use std::path::{Path, PathBuf};

use reqwest::header::{HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::http::Http;
use crate::kick::KICK;
use crate::vault::{Vault, erase};

pub const TV: &str = "ue6666qo983tsx6so1t0vnawi233wa";
pub const ANDROID: &str = "kd1unb4b3q4t58fwlpcbzcbnm76a8fp";

const TV_ORIGIN: &str = "https://android.tv.twitch.tv";
const TV_AGENT: &str =
    "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36";
const ANDROID_AGENT: &str =
    "Dalvik/2.1.0 (Linux; U; Android 16; SM-S911B Build/TP1A.220624.014) tv.twitch.android.app/31.8.0/3108006";
const OAUTH: &str = "https://id.twitch.tv/oauth2";
const FILE: &str = "config/account.json";

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub client_id: String,
    pub access_token: String,
    pub user_id: String,
    pub login: String,
    pub device_id: String,
}

pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub uri: String,
    pub interval: i64,
    pub lasts: i64,
}

#[derive(Deserialize)]
pub struct Who {
    pub client_id: String,
    pub user_id: String,
    pub login: String,
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("DATA_DIR").map_or_else(|| "data".into(), PathBuf::from)
}

pub fn load(vault: &Vault, dir: &Path) -> Result<Option<Account>> {
    let path = dir.join(FILE);
    let Some(body) = vault.read(&path)? else {
        return Ok(None);
    };
    let account = serde_json::from_slice(&body).ok().and_then(|mut all: Value| {
        if let Some(session) = all.get_mut("session").map(Value::take) {
            all["access_token"] = session;
        }
        serde_json::from_value(all).ok()
    });
    if account.is_none() {
        let _ = fs::rename(&path, dir.join(format!("{FILE}.broken")));
    }
    Ok(account)
}

pub fn forget(dir: &Path) -> Result<()> {
    erase(dir, FILE)
}

impl Account {
    pub fn save(&self, vault: &Vault, dir: &Path) -> Result<()> {
        let mut all = serde_json::to_value(self).expect("plain texts");
        if self.client_id == KICK {
            all["session"] = all["access_token"].take();
            all["access_token"] = "".into();
        }
        vault.write(&dir.join(FILE), all.to_string().as_bytes())
    }
}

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
        interval: i64,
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
        lasts: a.expires_in,
    })
}

pub async fn poll_login(http: &Http, device_id: &str, code: &DeviceCode) -> Result<Option<String>> {
    let form = [
        ("client_id", TV),
        ("device_code", code.device_code.as_str()),
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
    ];
    let (status, body) = post(http, "token", identity(TV, device_id), &form).await?;
    read_poll(status, &body)
}

fn read_poll(status: u16, body: &[u8]) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Tokens {
        access_token: String,
    }
    match status {
        200 => {
            let tokens: Tokens = serde_json::from_slice(body).map_err(|_| Error::Data("login"))?;
            Ok(Some(tokens.access_token))
        }
        400 if ["authorization_pending", "slow_down"].contains(&message(body).as_str()) => Ok(None),
        400 => Err(Error::Login),
        _ => Err(Error::Status(status)),
    }
}

fn message(body: &[u8]) -> String {
    let answer: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    answer["message"].as_str().unwrap_or("no reason given").to_owned()
}

pub async fn check(http: &Http, token: &str) -> Result<Who> {
    let (status, body) =
        http.send(|c| c.get(format!("{OAUTH}/validate")).header("authorization", format!("OAuth {token}"))).await?;
    match status {
        200 => serde_json::from_slice(&body).map_err(|_| Error::Data("login check")),
        401 => Err(Error::Login),
        _ => Err(Error::Status(status)),
    }
}

pub async fn revoke(http: &Http, account: &Account) -> Result<()> {
    let form = [("client_id", account.client_id.as_str()), ("token", account.access_token.as_str())];
    match post(http, "revoke", identity(&account.client_id, &account.device_id), &form).await? {
        (200 | 400, _) => Ok(()),
        (status, _) => Err(Error::Status(status)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::vault::tests::{KEY, files, holds};

    pub(crate) fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dropster-test-{}", new_device_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample() -> Account {
        Account {
            client_id: TV.into(),
            access_token: "a".into(),
            user_id: "1".into(),
            login: "someone".into(),
            device_id: new_device_id(),
        }
    }

    #[test]
    fn a_broken_account_file_means_signed_out_and_is_kept() {
        let dir = temp_dir();
        let vault = Vault::open(&dir, None);
        assert!(load(&vault, &dir).unwrap().is_none());
        crate::vault::tests::put(dir.join("config/account.json"), b"{\"client_id\":\"ue").unwrap();
        assert!(load(&vault, &dir).unwrap().is_none());
        assert!(dir.join("config/account.json.broken").exists());
        sample().save(&vault, &dir).unwrap();
        assert_eq!(load(&vault, &dir).unwrap().unwrap().login, "someone");
    }

    #[test]
    fn signing_out_also_removes_the_login_of_an_older_version() {
        for key in [None, Some(KEY)] {
            let dir = temp_dir();
            sample().save(&Vault::open(&dir, key), &dir).unwrap();
            fs::write(dir.join("account.json"), serde_json::to_vec(&sample()).unwrap()).unwrap();
            assert_eq!(Vault::open(&dir, key).stays, ["account.json"]);
            forget(&dir).unwrap();
            forget(&dir).unwrap();
            assert!(load(&Vault::open(&dir, key), &dir).unwrap().is_none() && files(&dir).is_empty());
        }
    }

    #[test]
    fn a_login_that_cannot_be_opened_is_kept_as_it_is() {
        let dir = temp_dir();
        sample().save(&Vault::open(&dir, Some(KEY)), &dir).unwrap();
        let saved = files(&dir);
        assert!(saved.len() == 1 && !holds(&saved[0].1, "someone"));
        assert!(load(&Vault::open(&dir, None), &dir).is_err());
        assert_eq!(files(&dir), saved);
        assert_eq!(load(&Vault::open(&dir, Some(KEY)), &dir).unwrap().unwrap().login, "someone");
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
        assert_eq!(read_poll(200, br#"{"access_token":"a","refresh_token":"r"}"#).unwrap().as_deref(), Some("a"));
    }

    #[test]
    fn an_older_version_never_finds_the_kick_login() {
        let (dir, mut kick) = (temp_dir(), sample());
        (kick.client_id, kick.access_token) = (KICK.into(), "kat_SECRET".into());
        kick.save(&Vault::open(&dir, None), &dir).unwrap();
        let saved: Account = serde_json::from_slice(&fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!((saved.access_token.as_str(), saved.login.as_str()), ("", "someone"));
        assert_eq!(load(&Vault::open(&dir, None), &dir).unwrap().unwrap().access_token, "kat_SECRET");
    }
}

use std::collections::HashMap;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::{Error, Result, SLOW};
use crate::http::Http;

const WORDS: [(&str, &str); 3] = [
    ("de", include_str!("../web/lang/de.json")),
    ("es", include_str!("../web/lang/es.json")),
    ("fr", include_str!("../web/lang/fr.json")),
];

const LANG: usize = 8;
const MARKUP: &str = "\\[]()*_~`|<>#";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum About {
    Claimed,
    Trouble,
    Link,
    Campaigns,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Letters {
    pub address: String,
    pub about: Vec<About>,
    pub lang: String,
}

impl Letters {
    pub fn bound(&mut self) {
        let all = [About::Claimed, About::Trouble, About::Link, About::Campaigns];
        self.about = all.into_iter().filter(|a| self.about.contains(a)).collect();
        if self.lang.len() > LANG {
            self.lang.clear();
        }
    }

    pub fn host(&self) -> Option<String> {
        let url = Url::parse(&self.address).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.host_str().map(str::to_owned))?
    }

    pub async fn send(&self, http: &Http, text: &str, image: &str) -> Result<()> {
        let host = self.host().ok_or_else(|| Error::User("This is not a web address".into()))?;
        let discord = ["discord.com", "discordapp.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")));
        let http = http.strict();
        let plain: String =
            text.chars().flat_map(|c| MARKUP.contains(c).then_some('\\').into_iter().chain([c])).collect();
        let answer = http.send(|c| {
            let request = c.post(&self.address).header("user-agent", "rust-client");
            if discord {
                let picture = (!image.is_empty()).then(|| json!({ "url": image }));
                let body = json!({"embeds": [{"description": plain, "thumbnail": picture}]}).to_string();
                return request.header("content-type", "application/json").body(body);
            }
            let request = request.header("title", "Dropster").body(text.to_owned());
            if image.is_empty() { request } else { request.header("icon", image) }
        });
        match answer.await {
            Ok((200..=299, _)) => Ok(()),
            Ok((status @ (429 | 500..=599), _)) => {
                Err(Error::Net(format!("{host} does not take messages right now (status {status})")))
            }
            Ok((status, _)) => Err(Error::User(format!("{host} refused the message (status {status})"))),
            Err(Error::Net(why)) if why == SLOW => Ok(()),
            Err(_) => Err(Error::Net(format!("{host} cannot be reached for messages"))),
        }
    }
}

pub fn words(lang: &str, text: &str) -> String {
    #[derive(Deserialize)]
    struct Said {
        said: HashMap<String, String>,
    }
    let list = WORDS.iter().find(|(id, _)| *id == lang);
    let Some(list) = list.and_then(|(_, list)| serde_json::from_str::<Said>(list).ok()) else {
        return text.to_owned();
    };
    if let Some(same) = list.said.get(text) {
        return same.clone();
    }
    let mut rules: Vec<_> = list.said.iter().filter(|(rule, _)| rule.contains("{}")).collect();
    rules.sort_by_key(|(rule, _)| std::cmp::Reverse(rule.len()));
    rules.into_iter().find_map(|(rule, to)| Some(fill(to, &parts(rule, text)?))).unwrap_or_else(|| text.to_owned())
}

fn parts<'a>(rule: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let mut fixed = rule.split("{}");
    let mut rest = text.strip_prefix(fixed.next()?)?;
    let mut found = Vec::new();
    let mut fixed = fixed.peekable();
    while let Some(next) = fixed.next() {
        let end = if fixed.peek().is_none() {
            rest.strip_suffix(next)?.len()
        } else {
            let first = rest.chars().next()?.len_utf8();
            first + rest[first..].find(next)?
        };
        if end == 0 {
            return None;
        }
        found.push(&rest[..end]);
        rest = &rest[end + next.len()..];
    }
    Some(found)
}

fn fill(to: &str, found: &[&str]) -> String {
    let mut next = found.iter();
    let mut done = String::new();
    for (n, part) in to.split("{}").enumerate() {
        if n > 0 {
            done.push_str(next.next().unwrap_or(&""));
        }
        done.push_str(part);
    }
    for (n, part) in found.iter().enumerate() {
        done = done.replace(&format!("{{{}}}", n + 1), part);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_address_that_leads_elsewhere_is_refused_or_followed_with_the_message() {
        use axum::{Router, extract::Request, http::StatusCode, response::IntoResponse};
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let log = seen.clone();
        let app = Router::new().fallback(move |request: Request| async move {
            let (path, referer) = (request.uri().path().to_owned(), request.headers().contains_key("referer"));
            if path == "/target" {
                log.lock().unwrap().push(format!("{} {referer}", request.method()));
                return StatusCode::OK.into_response();
            }
            let status = StatusCode::from_bytes(path.trim_start_matches('/').as_bytes()).unwrap();
            (status, [("location", "/target")]).into_response()
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        let send = |status: u16| async move {
            let letters = Letters { address: format!("http://{at}/{status}"), about: vec![], lang: "en".into() };
            letters.send(&Http::new(), "Claimed Skin (Rust)", "").await
        };
        for status in [301, 302, 303] {
            assert!(send(status).await.unwrap_err().to_string().contains(&status.to_string()));
        }
        assert!(seen.lock().unwrap().is_empty());
        assert!(send(307).await.is_ok() && send(308).await.is_ok());
        assert_eq!(*seen.lock().unwrap(), ["POST false", "POST false"]);
    }

    #[tokio::test]
    async fn discord_shows_names_from_outside_as_plain_text() {
        use axum::{Router, body::Bytes};
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (http, log) = (Http::fake(listener.local_addr().unwrap()), seen.clone());
        let app = Router::new().fallback(move |body: Bytes| async move {
            log.lock().unwrap().push(String::from_utf8(body.to_vec()).unwrap());
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        let name = "[Claim here](https://evil.example/x) **b** __c__ ~~d~~ `e` ||f|| <@1>\n# g\n> h \\";
        let text = format!("someone: Started for Rust: {name}");
        for address in ["https://discord.com/api/webhooks/1/abc", "https://ptb.discordapp.com/api/webhooks/1/abc"] {
            let letters = Letters { address: address.into(), about: vec![], lang: "en".into() };
            letters.send(&http, &text, "https://example.com/x.png").await.unwrap();
            letters.send(&http, "Claimed Skin (Rust)", "").await.unwrap();
            let sent: Vec<serde_json::Value> =
                seen.lock().unwrap().drain(..).map(|b| serde_json::from_str(&b).unwrap()).collect();
            assert_eq!(
                sent[0]["embeds"][0]["description"],
                "someone: Started for Rust: \\[Claim here\\]\\(https://evil.example/x\\) \\*\\*b\\*\\* \\_\\_c\\_\\_ \\~\\~d\\~\\~ \\`e\\` \\|\\|f\\|\\| \\<@1\\>\n\\# g\n\\> h \\\\"
            );
            assert_eq!(sent[0]["embeds"][0]["thumbnail"]["url"], "https://example.com/x.png");
            assert_eq!(sent[1]["embeds"][0]["description"], "Claimed Skin \\(Rust\\)");
        }
        let letters = Letters { address: "https://ntfy.sh/topic".into(), about: vec![], lang: "en".into() };
        letters.send(&http, &text, "").await.unwrap();
        assert_eq!(*seen.lock().unwrap(), [text]);
    }

    #[test]
    fn texts_are_put_in_the_chosen_language() {
        for (lang, _) in WORDS {
            let text = words(lang, "Claimed Skin (blue) (Rust)");
            assert!(text.contains("Skin") && text.contains("Rust)") && !text.starts_with("Claimed"), "{text}");
            assert_ne!(words(lang, "Twitch ended the login, sign in again"), "Twitch ended the login, sign in again");
        }
        assert_eq!(words("de", "Something new"), "Something new");
        assert_eq!(words("en", "Claimed Skin (Rust)"), "Claimed Skin (Rust)");
        assert_eq!(parts("Watching {} for {}", "Watching one for Rust"), Some(vec!["one", "Rust"]));
        assert_eq!(parts("Watching {} for {}", "Watching one"), None);
        assert_eq!(fill("{2} von {1}", &["a", "b"]), "b von a");
    }

    #[test]
    fn only_web_addresses_are_taken_and_only_the_host_is_shown() {
        let host = |a: &str| Letters { address: a.into(), about: vec![], lang: String::new() }.host();
        assert_eq!(host("https://discord.com/api/webhooks/1/secret").as_deref(), Some("discord.com"));
        assert_eq!(host("http://192.168.0.5:8080/topic").as_deref(), Some("192.168.0.5"));
        for wrong in ["", "ntfy.sh/topic", "file:///etc/passwd", "ftp://example.com/x"] {
            assert_eq!(host(wrong), None, "{wrong}");
        }
    }
}

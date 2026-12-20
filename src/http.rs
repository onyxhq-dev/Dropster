use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, RequestBuilder};
use tokio::time::{Instant, sleep_until};

use crate::error::{Error, Result};

const MAX_BODY: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct Http {
    client: Client,
    strict: Client,
    next: Arc<Mutex<Instant>>,
    #[cfg(test)]
    fake: Option<std::net::SocketAddr>,
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

impl Http {
    pub fn new() -> Http {
        let with = |policy| {
            let client = Client::builder().timeout(Duration::from_secs(10)).pool_idle_timeout(Duration::from_secs(10));
            client.referer(false).redirect(policy).build().expect("the HTTP client has fixed settings")
        };
        let keeps = Policy::custom(|to| match to.status().as_u16() {
            307 | 308 if to.previous().len() < 5 => to.follow(),
            _ => to.stop(),
        });
        Http {
            client: with(Policy::default()),
            strict: with(keeps),
            next: Arc::new(Mutex::new(Instant::now())),
            #[cfg(test)]
            fake: None,
        }
    }

    #[cfg(test)]
    pub fn fake(at: std::net::SocketAddr) -> Http {
        Http { fake: Some(at), ..Http::new() }
    }

    pub fn strict(&self) -> Http {
        Http { client: self.strict.clone(), ..self.clone() }
    }

    pub async fn turn(&self, pace: Duration) {
        let at = {
            let mut next = self.next.lock().expect("never held while something fails");
            let at = (*next).max(Instant::now());
            *next = at + pace;
            at
        };
        sleep_until(at).await;
    }

    pub async fn send(&self, make: impl Fn(&Client) -> RequestBuilder) -> Result<(u16, Vec<u8>)> {
        self.answer(make).await.map(|a| (a.status, a.body))
    }

    pub async fn answer(&self, make: impl Fn(&Client) -> RequestBuilder) -> Result<Answer> {
        match self.fetch(make(&self.client)).await {
            Err(Failed::Connection(e)) if !e.is_timeout() => self.fetch(make(&self.client)).await,
            done => done,
        }
        .map_err(|e| match e {
            Failed::Connection(e) => e.into(),
            Failed::TooLarge => Error::Data("answer too large"),
        })
    }

    async fn fetch(&self, request: RequestBuilder) -> std::result::Result<Answer, Failed> {
        #[cfg_attr(not(test), expect(unused_mut))]
        let mut request = request.build()?;
        #[cfg(test)]
        if let Some(at) = self.fake {
            let url = request.url();
            let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
            let new = format!("http://{at}/{}{}{query}", url.host_str().unwrap(), url.path());
            *request.url_mut() = new.parse().unwrap();
        }
        let mut response = self.client.execute(request).await?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(Failed::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        let header = |name| response.headers().get(name).and_then(|v| v.to_str().ok());
        let (etag, wait) = (header("etag").map(str::to_owned), header("retry-after").and_then(|s| s.parse().ok()));
        Ok(Answer { status: response.status().as_u16(), etag, wait, body })
    }
}

pub struct Answer {
    pub status: u16,
    pub etag: Option<String>,
    pub wait: Option<u32>,
    pub body: Vec<u8>,
}

enum Failed {
    Connection(reqwest::Error),
    TooLarge,
}

impl From<reqwest::Error> for Failed {
    fn from(e: reqwest::Error) -> Self {
        Failed::Connection(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_error_never_shows_the_address() {
        let e = Http::new().send(|c| c.get("http://127.0.0.1:1/x.m3u8?sig=SECRET&token=SECRET")).await.unwrap_err();
        assert!(matches!(e, Error::Net(_)));
        for text in [format!("{e}"), format!("{e:?}")] {
            assert!(!text.contains("SECRET") && !text.contains("m3u8"), "{text}");
        }
    }

    #[tokio::test]
    async fn everyone_shares_one_pace() {
        let (one, pace, start) = (Http::new(), Duration::from_millis(40), Instant::now());
        let other = one.clone();
        tokio::join!(one.turn(pace), other.turn(pace), one.turn(pace));
        assert!(start.elapsed() >= pace * 2);
    }

    #[tokio::test]
    async fn a_dropped_connection_is_tried_once_more() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            drop(l.accept().unwrap());
            let mut s = l.accept().unwrap().0;
            let _ = s.read(&mut [0; 1024]);
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok").unwrap();
        });
        let (status, body) = Http::new().send(|c| c.get(format!("http://{at}/"))).await.unwrap();
        assert_eq!((status, body.as_slice()), (200, b"ok".as_slice()));
    }
}

//! Watching a stream the way Twitch counts it: read the playlist, ask for each new segment with HEAD.
//! No video is downloaded.

use reqwest::Url;

use crate::account::identity;
use crate::error::{Error, Result};
use crate::twitch::Twitch;

const USHER: &str = "https://usher.ttvnw.net/api/channel/hls";

pub enum Poll {
    /// How many new segments were asked for.
    Watched(usize),
    Refused,
    Ended,
}

pub struct Watch {
    pub login: String,
    /// The lowest quality. Its address is signed and stops working after about 20 minutes.
    playlist: Option<String>,
    seen: Vec<String>,
    refused: u8,
}

impl Watch {
    pub fn new(login: &str) -> Watch {
        Watch { login: login.to_owned(), playlist: None, seen: Vec::new(), refused: 0 }
    }

    pub async fn poll(&mut self, twitch: &Twitch) -> Result<Poll> {
        let Some((address, media)) = self.media(twitch).await? else {
            return Ok(Poll::Ended);
        };
        let window = segments(&media, &address);
        let mut asked = 0;
        let mut refused = None;
        for segment in &window {
            if self.seen.contains(segment) {
                continue;
            }
            let status = request(twitch, reqwest::Method::HEAD, segment).await?.0;
            match status {
                200..=299 => asked += 1,
                401 | 403 | 404 => {
                    self.playlist = None;
                    refused = Some(status);
                    break;
                }
                _ => refused = Some(status),
            }
            self.seen.push(segment.clone());
        }
        self.seen.retain(|s| window.contains(s));
        match refused.filter(|_| asked == 0) {
            None => {
                self.refused = 0;
                Ok(Poll::Watched(asked))
            }
            Some(status) if self.refused >= 2 => Err(Error::Status(status)),
            Some(_) => {
                self.refused += 1;
                Ok(Poll::Refused)
            }
        }
    }

    /// Address and text of the playlist, `None` when the stream has ended.
    async fn media(&mut self, twitch: &Twitch) -> Result<Option<(String, String)>> {
        if let Some(address) = &self.playlist {
            let (status, body) = request(twitch, reqwest::Method::GET, address).await?;
            if status == 200 {
                return Ok(Some((address.clone(), body)));
            }
            self.playlist = None;
        }
        let Some(address) = self.open(twitch).await? else {
            return Ok(None);
        };
        match request(twitch, reqwest::Method::GET, &address).await? {
            (200, body) => {
                self.playlist = Some(address.clone());
                Ok(Some((address, body)))
            }
            (404, _) => Ok(None),
            (status, _) => Err(Error::Status(status)),
        }
    }

    async fn open(&self, twitch: &Twitch) -> Result<Option<String>> {
        let (signature, token) = twitch.playback(&self.login).await?;
        let random = 1_000_000 + getrandom::u32().unwrap_or(0) % 9_000_000;
        let address = Url::parse_with_params(
            &format!("{USHER}/{}.m3u8", self.login),
            [
                ("sig", signature.as_str()),
                ("token", &token),
                ("allow_source", "true"),
                ("player_backend", "mediaplayer"),
                ("playlist_include_framerate", "true"),
                ("p", &random.to_string()),
            ],
        )
        .map_err(|_| Error::Data("channel name"))?;
        match request(twitch, reqwest::Method::GET, address.as_str()).await? {
            (200, master) => lowest(&master).map(Some).ok_or(Error::Data("stream playlist")),
            (404, _) => Ok(None),
            (status, _) => Err(Error::Status(status)),
        }
    }
}

/// These addresses carry their own signature. The login is never sent to them.
async fn request(twitch: &Twitch, method: reqwest::Method, address: &str) -> Result<(u16, String)> {
    let agent = &identity(&twitch.account.client_id, &twitch.account.device_id)["user-agent"];
    let (status, body) = twitch.http.send(|c| c.request(method.clone(), address).header("user-agent", agent)).await?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// The lowest quality of a master playlist, Twitch lists it last.
pub fn lowest(master: &str) -> Option<String> {
    addresses(master, "#EXT-X-STREAM-INF").last().map(str::to_owned)
}

/// The segments of a playlist. Ads count like everything else, prefetch hints do not.
pub fn segments(media: &str, base: &str) -> Vec<String> {
    let Ok(base) = Url::parse(base) else {
        return Vec::new();
    };
    addresses(media, "#EXTINF")
        .filter_map(|line| base.join(line).ok())
        .filter(|url| url.scheme() == "https")
        .map(String::from)
        .collect()
}

/// The lines that come directly after a line with this tag.
fn addresses<'a>(playlist: &'a str, tag: &'a str) -> impl Iterator<Item = &'a str> {
    let lines = playlist.lines().map(str::trim);
    lines.clone().zip(lines.skip(1)).filter(move |(a, b)| a.starts_with(tag) && !b.starts_with('#')).map(|(_, b)| b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = include_str!("../tests/fixtures/master.m3u8");
    const MEDIA: &str = include_str!("../tests/fixtures/media.m3u8");

    #[test]
    fn takes_the_lowest_quality() {
        assert_eq!(lowest(MASTER).as_deref(), Some("https://video.example/160.m3u8"));
        assert_eq!(lowest("[{\"error\":\"Can not find channel\"}]"), None);
    }

    #[test]
    fn lists_segments_ads_included_prefetch_not() {
        let s = segments(MEDIA, "https://video.example/live/160.m3u8");
        assert_eq!(
            s,
            ["https://video.example/ad1.ts", "https://video.example/live/seg2.ts", "https://video.example/seg3.ts"]
        );
        assert!(segments("<html>", "https://video.example/").is_empty());
    }
}

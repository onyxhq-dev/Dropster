use reqwest::Url;

use crate::account::identity;
use crate::error::{Error, Result};
use crate::twitch::Twitch;

const USHER: &str = "https://usher.ttvnw.net/api/channel/hls";
const MOST_SEGMENTS: usize = 20;

pub enum Poll {
    Watched(usize),
    Refused,
    Ended,
}

pub struct Watch {
    pub login: String,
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

async fn request(twitch: &Twitch, method: reqwest::Method, address: &str) -> Result<(u16, String)> {
    let agent = &identity(&twitch.account.client_id, &twitch.account.device_id)["user-agent"];
    let (status, body) = twitch.http.send(|c| c.request(method.clone(), address).header("user-agent", agent)).await?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

pub fn lowest(master: &str) -> Option<String> {
    addresses(master, "#EXT-X-STREAM-INF").last().filter(|a| a.starts_with("https://")).map(str::to_owned)
}

pub fn segments(media: &str, base: &str) -> Vec<String> {
    let Ok(base) = Url::parse(base) else {
        return Vec::new();
    };
    let all: Vec<&str> = addresses(media, "#EXTINF").collect();
    all.iter()
        .skip(all.len().saturating_sub(MOST_SEGMENTS))
        .filter_map(|line| base.join(line).ok())
        .filter(|url| url.scheme() == "https")
        .map(String::from)
        .collect()
}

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

    #[test]
    fn only_the_last_segments_of_a_long_list_are_asked_in_their_order() {
        let long: String = (0..5000).map(|n| format!("#EXTINF:2.0,live\nseg{n}.ts\n")).collect();
        let s = segments(&long, "https://video.example/live/160.m3u8");
        let names: Vec<String> = (4980..5000).map(|n| format!("https://video.example/live/seg{n}.ts")).collect();
        assert_eq!(s, names);
    }

    #[test]
    fn playlists_and_segments_are_only_taken_from_https() {
        for other in ["http://video.example/160.m3u8", "160.m3u8", "/live/160.m3u8", "ftp://video.example/160.m3u8"] {
            assert_eq!(lowest(&format!("#EXTM3U\n#EXT-X-STREAM-INF:B=1\n{other}\n")), None, "{other}");
        }
        let media = "#EXTINF:2.0,live\nhttp://video.example/a.ts\n#EXTINF:2.0,live\nb.ts\n";
        assert_eq!(segments(media, "https://video.example/live/160.m3u8"), ["https://video.example/live/b.ts"]);
        assert!(segments(media, "http://video.example/live/160.m3u8").is_empty());
    }
}

use std::collections::HashMap;

use serde_json::Value;

use crate::account::{self, Account};
use crate::campaign::{Campaign, Channel, Inventory};
use crate::error::Result;
use crate::http::Http;
use crate::kick::{KICK, Kick, Viewer};
use crate::twitch::{Friend, Show, Twitch, Voucher};
use crate::watch::{Poll, Watch};

pub enum Site {
    Twitch(Twitch),
    Kick(Kick),
}

impl Site {
    pub fn new(http: Http, account: Account) -> Site {
        if account.client_id == KICK {
            Site::Kick(Kick::new(http, account))
        } else {
            Site::Twitch(Twitch::new(http, account))
        }
    }

    pub fn account(&self) -> &Account {
        match self {
            Site::Twitch(twitch) => &twitch.account,
            Site::Kick(kick) => &kick.account,
        }
    }

    pub async fn check(&self) -> Result<()> {
        match self {
            Site::Twitch(twitch) => account::check(&twitch.http, &twitch.account.access_token).await.map(drop),
            Site::Kick(kick) => kick.check().await,
        }
    }

    pub async fn picture(&self) -> Option<String> {
        match self {
            Site::Twitch(twitch) => twitch.picture().await,
            Site::Kick(kick) => kick.picture().await,
        }
    }

    pub async fn inventory(&self, known: &[&[Campaign]]) -> Result<Inventory> {
        match self {
            Site::Twitch(twitch) => twitch.inventory().await,
            Site::Kick(kick) => kick.inventory(known).await,
        }
    }

    pub async fn progress(&self) -> Result<Value> {
        match self {
            Site::Twitch(twitch) => twitch.progress().await,
            Site::Kick(kick) => kick.progress().await,
        }
    }

    pub async fn claim(&self, id: &str) -> Result<bool> {
        match self {
            Site::Twitch(twitch) => twitch.claim(id).await,
            Site::Kick(kick) => kick.claim(id).await,
        }
    }

    pub async fn channels(&self, slug: &str) -> Result<Vec<Channel>> {
        match self {
            Site::Twitch(twitch) => twitch.channels(slug).await,
            Site::Kick(kick) => kick.channels(slug).await,
        }
    }

    pub async fn favorites(&self, logins: &[String]) -> Result<Vec<Friend>> {
        match self {
            Site::Twitch(twitch) => twitch.favorites(logins).await,
            Site::Kick(kick) => Ok(kick.favorites(logins).await),
        }
    }

    pub async fn live(&self, login: &str) -> Result<Option<Show>> {
        match self {
            Site::Twitch(twitch) => twitch.live(login).await,
            Site::Kick(kick) => kick.live(login).await,
        }
    }

    pub async fn live_game(&self, login: &str) -> Result<Option<String>> {
        Ok(self.live(login).await?.map(|show| show.game))
    }

    pub fn watch(&self, login: &str) -> Stream {
        match self {
            Site::Twitch(_) => Stream::Twitch(Watch::new(login)),
            Site::Kick(_) => Stream::Kick(Viewer::new(login)),
        }
    }

    pub async fn links(&self, logins: &[String]) -> Result<HashMap<String, bool>> {
        match self {
            Site::Twitch(twitch) => twitch.links(logins).await,
            Site::Kick(_) => Ok(HashMap::new()),
        }
    }

    pub async fn events(&self) -> Result<Value> {
        match self {
            Site::Twitch(twitch) => twitch.events().await,
            Site::Kick(_) => Ok(Value::Null),
        }
    }

    pub async fn balls(&self) -> Option<Vec<Value>> {
        match self {
            Site::Twitch(twitch) => twitch.balls().await,
            Site::Kick(_) => None,
        }
    }

    pub async fn codes(&self) -> Result<Vec<Voucher>> {
        match self {
            Site::Twitch(twitch) => twitch.codes().await,
            Site::Kick(_) => Ok(Vec::new()),
        }
    }

    pub async fn open_chest(&self, login: &str) -> Result<i64> {
        match self {
            Site::Twitch(twitch) => twitch.open_chest(login).await,
            Site::Kick(_) => Ok(0),
        }
    }

    pub async fn signal(&self, login: &str, show: &Show, now: i64) -> Result<()> {
        match self {
            Site::Twitch(twitch) => twitch.signal(login, show, now).await,
            Site::Kick(_) => Ok(()),
        }
    }
}

pub enum Stream {
    Twitch(Watch),
    Kick(Viewer),
}

impl Stream {
    pub async fn poll(&mut self, site: &Site) -> Result<Poll> {
        match (self, site) {
            (Stream::Twitch(watch), Site::Twitch(twitch)) => watch.poll(twitch).await,
            (Stream::Kick(viewer), Site::Kick(kick)) => viewer.poll(kick).await,
            _ => Ok(Poll::Ended),
        }
    }

    pub fn follow(&mut self, show: &Show) {
        if let Stream::Kick(viewer) = self {
            viewer.follow(&show.broadcast);
        }
    }
}

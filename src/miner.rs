use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::account::{self, ANDROID, Account, DeviceCode, TV};
use crate::campaign::{self, Campaign, Channel, Claim, Inventory, TimedDrop, claimable, merge, moved};
use crate::crew::{Crew, FIRST, Person};
use crate::error::{Error, Result};
use crate::http::Http;
use crate::progress::{Reached, Tracker};
use crate::store::{Kind, Mode, Store};
use crate::twitch::{LIST_PAUSE, Twitch};
use crate::watch::{Poll, Watch};

const REFRESH: i64 = 30 * 60;
const LOOK_AGAIN: i64 = 5 * 60;
const LINK_TRIES: usize = 3;
const POLL: i64 = 20;
const COUNTER_EVERY: u32 = 3;
const STREAM_EVERY: u32 = 15;
const AVOID: i64 = 5 * 60;
const AHEAD: i64 = 3 * 60;
const RISEN: i64 = 5 * 60;
const REMEMBER: i64 = 7 * 24 * 60 * 60;
const TRIES: usize = 3;
const ASIDE: i64 = 60 * 60;
const ASIDE_MOST: i64 = 24 * 60 * 60;
const PANEL: i64 = 5 * 60;
const LONGEST_PAUSE: i64 = 5 * 60;
const SHOW_AFTER: i64 = 60;
const MOST_GAMES: usize = 200;
const MOST_ASKED: usize = 10;
const POLL_TRIES: u32 = 3;
const LIST_BUSY: u32 = 3;
const LOGIN_ENDED: &str = "Twitch ended the login. Your games stay.";

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    SignIn,
    SignOut,
    Games {
        games: Vec<String>,
    },
    Mode {
        mode: Mode,
    },
    Mine {
        campaign: String,
    },
    Switch {
        campaign: String,
        channel: String,
    },
    Pause,
    Resume,
    Refresh,
    Catalog,
    TakeOver,
    #[serde(skip)]
    Token {
        token: String,
    },
}

pub type Reply = std::result::Result<String, String>;

pub struct Request {
    pub command: Command,
    pub reply: oneshot::Sender<Reply>,
}

#[derive(Default)]
struct Job {
    due: i64,
    fails: u32,
    since: i64,
    error: String,
}

impl Job {
    fn done(&mut self, due: i64) {
        *self = Job { due, ..Job::default() };
    }

    fn failed(&mut self, now: i64, error: String, most: i64) {
        if self.fails == 0 {
            self.since = now;
        }
        self.fails += 1;
        self.error = error;
        let pause = (5 << (self.fails - 1).min(10)).min(most);
        let random = i64::from(getrandom::u32().unwrap_or(0) % 41) - 20;
        self.due = now + (pause + pause * random / 100).max(1);
    }

    fn problem(&self, now: i64) -> Option<&str> {
        (self.fails > 0 && now - self.since >= SHOW_AFTER).then_some(self.error.as_str())
    }
}

struct Attempt {
    tried: Vec<String>,
    until: i64,
    pause: i64,
}

struct Code {
    device: DeviceCode,
    device_id: String,
    expires: i64,
}

struct Current {
    campaign: String,
    shown: String,
    reached: Reached,
    channel: String,
    mode: Option<Mode>,
    since: i64,
    confirmed: Option<i64>,
    polls: u32,
    stream: Watch,
    tracker: Tracker,
}

pub struct Miner {
    crew: Arc<Crew>,
    id: u32,
    dir: PathBuf,
    http: Http,
    store: Store,
    state: watch::Sender<String>,
    turn: u32,
    public: Vec<Campaign>,
    inventory: Option<Inventory>,
    picture: Option<String>,
    all: Vec<Campaign>,
    links: HashMap<String, bool>,
    linked_at: i64,
    link: Job,
    held: Vec<Claim>,
    twitch: Option<Arc<Twitch>>,
    code: Option<Code>,
    offer: Option<Account>,
    signed_out: Option<String>,
    current: Option<Current>,
    risen: Vec<(String, i64)>,
    attempts: HashMap<String, Attempt>,
    avoid: HashMap<String, i64>,
    wanted: Option<String>,
    claim_fails: u32,
    panel: Vec<Channel>,
    panel_at: i64,
    checked: i64,
    listed: i64,
    last: i64,
    lists: Job,
    look: Job,
    choose: Job,
    poll: Job,
    login: Job,
}

impl Miner {
    pub fn new(crew: Arc<Crew>, id: u32, state: watch::Sender<String>) -> Result<Miner> {
        let (dir, http, mut turn) = (crew.folder(id), crew.http.clone(), 0);
        let mut store = Store::open(&dir)?;
        if id != FIRST {
            store.tag = format!("Account {id}: ");
        }
        let public = crew.list.try_lock().ok().and_then(|list| list.news(&mut turn)).unwrap_or_default();
        let twitch = account::load(&dir).map(|a| Arc::new(Twitch::new(http.clone(), a)));
        if let Some(twitch) = &twitch {
            store.settings.login = Some(twitch.account.login.clone());
            store.save()?;
        }
        let ended = twitch.is_none() && store.settings.login.is_some();
        Ok(Miner {
            crew,
            id,
            dir,
            all: public.clone(),
            http,
            store,
            state,
            turn,
            public,
            inventory: None,
            picture: None,
            links: HashMap::new(),
            linked_at: 0,
            link: Job::default(),
            held: Vec::new(),
            twitch,
            code: None,
            offer: None,
            signed_out: ended.then(|| LOGIN_ENDED.into()),
            current: None,
            risen: Vec::new(),
            attempts: HashMap::new(),
            avoid: HashMap::new(),
            wanted: None,
            claim_fails: 0,
            panel: Vec::new(),
            panel_at: 0,
            checked: 0,
            listed: 0,
            last: 0,
            lists: Job::default(),
            look: Job::default(),
            choose: Job::default(),
            poll: Job::default(),
            login: Job::default(),
        })
    }

    pub async fn run(mut self, mut requests: mpsc::Receiver<Request>, beat: Arc<AtomicI64>) {
        loop {
            let now = campaign::now();
            beat.store(now, Ordering::Relaxed);
            self.publish(now);
            let due = self.tick(now).await;
            let wait = (due - campaign::now()).clamp(0, 60) as u64;
            tokio::select! {
                Some(request) = requests.recv() => {
                    let reply = self.command(campaign::now(), request.command).await;
                    self.publish(campaign::now());
                    let _ = request.reply.send(reply);
                }
                () = tokio::time::sleep(Duration::from_secs(wait)) => {}
            }
        }
    }

    pub async fn tick(&mut self, now: i64) -> i64 {
        if now < self.last - 60 {
            let jobs =
                [&mut self.lists, &mut self.look, &mut self.link, &mut self.choose, &mut self.poll, &mut self.login];
            jobs.into_iter().for_each(|job| job.due = now);
            (self.listed, self.checked, self.panel_at) = (0, 0, 0);
        }
        self.last = now;

        if self.code.is_some() && self.login.due <= now {
            let done = self.ask_for_login(now).await;
            self.settle(now, done, |m| &mut m.login, 60).await;
        }
        if self.lists.due <= now {
            match self.read_list(now).await {
                Err(Error::Wait(seconds)) => self.lists.due = now + i64::from(seconds),
                done => self.settle(now, done, |m| &mut m.lists, LONGEST_PAUSE).await,
            }
            self.lists.due = self.lists.due.max(self.listed + LIST_PAUSE);
        }
        if self.twitch.is_some() && self.look.due <= now {
            let done = self.read_inventory(now).await;
            self.settle(now, done, |m| &mut m.look, SHOW_AFTER).await;
        }
        if self.twitch.is_some() && self.link.due <= now {
            let done = self.read_links(now).await;
            self.settle(now, done, |m| &mut m.link, LONGEST_PAUSE).await;
        }
        if self.can_mine() && self.choose.due <= now {
            let done = self.choose_channel(now).await;
            if done.as_ref().is_err_and(Error::retryable) {
                self.avoid.clear();
            }
            self.settle(now, done, |m| &mut m.choose, SHOW_AFTER).await;
        }
        if self.current.is_some() && self.poll.due <= now {
            let done = self.watch_on(now).await;
            self.settle(now, done, |m| &mut m.poll, SHOW_AFTER).await;
        }
        self.refresh_panel(now).await;
        self.align(now);
        self.publish(now);

        let mut due = self.lists.due;
        if self.code.is_some() {
            due = due.min(self.login.due);
        }
        if self.twitch.is_some() {
            due = due.min(self.look.due).min(self.link.due);
        }
        if self.can_mine() {
            due = due.min(self.choose.due);
        }
        if self.current.is_some() {
            due = due.min(self.poll.due);
        }
        due.max(now)
    }

    fn can_mine(&self) -> bool {
        self.twitch.is_some() && self.inventory.is_some() && !self.store.settings.paused
    }

    async fn settle(&mut self, now: i64, done: Result<i64>, job: fn(&mut Miner) -> &mut Job, most: i64) {
        let error = match done {
            Ok(due) => {
                let old = job(self);
                let shown = old.problem(now).is_some();
                old.done(due);
                if shown {
                    self.store.note(now, Kind::Info, "Working again");
                }
                return;
            }
            Err(Error::Login) if self.really_signed_out().await => return self.lose_login(now),
            Err(Error::Login) => "Twitch has a problem, trying again".to_owned(),
            Err(Error::Net(text)) if text.contains("campaign list") => {
                "The campaign list service does not answer, the last list is used".to_owned()
            }
            Err(Error::Net(_)) => "Twitch cannot be reached, trying again".to_owned(),
            Err(Error::Busy | Error::Status(_)) => "Twitch has a problem, trying again".to_owned(),
            Err(e) => e.to_string(),
        };
        job(self).failed(now, error, most);
        if let Some(text) = job(self).problem(now).map(str::to_owned) {
            self.store.note(now, Kind::Problem, &text);
        }
    }

    async fn really_signed_out(&self) -> bool {
        match &self.twitch {
            Some(t) => matches!(account::check(&self.http, &t.account.access_token).await, Err(Error::Login)),
            None => false,
        }
    }

    fn lose_login(&mut self, now: i64) {
        self.leave_account();
        self.signed_out = Some(LOGIN_ENDED.into());
        self.store.note(now, Kind::Problem, "Twitch ended the login, sign in again");
    }

    fn leave_account(&mut self) {
        if let Err(e) = account::forget(&self.dir) {
            println!("{e}");
        }
        (self.twitch, self.inventory, self.current, self.wanted) = (None, None, None, None);
        self.picture = None;
        self.look = Job::default();
        self.link = Job::default();
        self.choose = Job::default();
        self.poll = Job::default();
        self.attempts.clear();
        self.links.clear();
        self.held.clear();
        self.linked_at = 0;
        self.rebuild();
    }

    async fn ask_for_login(&mut self, now: i64) -> Result<i64> {
        let Some(code) = &self.code else {
            return Ok(now);
        };
        if now >= code.expires {
            self.code = None;
            self.signed_out = Some("The code ran out. Get a new one.".into());
            return Ok(now);
        }
        let (device_id, interval) = (code.device_id.clone(), code.device.interval);
        match account::poll_login(&self.http, &device_id, &code.device).await {
            Ok(None) => Ok(now + interval),
            Ok(Some(token)) => {
                self.code = None;
                match self.identify(token, device_id).await {
                    Ok(account) => {
                        if let Err(e) = self.use_account(now, account) {
                            self.signed_out = Some(e.to_string());
                        }
                    }
                    Err(_) => self.signed_out = Some("Twitch did not confirm the login. Get a new code.".into()),
                }
                Ok(now)
            }
            Err(e) if e.retryable() => Err(e),
            Err(_) => {
                self.code = None;
                self.signed_out = Some("This code does not work any more. Get a new one.".into());
                Ok(now)
            }
        }
    }

    async fn identify(&self, token: String, device_id: String) -> Result<Account> {
        let mut who = account::check(&self.http, &token).await;
        for _ in 0..2 {
            if who.as_ref().is_err_and(Error::retryable) {
                who = account::check(&self.http, &token).await;
            }
        }
        let who = who?;
        if ![TV, ANDROID].contains(&who.client_id.as_str()) {
            return Err(Error::User("This login belongs to a different Twitch app and cannot be used".into()));
        }
        Ok(Account { client_id: who.client_id, access_token: token, user_id: who.user_id, login: who.login, device_id })
    }

    fn use_account(&mut self, now: i64, account: Account) -> Result<()> {
        if self.crew.taken(self.id, &account.user_id) {
            return Err(Error::User(format!("{} is already here", account.login)));
        }
        if self.twitch.as_ref().is_none_or(|t| t.account.user_id != account.user_id) {
            self.store.settings.claimed.clear();
            self.store.settings.pick = None;
        }
        self.store.settings.login = Some(account.login.clone());
        self.store.save()?;
        self.leave_account();
        account.save(&self.dir)?;
        self.store.note(now, Kind::Info, "Signed in to Twitch");
        self.twitch = Some(Arc::new(Twitch::new(self.http.clone(), account)));
        (self.code, self.offer, self.signed_out, self.checked) = (None, None, None, now);
        Ok(())
    }

    async fn read_list(&mut self, now: i64) -> Result<i64> {
        let Ok(mut shared) = self.crew.list.try_lock() else {
            return Err(Error::Wait(LIST_BUSY));
        };
        let found = shared.fetch(&self.http, now, &mut self.turn).await;
        drop(shared);
        let list = match found {
            Ok(list) => list,
            Err(Error::Data(_)) => {
                self.listed = now;
                return Err(Error::Net("campaign list".into()));
            }
            Err(Error::Net(_)) => return Err(Error::Net("campaign list".into())),
            Err(e) => return Err(e),
        };
        if let Some(list) = list {
            self.public = list;
            self.rebuild();
            (self.choose.due, self.link.due) = (now, now);
        }
        self.listed = now;
        Ok(now + REFRESH)
    }

    async fn read_inventory(&mut self, now: i64) -> Result<i64> {
        let Some(twitch) = self.twitch.clone() else {
            return Ok(now + REFRESH);
        };
        let due = now - self.checked >= REFRESH;
        if due {
            account::check(&self.http, &twitch.account.access_token).await?;
            self.checked = now;
        }
        let inventory = twitch.inventory().await?;
        let rose = if self.inventory.is_some() { moved(&self.all, &inventory) } else { Vec::new() };
        let (held, claims): (Vec<_>, Vec<_>) = claimable(&inventory, now).into_iter().partition(|c| c.held);
        let claimed = &mut self.store.settings.claimed;
        claimed.retain(|_, ends| *ends > now - REMEMBER);
        let known = claimed.len();
        claimed.retain(|id, _| !held.iter().any(|h| h.drop_id == *id));
        if claimed.len() != known {
            self.store.save()?;
        }
        self.held = held;
        self.inventory = Some(inventory);
        self.rebuild();
        self.notice(now, rose);
        self.choose.due = now;

        let mut refused = false;
        for claim in claims {
            if self.store.settings.claimed.contains_key(&claim.drop_id) {
                continue;
            }
            let claimed = match twitch.claim(&claim.claim_id).await {
                Err(Error::Login) => return Err(Error::Login),
                Err(e) => {
                    self.store.note(now, Kind::Problem, &plain(e));
                    false
                }
                Ok(claimed) => claimed,
            };
            if claimed {
                self.store.settings.claimed.insert(claim.drop_id, claim.ends_at);
                self.store.save()?;
                self.store.note_claim(now, &claim.name, &claim.game, &claim.image);
            } else {
                refused = true;
                let text = format!("Twitch did not hand out {} ({}) yet, trying again", claim.name, claim.game);
                self.store.note(now, Kind::Problem, &text);
            }
        }
        self.rebuild();
        if due || self.picture.is_none() {
            self.picture = twitch.picture().await.or(self.picture.take());
        }

        let open = |id: &String| {
            let mut drops = self.all.iter().flat_map(|c| &c.drops);
            drops.any(|d| d.id == *id && !d.claimed) && !self.held.iter().any(|h| h.drop_id == *id)
        };
        self.wanted = self.wanted.take().filter(open);
        if refused || self.wanted.is_some() {
            self.claim_fails += 1;
            return Ok(now + (30 << self.claim_fails.min(5)).min(600));
        }
        self.claim_fails = 0;
        Ok(now + REFRESH)
    }

    async fn read_links(&mut self, now: i64) -> Result<i64> {
        let Some(twitch) = self.twitch.clone() else {
            return Ok(now + REFRESH);
        };
        let mut links = HashMap::new();
        for place in 0..LINK_TRIES {
            let unknown = self.all.iter().filter(|c| !links.contains_key(&c.id));
            let logins: BTreeSet<String> =
                unknown.filter_map(|c| candidates(c, &[]).into_iter().nth(place)).map(|c| c.login).collect();
            let found = twitch.links(&logins.into_iter().collect::<Vec<_>>()).await;
            links.extend(found.map_err(|e| match e {
                Error::Login => Error::Login,
                _ => Error::User("Twitch does not say which games you have linked, trying again".into()),
            })?);
        }
        self.links.extend(links);
        self.rebuild();
        (self.linked_at, self.choose.due) = (now, now);
        Ok(now + REFRESH)
    }

    fn rebuild(&mut self) {
        let empty = Inventory::default();
        self.all = merge(self.public.clone(), self.inventory.as_ref().unwrap_or(&empty), &self.links);
        for drop in self.all.iter_mut().flat_map(|c| &mut c.drops) {
            drop.claimed |= self.store.settings.claimed.contains_key(&drop.id);
        }
    }

    fn notice(&mut self, now: i64, rose: Vec<String>) {
        let Some(current) = &self.current else {
            return;
        };
        let settled = now - current.since >= AHEAD;
        let here = |id: &String| self.counts(id) && (settled || *id == current.campaign);
        let counting: Vec<String> = rose.into_iter().filter(here).collect();
        let Some(current) = &mut self.current else {
            return;
        };
        if !counting.is_empty() {
            current.tracker.gained();
            current.confirmed = Some(now);
            self.attempts.remove(&current.campaign);
        }
        self.risen.retain(|(_, at)| now - at < RISEN);
        let mut new = Vec::new();
        for id in counting {
            match self.risen.iter_mut().find(|r| r.0 == id) {
                Some(known) => known.1 = now,
                None => {
                    new.push(id.clone());
                    self.risen.push((id, now));
                }
            }
        }
        let risen = |id: &str| self.risen.iter().any(|r| r.0 == id);
        if risen(&current.campaign) {
            current.shown = current.campaign.clone();
        } else if !risen(&current.shown)
            && settled
            && let Some((other, _)) = self.risen.first()
        {
            current.shown = other.clone();
        }
        new.retain(|id| *id != current.campaign);
        for id in new {
            if let Some(c) = self.campaign(&id) {
                let text = format!("Twitch also counted {}: {}", c.game.name, c.name);
                self.store.note(now, Kind::Info, &text);
            }
        }
    }

    fn campaign(&self, id: &str) -> Option<&Campaign> {
        self.all.iter().find(|c| c.id == id)
    }

    fn by_hand(&self, id: &str) -> bool {
        self.store.settings.pick.as_deref() == Some(id)
    }

    fn chosen_by(&self, id: &str) -> Option<Mode> {
        (!self.by_hand(id)).then_some(self.store.settings.mode)
    }

    fn picked(&self, c: &Campaign) -> bool {
        match self.store.settings.mode {
            _ if self.by_hand(&c.id) => true,
            Mode::PriorityList => self.place(c).is_some(),
            _ => c.linked == Some(true) || c.drops.iter().any(|d| d.required > 0 && d.free()),
        }
    }

    fn place(&self, c: &Campaign) -> Option<usize> {
        self.store.settings.games.iter().position(|g| same(g, &c.game.name))
    }

    fn counts(&self, id: &str) -> bool {
        self.current.as_ref().is_some_and(|c| c.campaign == id) || self.campaign(id).is_some_and(|c| self.picked(c))
    }

    fn possible(&self, c: &Campaign, now: i64) -> bool {
        c.next(now).is_some() && self.attempts.get(&c.id).is_none_or(|a| a.until <= now)
    }

    fn order(&self, now: i64) -> Vec<&Campaign> {
        let mut order: Vec<&Campaign> = self.all.iter().filter(|c| self.picked(c) && self.possible(c, now)).collect();
        let running = self.current.as_ref().filter(|c| c.mode == Some(Mode::LowAvailability));
        let current = running.and_then(|c| order.iter().find(|o| o.id == c.campaign).copied());
        let rank = |c: &Campaign| match current {
            Some(current) if c.id == current.id => 1,
            Some(current) if !current.gives_way(c, now) => 2,
            _ => 0,
        };
        order.sort_by_cached_key(|c| match self.store.settings.mode {
            Mode::PriorityList => (self.place(c).unwrap_or(0), c.ends_at, 0),
            Mode::EndingSoonest => (0, c.ends_at, 0),
            Mode::LowAvailability => (rank(c), c.spare(now), c.ends_at),
        });
        order.sort_by_key(|c| !self.by_hand(&c.id));
        order
    }

    async fn choose_channel(&mut self, now: i64) -> Result<i64> {
        let never = i64::MAX;
        let mut directory = HashMap::new();
        let order: Vec<Campaign> = self.order(now).into_iter().cloned().collect();
        for campaign in order {
            let mode = self.chosen_by(&campaign.id);
            if let Some(current) = self.current.as_mut().filter(|c| c.campaign == campaign.id) {
                current.mode = mode;
                return Ok(never);
            }
            if let Some(login) = self.find_channel(now, &campaign, &mut directory).await? {
                if self.store.settings.pick.as_ref().is_some_and(|p| *p != campaign.id && self.campaign(p).is_some()) {
                    self.store.settings.pick = None;
                    self.store.save()?;
                }
                self.start(now, &campaign, login);
                return Ok(never);
            }
        }
        self.current = None;
        Ok(now + LOOK_AGAIN)
    }

    async fn find_channel(
        &mut self,
        now: i64,
        campaign: &Campaign,
        directory: &mut HashMap<String, Vec<Channel>>,
    ) -> Result<Option<String>> {
        let Some(twitch) = self.twitch.clone() else {
            return Ok(None);
        };
        let slug = &campaign.game.slug;
        if !slug.is_empty() && !directory.contains_key(slug) {
            let found = match twitch.channels(slug).await {
                Err(e) if e.retryable() || matches!(e, Error::Login) => return Err(e),
                Err(e) => {
                    self.store.note(now, Kind::Problem, &plain(e));
                    Vec::new()
                }
                Ok(found) => found,
            };
            directory.insert(slug.clone(), found);
        }
        let all = candidates(campaign, directory.get(slug).map(Vec::as_slice).unwrap_or_default());
        let tried = self.attempts.get(&campaign.id).map(|a| a.tried.clone()).unwrap_or_default();
        let mut crossed_off = false;
        let mut asked = 0;
        for channel in &all {
            if tried.contains(&channel.login) {
                crossed_off = true;
                continue;
            }
            if self.avoid.get(&channel.login).is_some_and(|until| *until > now) {
                continue;
            }
            if asked == MOST_ASKED {
                break;
            }
            asked += 1;
            match twitch.live_game(&channel.login).await {
                Ok(Some(game)) if game == campaign.game.id => {
                    (self.panel, self.panel_at) = (all.clone(), now);
                    return Ok(Some(channel.login.clone()));
                }
                Err(e) if stops_everything(&e) => return Err(e),
                _ => {}
            }
        }
        if crossed_off {
            self.set_aside(now, campaign);
        }
        Ok(None)
    }

    fn start(&mut self, now: i64, campaign: &Campaign, channel: String) {
        self.store.note(now, Kind::Switched, &format!("Watching {channel} for {}", campaign.game.name));
        self.current = Some(Current {
            campaign: campaign.id.clone(),
            shown: campaign.id.clone(),
            reached: Reached::at(now),
            stream: Watch::new(&channel),
            channel,
            mode: self.chosen_by(&campaign.id),
            since: now,
            confirmed: None,
            polls: 0,
            tracker: Tracker::default(),
        });
        self.risen.clear();
        self.poll.done(now);
    }

    fn leave(&mut self, now: i64, why: &str) {
        if let Some(current) = self.current.take() {
            self.store.note(now, Kind::Switched, &format!("{} {why}", current.channel));
            self.avoid.retain(|_, until| *until > now);
            self.avoid.insert(current.channel, now + AVOID);
        }
        self.choose.due = now;
    }

    async fn watch_on(&mut self, now: i64) -> Result<i64> {
        let (Some(twitch), Some(current)) = (self.twitch.clone(), &mut self.current) else {
            return Ok(now);
        };
        let polled = current.stream.poll(&twitch).await;
        current.tracker.polled(now, matches!(polled, Ok(Poll::Watched(_))));
        match polled {
            Ok(Poll::Ended) => {
                self.leave(now, "went offline");
                return Ok(now);
            }
            Ok(Poll::Watched(_) | Poll::Refused) => {}
            Err(e) if stops_everything(&e) && !(e.retryable() && self.poll.fails >= POLL_TRIES) => return Err(e),
            Err(_) => {
                self.leave(now, "cannot be watched right now");
                return Ok(now);
            }
        }
        let turn = current.polls;
        current.polls += 1;
        let (login, wanted) = (current.channel.clone(), current.campaign.clone());

        if turn % STREAM_EVERY == STREAM_EVERY - 1 {
            let game = self.campaign(&wanted).map(|c| c.game.id.clone());
            match twitch.live_game(&login).await {
                Ok(Some(now_playing)) if game.is_none_or(|g| g == now_playing) => {}
                Ok(Some(_)) => {
                    self.leave(now, "changed the game");
                    return Ok(now);
                }
                Ok(None) => {
                    self.leave(now, "went offline");
                    return Ok(now);
                }
                Err(Error::Login) => return Err(Error::Login),
                Err(_) => {}
            }
        }
        if turn % COUNTER_EVERY == 0 || self.runs_out(now) {
            match twitch.progress().await {
                Ok(progress) => self.count(now, &progress),
                Err(Error::Login) => return Err(Error::Login),
                Err(_) => {}
            }
            if self.current.as_ref().is_some_and(|c| c.tracker.stalled()) {
                let due = self.read_inventory(now).await?;
                self.look.done(due);
                if self.current.as_ref().is_some_and(|c| c.tracker.stalled()) {
                    self.give_up(now);
                }
            }
        }
        Ok(now + POLL)
    }

    fn count(&mut self, now: i64, progress: &Value) {
        let Some(inventory) = &mut self.inventory else {
            return;
        };
        inventory.update(progress, &self.all);
        let rose = moved(&self.all, inventory);
        let claimed = &self.store.settings.claimed;
        let full = claimable(inventory, now).into_iter().find(|c| !c.held && !claimed.contains_key(&c.drop_id));
        self.rebuild();
        self.notice(now, rose);
        let watched = self.current.as_ref().and_then(|c| self.campaign(&c.campaign));
        if let Some(full) = full {
            if self.wanted.is_none() {
                self.wanted = Some(full.drop_id);
                self.look.due = now;
            }
        } else if !watched.is_some_and(|c| self.possible(c, now)) {
            self.choose.due = now;
        }
    }

    fn target(&self, now: i64) -> Option<&TimedDrop> {
        let shown = self.campaign(&self.current.as_ref()?.shown)?;
        let claiming = |d: &&TimedDrop| !d.claimed && self.claim_fails == 0 && self.wanted.as_ref() == Some(&d.id);
        shown.drops.iter().find(claiming).or_else(|| shown.next(now))
    }

    fn runs_out(&self, now: i64) -> bool {
        let left = |d: &TimedDrop| i64::from(d.required.saturating_sub(d.minutes)) * 60;
        let drop = self.target(now).map(left).filter(|left| *left > 0);
        drop.zip(self.current.as_ref()).is_some_and(|(left, c)| now - c.reached.at >= left)
    }

    fn align(&mut self, now: i64) {
        let nothing = self.target(now).is_none();
        if let Some(current) = self.current.as_mut().filter(|_| nothing) {
            current.shown = current.campaign.clone();
        }
        let target = self.target(now).map(|d| (d.id.clone(), d.minutes));
        if let (Some((drop, minutes)), Some(current)) = (target, &mut self.current) {
            current.reached = current.reached.then(now, drop, minutes);
        }
    }

    fn give_up(&mut self, now: i64) {
        let Some(current) = self.current.take() else {
            return;
        };
        self.store.note(now, Kind::Info, &format!("No progress on {} for 10 minutes", current.channel));
        let attempt = self.attempts.entry(current.campaign.clone()).or_insert_with(new_attempt);
        attempt.tried.push(current.channel);
        if attempt.tried.len() >= TRIES
            && let Some(campaign) = self.campaign(&current.campaign).cloned()
        {
            self.set_aside(now, &campaign);
        }
        self.choose.due = now;
    }

    fn set_aside(&mut self, now: i64, campaign: &Campaign) {
        let attempt = self.attempts.entry(campaign.id.clone()).or_insert_with(new_attempt);
        let hours = attempt.pause / 3600;
        attempt.until = now + attempt.pause;
        attempt.pause = (attempt.pause * 2).min(ASIDE_MOST);
        attempt.tried.clear();
        let wait = if hours == 1 { "an hour".to_owned() } else { format!("{hours} hours") };
        let text = format!("Twitch did not count {} ({}), trying again in {wait}", campaign.game.name, campaign.name);
        self.store.note(now, Kind::Problem, &text);
    }

    async fn refresh_panel(&mut self, now: i64) {
        if self.state.receiver_count() == 0 || now - self.panel_at < PANEL {
            return;
        }
        let campaign = self.current.as_ref().and_then(|c| self.campaign(&c.campaign)).cloned();
        if let (Some(twitch), Some(campaign)) = (self.twitch.clone(), campaign) {
            self.panel_at = now;
            if let Ok(list) = twitch.channels(&campaign.game.slug).await {
                self.panel = candidates(&campaign, &list);
            }
        }
    }

    pub async fn command(&mut self, now: i64, command: Command) -> Reply {
        match command {
            Command::SignIn => {
                let device_id = account::new_device_id();
                let device = account::start_login(&self.http, &device_id).await.map_err(plain)?;
                self.login.done(now + device.interval);
                self.code = Some(Code { expires: now + device.lasts, device, device_id });
                self.signed_out = None;
            }
            Command::SignOut => {
                if let Some(twitch) = self.twitch.clone().filter(|t| t.account.client_id == TV) {
                    let _ = account::revoke(&self.http, &twitch.account).await;
                }
                self.leave_account();
                (self.code, self.offer, self.signed_out) = (None, None, None);
                self.store.settings.claimed.clear();
                self.store.settings.login = None;
                self.store.save().map_err(plain)?;
                self.store.note(now, Kind::Info, "Signed out of Twitch");
            }
            Command::Games { games } => {
                let mut list: Vec<String> = Vec::new();
                for game in games.iter().map(|g| g.trim()).filter(|g| !g.is_empty() && g.len() <= 200) {
                    if !list.iter().any(|g| same(g, game)) && list.len() < MOST_GAMES {
                        list.push(game.to_owned());
                    }
                }
                let added = list.starts_with(&self.store.settings.games);
                if !added {
                    self.store.settings.pick = None;
                }
                self.store.settings.games = list;
                self.store.save().map_err(plain)?;
                self.choose.due = now;
            }
            Command::Mode { mode } => {
                (self.store.settings.mode, self.store.settings.pick) = (mode, None);
                self.store.save().map_err(plain)?;
                self.choose.due = now;
            }
            Command::Mine { campaign } => {
                let campaign = self.ready(&campaign, now)?;
                self.attempts.remove(&campaign.id);
                let found = self.find_channel(now, &campaign, &mut HashMap::new()).await.map_err(plain)?;
                let login =
                    found.ok_or_else(|| format!("Nobody is streaming {} with drops right now", campaign.game.name))?;
                self.start_by_hand(now, &campaign, login)?;
            }
            Command::Switch { campaign, channel } => {
                let campaign = self.ready(&campaign, now)?;
                let twitch = self.twitch.clone().ok_or("Sign in to Twitch first")?;
                let login = channel.to_lowercase();
                let live = twitch.live_game(&login).await.map_err(plain)?;
                let allowed = campaign.allowed.is_empty() || campaign.allowed.contains(&login);
                match live {
                    Some(game) if game == campaign.game.id && allowed => {
                        if self.current.as_ref().is_none_or(|c| c.campaign != campaign.id) {
                            self.panel.clear();
                            self.panel_at = 0;
                        }
                        self.attempts.remove(&campaign.id);
                        self.start_by_hand(now, &campaign, login)?;
                    }
                    Some(_) => return Err(format!("{login} does not give this drop right now")),
                    None => return Err(format!("{login} is offline")),
                }
            }
            Command::Pause => {
                self.store.settings.paused = true;
                self.store.save().map_err(plain)?;
                self.current = None;
                self.poll = Job::default();
                self.store.note(now, Kind::Info, "Paused");
            }
            Command::Resume => self.resume(now)?,
            Command::Refresh => {
                if now - self.listed >= LIST_PAUSE {
                    self.lists.due = now;
                }
                (self.look.due, self.link.due, self.choose.due) = (now, now, now);
                return Ok("Reading the list again".into());
            }
            Command::Catalog => {
                let all: Vec<Value> = self.all.iter().map(|c| self.view(c, now)).collect();
                return Ok(Value::from(all).to_string());
            }
            Command::Token { token } => {
                let account = self.identify(token, account::new_device_id()).await.map_err(|e| match e {
                    Error::Login => "This login has expired. Sign in with a code instead.".into(),
                    e => plain(e),
                })?;
                self.offer = Some(account);
            }
            Command::TakeOver => {
                let account = self.offer.take().ok_or("Choose the cookies.jar again")?;
                self.use_account(now, account).map_err(plain)?;
            }
        }
        Ok(String::new())
    }

    fn ready(&self, campaign: &str, now: i64) -> std::result::Result<Campaign, String> {
        let campaign = self.campaign(campaign).ok_or("This campaign is over")?;
        if self.twitch.is_none() || self.inventory.is_none() {
            return Err("Sign in to Twitch first".into());
        }
        if campaign.next(now).is_none() && campaign.linked == Some(false) {
            return Err(format!("Link your game account for {} first", campaign.game.name));
        }
        if campaign.next(now).is_none() {
            return Err(format!("There is nothing left to earn in {}", campaign.name));
        }
        Ok(campaign.clone())
    }

    fn start_by_hand(&mut self, now: i64, c: &Campaign, login: String) -> std::result::Result<(), String> {
        self.store.settings.pick = Some(c.id.clone());
        if self.store.settings.paused {
            self.resume(now)?;
        }
        self.start(now, c, login);
        self.store.save().map_err(plain)
    }

    fn resume(&mut self, now: i64) -> std::result::Result<(), String> {
        self.store.settings.paused = false;
        self.store.save().map_err(plain)?;
        self.store.note(now, Kind::Info, "Resumed");
        self.choose.due = now;
        Ok(())
    }

    fn problem(&self, now: i64) -> Option<&str> {
        [&self.poll, &self.look, &self.choose, &self.login, &self.lists, &self.link]
            .into_iter()
            .find_map(|j| j.problem(now))
    }

    fn why(&self, now: i64) -> String {
        let by_list = self.store.settings.mode == Mode::PriorityList;
        if by_list && self.store.settings.games.is_empty() && self.order(now).is_empty() {
            return "Pick the games you want drops for".into();
        }
        if self.inventory.is_none() {
            return "Getting ready".into();
        }
        if self.public.is_empty() {
            return "Waiting for the list of campaigns".into();
        }
        let mine: Vec<&Campaign> = self.all.iter().filter(|c| self.picked(c)).collect();
        if mine.is_empty() && !by_list && self.links.is_empty() {
            return "Twitch has not said yet which games you have linked".into();
        }
        if mine.is_empty() {
            let why = if by_list { "is running for your games" } else { "is running for a game you have linked" };
            return format!("Nothing {why} right now");
        }
        if let Some(first) = self.order(now).first() {
            return format!("Nobody is streaming {} with drops right now", first.game.name);
        }
        if let Some(c) = mine.iter().find(|c| c.next(now).is_some()) {
            return format!("Twitch did not count {}, trying again later", c.game.name);
        }
        let open = |c: &&&Campaign| c.linked == Some(false) && c.drops.iter().any(|d| !d.claimed && !d.needs_sub);
        if let Some(c) = mine.iter().find(open) {
            return format!("Link your game account to earn {}", c.game.name);
        }
        "Nothing left to earn for your games right now".into()
    }

    fn doing(&self, now: i64) -> String {
        let game = self.current.as_ref().and_then(|c| self.campaign(&c.shown)).map(|c| &c.game.name);
        match (&self.twitch, game) {
            (None, _) if self.code.is_some() => "Waiting for the code".into(),
            (None, _) if self.signed_out.is_some() => "Sign in again".into(),
            (None, _) => "Not signed in".into(),
            _ if self.store.settings.paused => "Paused".into(),
            _ if self.problem(now).is_some() => "Has a problem".into(),
            (_, Some(game)) => format!("Mining {game}"),
            _ if self.inventory.is_none() => "Getting ready".into(),
            _ => "Nothing to earn right now".into(),
        }
    }

    pub fn person(&self, now: i64) -> Person {
        let account = self.twitch.as_ref().map(|t| &t.account);
        let login = account.map(|a| a.login.clone()).or_else(|| self.store.settings.login.clone());
        let empty = login.is_none() && self.code.is_none() && self.signed_out.is_none();
        let user_id = account.map(|a| a.user_id.clone());
        Person { login, user_id, picture: self.picture.clone(), text: self.doing(now), empty }
    }

    fn view(&self, c: &Campaign, now: i64) -> Value {
        let drops: Vec<Value> = c
            .drops
            .iter()
            .map(|d| {
                json!({
                    "id": d.id, "name": d.name, "image": d.image(),
                    "required": d.required, "minutes": d.minutes, "need": c.need(d), "claimed": d.claimed,
                    "after": d.after, "sub": d.needs_sub, "starts": d.starts_at, "ends": d.ends_at,
                })
            })
            .collect();
        json!({
            "id": c.id, "name": c.name, "game": c.game.name, "cover": c.game.cover,
            "starts": c.starts_at, "ends": c.ends_at, "linked": c.linked, "free": c.free(), "link_url": c.link_url,
            "aside": self.attempts.get(&c.id).map(|a| a.until).filter(|until| *until > now), "drops": drops,
        })
    }

    fn publish(&self, now: i64) {
        let current = self.current.as_ref().and_then(|c| {
            Some(json!({
                "campaign": c.shown, "drop": self.target(now)?.id, "from": c.reached.at, "channel": c.channel, "since": c.since,
                "confirmed": c.confirmed, "by_hand": self.by_hand(&c.campaign),
            }))
        });
        let shown = self.current.as_ref().map(|c| c.shown.as_str());
        let mut queue: Vec<&Campaign> = Vec::new();
        for c in self.order(now) {
            if Some(c.id.as_str()) != shown && !queue.iter().any(|q| q.game.id == c.game.id) {
                queue.push(c);
            }
        }
        queue.truncate(30);
        let also = self.risen.iter().map(|(id, _)| id.as_str()).filter(|id| Some(*id) != shown);
        let mining: Vec<&str> = shown.into_iter().chain(also).collect();
        let mining = if current.is_some() { mining } else { Vec::new() };

        let mut channels: Vec<Value> = Vec::new();
        let mut add = |c: &Channel, of: &Campaign| {
            if !channels.iter().any(|known| known["login"] == c.login.as_str()) {
                let channel = json!({"login": c.login, "viewers": c.viewers, "game": of.game.name, "campaign": of.id});
                channels.push(channel);
            }
        };
        if let Some((c, of)) = self.current.as_ref().and_then(|c| Some((c, self.campaign(&c.campaign)?))) {
            let viewers = self.panel.iter().find(|p| p.login == c.channel).map_or(0, |p| p.viewers);
            add(&Channel { id: String::new(), login: c.channel.clone(), viewers }, of);
            self.panel.iter().filter(|p| p.viewers > 0).take(30).for_each(|p| add(p, of));
        }

        let shown_too =
            mining.iter().filter_map(|id| self.campaign(id)).filter(|c| !queue.iter().any(|q| q.id == c.id));
        let campaigns: Vec<Value> = shown_too.chain(queue.iter().copied()).map(|c| self.view(c, now)).collect();
        let account = self.twitch.as_ref().map(|t| &t.account);
        let person = self.person(now);
        self.crew.people.send_if_modified(|all| match all.get_mut(&self.id) {
            Some(old) if *old != person => {
                *old = person;
                true
            }
            _ => false,
        });
        let idle = (account.is_some() && current.is_none() && !self.store.settings.paused)
            .then(|| json!({"text": self.why(now), "next": self.choose.due.min(self.look.due)}));
        let state = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "seat": self.id,
            "account": account.map(|a| json!({"login": a.login, "imported": a.client_id == ANDROID})),
            "code": self.code.as_ref().map(|c| json!({"code": c.device.user_code, "uri": c.device.uri, "expires": c.expires})),
            "signed_out": self.signed_out,
            "offer": self.offer.as_ref().map(|a| &a.login),
            "paused": self.store.settings.paused,
            "problem": self.problem(now),
            "idle": idle,
            "current": current,
            "mining": mining,
            "queue": queue.iter().map(|c| &c.id).collect::<Vec<_>>(),
            "campaigns": campaigns,
            "channels": channels,
            "games": self.store.settings.games,
            "mode": self.store.settings.mode,
            "held": self.held.iter().map(|h| json!({"name": h.name, "game": h.game, "image": h.image, "until": h.until, "link_url": h.link_url})).collect::<Vec<_>>(),
            "linked_at": self.linked_at,
            "activity": self.store.activity,
            "next": self.lists.due,
        })
        .to_string();
        self.state.send_if_modified(|old| {
            let changed = *old != state;
            *old = state;
            changed
        });
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn plain(e: impl Into<Error>) -> String {
    match e.into() {
        Error::Net(_) => "Twitch cannot be reached right now".into(),
        Error::Busy | Error::Status(_) => "Twitch has a problem right now, try again in a minute".into(),
        e => e.to_string(),
    }
}

fn stops_everything(e: &Error) -> bool {
    e.retryable() || matches!(e, Error::Login | Error::Outdated(_) | Error::Io(_))
}

fn new_attempt() -> Attempt {
    Attempt { tried: Vec::new(), until: 0, pause: ASIDE }
}

fn candidates(campaign: &Campaign, directory: &[Channel]) -> Vec<Channel> {
    let fresh = |c: &Channel| directory.iter().any(|d| d.login == c.login);
    let mut all = directory.to_vec();
    for known in &campaign.live {
        if !all.iter().any(|c| c.login == known.login) {
            all.push(known.clone());
        }
    }
    if !campaign.allowed.is_empty() {
        all.retain(|c| campaign.allowed.contains(&c.login));
        for login in campaign.allowed.iter().take(10) {
            if !all.iter().any(|c| c.login == *login) {
                all.push(Channel { id: String::new(), login: login.clone(), viewers: 0 });
            }
        }
    }
    all.sort_by_key(|c| (!fresh(c), std::cmp::Reverse(c.viewers)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::tests::temp_dir;
    use crate::account::{Account, TV};
    use crate::fake::{Shared, TOKEN, World, serve};
    use serde_json::Value;
    use std::sync::Mutex;

    const START: i64 = 1_800_000_000;
    const MINUTE: i64 = 60;
    const HOUR: i64 = 3600;

    struct Test {
        world: Shared,
        miner: Miner,
        now: i64,
        page: watch::Receiver<String>,
        dir: PathBuf,
    }

    impl Test {
        async fn new(world: World, games: &[&str]) -> Test {
            let dir = temp_dir();
            let account = Account {
                client_id: TV.into(),
                access_token: TOKEN.into(),
                user_id: "42".into(),
                login: "someone".into(),
                device_id: "DEVICE".into(),
            };
            account.save(&dir).unwrap();
            Test::open(world, games, dir).await
        }

        async fn open(world: World, games: &[&str], dir: PathBuf) -> Test {
            let world = Arc::new(Mutex::new(world));
            let http = Http::fake(serve(&world).await);
            let (state, page) = watch::channel(String::new());
            let mut miner = Miner::new(Crew::new(http, &dir), FIRST, state).unwrap();
            miner.store.settings.games = games.iter().map(|g| g.to_string()).collect();
            miner.store.settings.mode = Mode::PriorityList;
            Test { world, miner, now: START, page, dir }
        }

        async fn run(&mut self, seconds: i64) {
            let end = self.now + seconds;
            let mut same = 0;
            while self.now < end {
                let step = (self.miner.tick(self.now).await - self.now).clamp(0, end - self.now);
                same = if step == 0 { same + 1 } else { 0 };
                assert!(same < 100, "never waits");
                self.world.lock().unwrap().pass(step);
                self.now += step;
            }
            self.miner.tick(self.now).await;
        }

        async fn say(&mut self, command: Command) -> Reply {
            self.miner.command(self.now, command).await
        }

        fn state(&self) -> Value {
            serde_json::from_str(&self.page.borrow()).unwrap()
        }

        fn watching(&self) -> String {
            self.state()["current"]["channel"].as_str().unwrap_or("nobody").to_owned()
        }

        fn idle(&self) -> String {
            self.state()["idle"]["text"].as_str().unwrap_or_default().to_owned()
        }

        fn noted(&self, text: &str) -> usize {
            self.miner.store.activity.iter().filter(|e| e.text.contains(text)).count()
        }

        fn world<T>(&self, change: impl FnOnce(&mut World) -> T) -> T {
            change(&mut self.world.lock().unwrap())
        }
    }

    fn two_games() -> World {
        let mut w = World::new(START);
        w.campaign("rust", "Rust", 48, &[("r1", 15), ("r2", 30)]);
        w.campaign("tarkov", "Tarkov", 48, &[("t1", 15)]);
        w.channel("rust_one", "Rust");
        w.channel("rust_two", "Rust");
        w.channel("tarkov_one", "Tarkov");
        w
    }

    #[tokio::test]
    async fn mines_claims_and_goes_on_to_the_next_game() {
        let mut t = Test::new(two_games(), &["rust", "Tarkov"]).await;
        t.run(5 * MINUTE).await;
        let s = t.state();
        assert_eq!((t.watching().as_str(), s["current"]["drop"].as_str().unwrap()), ("rust_one", "r1"));
        assert_eq!(s["queue"], serde_json::json!(["tarkov"]));
        assert!(s["current"]["confirmed"].as_i64().unwrap() > START);
        let drops = &s["campaigns"][0]["drops"];
        assert_eq!(drops[0]["minutes"], drops[1]["minutes"]);
        t.run(12 * MINUTE).await;
        assert_eq!(t.state()["current"]["drop"], "r2");
        let claim = t.miner.store.activity.iter().find(|e| e.kind == Kind::Claimed).unwrap();
        assert_eq!(
            (claim.text.as_str(), claim.image.as_str()),
            ("Claimed Drop r1 (Rust)", "https://static-cdn.jtvnw.net/x.png")
        );
        t.run(16 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.run(20 * MINUTE).await;
        let claimed = t.world(|w| w.claimed.len());
        assert_eq!((claimed, t.noted("Claimed")), (3, 3));
        assert_eq!(
            (t.watching().as_str(), t.idle().as_str()),
            ("nobody", "Nothing left to earn for your games right now")
        );
        let asked = t.world(|w| w.asked("video.example"));
        t.run(HOUR).await;
        assert_eq!(t.world(|w| w.asked("video.example")), asked);
    }

    #[tokio::test]
    async fn the_picture_of_the_account_is_shown_and_never_needed() {
        let picture = |t: &Test| t.miner.person(t.now).picture;
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(3 * MINUTE).await;
        assert_eq!((t.watching().as_str(), picture(&t)), ("rust_one", None));
        assert!(t.state()["problem"].is_null() && t.noted("problem") == 0);
        t.world(|w| w.picture = "https://static-cdn.jtvnw.net/one.png");
        t.run(40 * MINUTE).await;
        assert_eq!(picture(&t).as_deref(), Some("https://static-cdn.jtvnw.net/one.png"));
        t.world(|w| w.picture = "https://static-cdn.jtvnw.net/two.png");
        t.run(40 * MINUTE).await;
        assert_eq!(picture(&t).as_deref(), Some("https://static-cdn.jtvnw.net/two.png"));
        t.world(|w| w.picture = "");
        t.run(40 * MINUTE).await;
        assert_eq!(picture(&t).as_deref(), Some("https://static-cdn.jtvnw.net/two.png"));
        t.say(Command::SignOut).await.unwrap();
        assert_eq!(picture(&t), None);
    }

    #[tokio::test]
    async fn a_claim_is_remembered_after_a_restart() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.run(20 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("t1")));
        let mut world = two_games();
        world.channel("tarkov_two", "Tarkov");
        let mut t = Test::open(world, &["Tarkov"], t.dir).await;
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
    }

    #[tokio::test]
    async fn a_stream_that_ends_is_replaced() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(3 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.world(|w| w.live("rust_one").on = false);
        t.run(MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("rust_one went offline")), ("rust_two", 1));
        t.world(|w| w.live("rust_two").game = "Chess".into());
        t.run(6 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        assert_eq!(t.idle(), "Nobody is streaming Rust with drops right now");
        t.world(|w| w.live("rust_one").on = true);
        t.run(6 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn after_three_channels_without_progress_the_campaign_is_set_aside() {
        let mut world = two_games();
        for n in ["a", "b", "c"] {
            world.channel(n, "Rust");
        }
        world.counts = false;
        let mut t = Test::new(world, &["Rust", "Tarkov"]).await;
        t.run(12 * MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
        t.run(22 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        assert!(t.state()["campaigns"].as_array().unwrap().iter().all(|c| c["id"] != "rust"));
        t.run(15 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.idle().contains("did not count")), ("nobody", true));
        t.world(|w| w.counts = true);
        t.run(50 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.run(10 * MINUTE).await;
        assert!(t.world(|w| w.minutes["r1"]) > 5);
        assert!(!t.miner.attempts.contains_key("rust"));
    }

    #[tokio::test]
    async fn each_time_aside_lasts_twice_as_long() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 200, &[("r1", 15)]);
        world.channel("only", "Rust");
        world.counts = false;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(13 * MINUTE).await;
        assert_eq!(t.miner.attempts["rust"].pause, 2 * HOUR);
        t.run(60 * MINUTE).await;
        assert_eq!(t.watching(), "only");
        t.run(48 * HOUR).await;
        assert_eq!(t.miner.attempts["rust"].pause, 24 * HOUR);
    }

    #[tokio::test]
    async fn goes_on_after_an_outage() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(5 * MINUTE).await;
        t.world(|w| w.down = true);
        t.run(8 * HOUR).await;
        assert!(t.state()["problem"].as_str().unwrap().contains("Twitch"));
        assert!(t.miner.attempts.is_empty());
        let before = t.world(|w| {
            w.down = false;
            w.minutes["r1"]
        });
        t.run(8 * MINUTE).await;
        assert!(t.world(|w| w.minutes["r1"]) >= before + 6, "back within two minutes");
        assert!(t.state()["problem"].is_null());
    }

    #[tokio::test]
    async fn the_computer_may_sleep() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.world(|w| w.counts = false);
        for _ in 0..20 {
            t.run(20).await;
            t.now += 4 * HOUR / 20;
            t.world(|w| w.now += 4 * HOUR / 20);
        }
        assert!(t.miner.attempts.is_empty());
        t.world(|w| w.counts = true);
        t.run(5 * MINUTE).await;
        assert!(t.world(|w| w.minutes["r1"]) >= 3);
    }

    #[tokio::test]
    async fn a_login_that_ended_stops_mining_and_keeps_the_settings() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(5 * MINUTE).await;
        t.world(|w| w.token_bad = true);
        t.run(2 * MINUTE).await;
        let s = t.state();
        assert!(s["account"].is_null() && s["current"].is_null() && s["signed_out"].is_string());
        assert_eq!(s["games"][0], "Rust");
        assert!(crate::account::load(&t.dir).is_none());
        let asked = t.world(|w| w.asked("gql"));
        t.run(HOUR).await;
        assert_eq!(t.world(|w| w.asked("gql")), asked);
    }

    #[tokio::test]
    async fn one_wrong_401_does_not_sign_out() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(5 * MINUTE).await;
        t.world(|w| w.wrong_401 = 1);
        t.run(3 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn the_list_service_may_be_down() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.world(|w| {
            w.list_status = 500;
            w.minutes.insert("r1".into(), 3);
        });
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        assert!(t.state()["problem"].as_str().unwrap().contains("campaign list"));
    }

    #[tokio::test]
    async fn a_game_higher_in_the_list_takes_over_at_the_next_refresh() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.world(|w| {
            w.live("rust_one").on = false;
            w.live("rust_two").on = false;
            w.campaigns[1].drops[0].1 = 120;
        });
        t.run(10 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.world(|w| w.live("rust_two").on = true);
        t.run(25 * MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
        assert_eq!(t.noted("Watching"), 2);
    }

    #[tokio::test]
    async fn a_channel_chosen_by_hand_stays_until_it_ends() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.world(|w| w.campaigns[1].drops[0].1 = 120);
        t.run(2 * MINUTE).await;
        let wrong = Command::Switch { campaign: "tarkov".into(), channel: "rust_two".into() };
        assert!(t.say(wrong).await.unwrap_err().contains("rust_two"));
        assert_eq!(t.watching(), "rust_one");
        t.say(Command::Switch { campaign: "tarkov".into(), channel: "tarkov_one".into() }).await.unwrap();
        t.run(65 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.world(|w| w.live("tarkov_one").on = false);
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        assert!(t.say(Command::Mine { campaign: "tarkov".into() }).await.unwrap_err().contains("Nobody"));
        assert!(t.say(Command::Mine { campaign: "gone".into() }).await.is_err());
    }

    fn long_tarkov() -> World {
        let mut world = two_games();
        world.campaigns[0].drops[0].1 = 600;
        world.campaigns[0].drops[1].1 = 600;
        world.campaigns[1].drops[0].1 = 120;
        world.channel("tarkov_two", "Tarkov");
        world
    }

    fn pick() -> Command {
        Command::Mine { campaign: "tarkov".into() }
    }

    #[tokio::test]
    async fn a_game_picked_by_hand_goes_on_with_another_channel() {
        let mut t = Test::new(long_tarkov(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.say(pick()).await.unwrap();
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.state()["current"]["by_hand"].as_bool()), ("tarkov_one", Some(true)));
        t.world(|w| w.live("tarkov_one").on = false);
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.state()["current"]["by_hand"].as_bool()), ("tarkov_two", Some(true)));
        assert_eq!(t.noted("Watching rust_one"), 1);
        t.world(|w| w.live("tarkov_two").on = false);
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.state()["current"]["by_hand"].as_bool()), ("rust_one", Some(false)));
        t.world(|w| w.live("tarkov_one").on = true);
        t.run(2 * HOUR).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn a_game_picked_by_hand_is_kept_over_a_restart_and_a_pause() {
        let mut t = Test::new(long_tarkov(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.say(pick()).await.unwrap();
        t.run(5 * MINUTE).await;
        let mut t = Test::open(long_tarkov(), &["Rust"], t.dir.clone()).await;
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.state()["current"]["by_hand"].as_bool()), ("tarkov_one", Some(true)));
        t.say(Command::Pause).await.unwrap();
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        t.say(Command::Resume).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.say(Command::Mode { mode: Mode::PriorityList }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!((t.watching().as_str(), t.state()["current"]["by_hand"].as_bool()), ("rust_one", Some(false)));
        let mut t = Test::open(long_tarkov(), &["Rust"], t.dir.clone()).await;
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn a_game_picked_by_hand_ends_with_its_drops() {
        let mut t = Test::new(long_tarkov(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.say(pick()).await.unwrap();
        t.run(130 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Claimed Drop t1")), ("rust_one", 1));
        assert_eq!(t.state()["current"]["by_hand"], false);
    }

    #[tokio::test]
    async fn a_game_picked_by_hand_is_not_held_when_twitch_does_not_count_it() {
        let mut world = long_tarkov();
        for login in ["tarkov_one", "tarkov_two"] {
            world.live(login).credits = Some("nothing".into());
        }
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.say(pick()).await.unwrap();
        t.run(40 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Twitch did not count Tarkov")), ("rust_one", 1));
        t.run(3 * HOUR).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn a_short_outage_does_not_end_a_game_picked_by_hand() {
        for minutes in 1..=8 {
            let mut t = Test::new(long_tarkov(), &["Rust"]).await;
            t.world(|w| w.live("tarkov_two").on = false);
            t.run(2 * MINUTE).await;
            t.say(pick()).await.unwrap();
            t.run(5 * MINUTE).await;
            t.world(|w| w.down = true);
            t.run(minutes * MINUTE).await;
            t.world(|w| w.down = false);
            t.run(30 * MINUTE).await;
            let by_hand = t.state()["current"]["by_hand"].as_bool();
            assert_eq!((t.watching().as_str(), by_hand), ("tarkov_one", Some(true)), "{minutes} minutes");
        }
    }

    #[tokio::test]
    async fn low_availability_decides_again_when_a_pick_is_given_back() {
        let mut world = World::new(START);
        world.campaign("tight", "Rust", 48, &[("r1", 46 * 60)]);
        world.campaign("loose", "Tarkov", 24, &[("t1", 600)]);
        world.channel("rust_one", "Rust");
        world.channel("tarkov_one", "Tarkov");
        let mut t = in_mode(world, Mode::LowAvailability).await;
        t.run(2 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.say(Command::Mine { campaign: "loose".into() }).await.unwrap();
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.say(Command::Mode { mode: Mode::LowAvailability }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn a_pick_that_cannot_be_saved_is_still_mined() {
        let mut t = Test::new(long_tarkov(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        let file = t.dir.join("settings.json");
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir_all(file.join("full")).unwrap();
        assert!(t.say(pick()).await.is_err());
        t.run(5).await;
        assert_eq!(t.watching(), "tarkov_one");
    }

    #[tokio::test]
    async fn a_pick_that_waits_is_named_also_without_a_list() {
        let mut t = Test::new(long_tarkov(), &[]).await;
        t.run(2 * MINUTE).await;
        assert_eq!(t.idle(), "Pick the games you want drops for");
        t.say(pick()).await.unwrap();
        t.run(2 * MINUTE).await;
        t.world(|w| (w.live("tarkov_one").on, w.live("tarkov_two").on) = (false, false));
        t.run(20 * MINUTE).await;
        assert_eq!(t.idle(), "Nobody is streaming Tarkov with drops right now");
    }

    #[tokio::test]
    async fn a_foreign_campaign_on_the_channel_is_not_progress() {
        let mut world = two_games();
        world.campaign("other", "Chess", 48, &[("c1", 600)]);
        world.live("rust_one").credits = Some("other".into());
        world.live("rust_two").credits = Some("tarkov".into());
        let mut t = Test::new(world, &["Rust", "Tarkov"]).await;
        t.run(5 * MINUTE).await;
        assert!(t.state()["current"]["confirmed"].is_null());
        t.run(10 * MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
        let s = t.state();
        assert_eq!((s["current"]["campaign"].as_str(), s["current"]["drop"].as_str()), (Some("tarkov"), Some("t1")));
        assert!(s["current"]["confirmed"].is_i64());
    }

    #[tokio::test]
    async fn minutes_seen_only_in_the_inventory_are_progress() {
        let mut world = two_games();
        world.silent = true;
        world.campaigns[0].drops = vec![("r1".into(), 60)];
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(70 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("r1")));
        assert_eq!((t.noted("Watching"), t.noted("No progress")), (1, 0));
    }

    #[tokio::test]
    async fn an_inventory_that_cannot_be_read_decides_nothing() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(MINUTE).await;
        t.world(|w| {
            w.counts = false;
            w.inventory_status = 500;
        });
        t.run(25 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("No progress")), ("rust_one", 0));
    }

    #[tokio::test]
    async fn refused_claims_are_tried_again() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.world(|w| w.refuses_claims = true);
        t.run(30 * MINUTE).await;
        let tries = t.world(|w| w.asked("ClaimDropRewards"));
        assert!((3..8).contains(&tries), "{tries}");
        t.world(|w| w.refuses_claims = false);
        t.run(11 * MINUTE).await;
        assert_eq!(t.noted("Claimed"), 1);
    }

    #[tokio::test]
    async fn an_inventory_that_is_a_little_late_is_read_again() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.world(|w| w.lags_until = START + 18 * MINUTE);
        t.run(21 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("t1")));
    }

    #[tokio::test]
    async fn looking_for_a_channel_asks_for_ten_at_most() {
        let mut world = two_games();
        world.stale = 30;
        world.channels.clear();
        let mut t = Test::new(world, &["Rust", "Tarkov"]).await;
        t.run(MINUTE).await;
        assert_eq!(t.world(|w| w.asked("StreamInfoOverlay")), 20);
    }

    #[tokio::test]
    async fn refused_segments_are_not_watching() {
        let mut world = two_games();
        world.live("rust_one").refuses = true;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(2 * MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
        assert!(t.miner.attempts.is_empty());
    }

    #[tokio::test]
    async fn a_dead_stream_marked_live_is_not_asked_in_a_loop() {
        let mut world = two_games();
        world.live("rust_one").dead = true;
        world.live("rust_two").dead = true;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(20 * MINUTE).await;
        assert!(t.world(|w| w.asked("usher")) <= 10);
        assert_eq!(t.watching(), "nobody");
    }

    #[tokio::test]
    async fn a_campaign_for_certain_channels_only_uses_those() {
        let mut world = two_games();
        world.campaigns[0].allowed = vec!["rust_two".into()];
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
    }

    #[tokio::test]
    async fn an_account_that_is_not_linked_is_skipped_once_known() {
        let mut world = two_games();
        world.campaigns[0].linked = false;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(32 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        assert_eq!(t.idle(), "Link your game account to earn Rust");
        let refused = t.say(Command::Mine { campaign: "rust".into() }).await.unwrap_err();
        assert!(refused.contains("Link"), "{refused}");
    }

    #[tokio::test]
    async fn paused_asks_for_no_stream() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.say(Command::Pause).await.unwrap();
        t.run(2 * HOUR).await;
        assert_eq!(t.world(|w| w.asked("usher") + w.asked("video") + w.asked("PlaybackAccessToken")), 0);
        assert!(t.state()["paused"].as_bool().unwrap());
        t.say(Command::Resume).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.say(Command::Pause).await.unwrap();
        t.run(0).await;
        assert_eq!(t.watching(), "nobody");
    }

    #[tokio::test]
    async fn a_channel_whose_video_server_is_broken_is_left() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.run(3 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.world(|w| w.live("rust_one").broken = true);
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
        t.run(HOUR).await;
        assert!(t.world(|w| w.claimed.len()) == 3);
    }

    #[tokio::test]
    async fn back_within_a_minute_and_a_half_after_an_outage_without_a_stream() {
        for hours in [1, 3, 7] {
            let mut t = Test::new(two_games(), &["Rust"]).await;
            t.world(|w| w.down = true);
            t.run(hours * HOUR).await;
            t.world(|w| w.down = false);
            t.miner.lists.due = t.now + 4 * HOUR;
            t.run(90).await;
            assert_ne!(t.state()["idle"]["text"], "Getting ready");
            t.miner.lists.due = t.now;
            t.run(5).await;
            assert_eq!(t.watching(), "rust_one", "after {hours} hours");
        }
    }

    #[tokio::test]
    async fn a_claim_that_always_fails_does_not_stop_the_rest() {
        let mut t = Test::new(two_games(), &["Tarkov", "Rust"]).await;
        t.world(|w| w.claim_error = true);
        t.run(2 * HOUR).await;
        assert!(t.world(|w| w.minutes["r2"]) >= 15);
        assert!(t.noted("Twitch did not hand out") >= 2);
        t.world(|w| w.claim_error = false);
        t.run(15 * MINUTE).await;
        assert_eq!(t.world(|w| w.claimed.len()), 3);
    }

    #[tokio::test]
    async fn old_channels_in_the_list_do_not_hide_the_live_ones() {
        let mut world = two_games();
        world.stale = 12;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn one_broken_channel_list_does_not_block_the_other_games() {
        let mut world = two_games();
        world.directory_error = "rust";
        world.unlisted = true;
        let mut t = Test::new(world, &["Rust", "Tarkov"]).await;
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
    }

    #[tokio::test]
    async fn changing_the_order_ends_a_choice_by_hand_but_adding_a_game_does_not() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(MINUTE).await;
        t.say(Command::Switch { campaign: "rust".into(), channel: "rust_two".into() }).await.unwrap();
        t.say(Command::Games { games: vec!["Rust".into(), "Tarkov".into()] }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
        t.say(Command::Games { games: vec!["Tarkov".into()] }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
    }

    #[tokio::test]
    async fn the_channel_list_holds_only_the_game_that_is_watched() {
        let shown = |t: &Test| -> Vec<String> {
            let state = t.state();
            state["channels"].as_array().unwrap().iter().map(|c| c["login"].as_str().unwrap().to_owned()).collect()
        };
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.run(MINUTE).await;
        assert_eq!(shown(&t), ["rust_one", "rust_two"]);
        t.say(Command::Switch { campaign: "tarkov".into(), channel: "tarkov_one".into() }).await.unwrap();
        t.run(5).await;
        assert_eq!(shown(&t), ["tarkov_one"]);
    }

    #[tokio::test]
    async fn an_empty_list_does_not_replace_the_good_one() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.run(MINUTE).await;
        let before = t.world(|w| {
            w.empty_list = true;
            w.asked("dropsalerts")
        });
        t.run(50 * MINUTE).await;
        assert!(t.miner.all.len() == 2 && t.state()["problem"].as_str().unwrap().contains("campaign list"));
        assert!(t.world(|w| w.asked("dropsalerts")) - before <= 5);
    }

    #[tokio::test]
    async fn the_page_shows_a_change_before_twitch_answers() {
        let Test { world, miner, mut page, .. } = Test::new(two_games(), &[]).await;
        world.lock().unwrap().delay = 700;
        let (requests, inbox) = mpsc::channel(8);
        let page = async {
            let soon = Duration::from_millis(400);
            tokio::time::timeout(soon, page.changed()).await.expect("a state at once").unwrap();
            let (reply, answer) = oneshot::channel();
            let command = Command::Games { games: vec!["Rust".into()] };
            requests.send(Request { command, reply }).await.ok().unwrap();
            answer.await.unwrap().unwrap();
            let shown = page.wait_for(|state| state.contains("\"games\":[\"Rust\"]"));
            tokio::time::timeout(soon, shown).await.expect("the new games at once").unwrap();
        };
        tokio::select! {
            () = miner.run(inbox, Arc::default()) => {}
            () = page => {}
        }
    }

    #[tokio::test]
    async fn games_are_changed_at_once() {
        let mut t = Test::new(two_games(), &[]).await;
        t.run(MINUTE).await;
        assert_eq!(t.idle(), "Pick the games you want drops for");
        let games = vec![" tarkov ".into(), "TARKOV".into(), "".into(), "Rust".into()];
        t.say(Command::Games { games }).await.unwrap();
        t.run(30).await;
        assert_eq!(t.state()["games"], serde_json::json!(["tarkov", "Rust"]));
        assert_eq!(t.watching(), "tarkov_one");
        t.say(Command::Games { games: vec!["Rust".into()] }).await.unwrap();
        t.run(30).await;
        assert_eq!(t.watching(), "rust_one");
        let catalog: Value = serde_json::from_str(&t.say(Command::Catalog).await.unwrap()).unwrap();
        assert_eq!(catalog.as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn signing_in_with_a_code() {
        let mut t = Test::open(two_games(), &["Rust"], temp_dir()).await;
        t.run(MINUTE).await;
        assert!(t.state()["account"].is_null());
        t.say(Command::SignIn).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.state()["code"]["code"], "ABCDEFGH");
        t.world(|w| w.confirmed = true);
        t.run(MINUTE).await;
        let s = t.state();
        assert!(s["code"].is_null() && s["account"]["login"] == "someone");
        assert_eq!(t.watching(), "rust_one");
        t.say(Command::SignOut).await.unwrap();
        t.run(MINUTE).await;
        assert!(t.state()["account"].is_null() && t.world(|w| w.asked("revoke")) == 1);
    }

    #[tokio::test]
    async fn a_code_that_ran_out_is_taken_away() {
        let mut t = Test::open(two_games(), &["Rust"], temp_dir()).await;
        t.say(Command::SignIn).await.unwrap();
        t.run(31 * MINUTE).await;
        assert!(t.state()["code"].is_null() && t.state()["signed_out"].is_string());
    }

    #[tokio::test]
    async fn taking_over_a_login_needs_a_second_yes() {
        let mut t = Test::open(two_games(), &["Rust"], temp_dir()).await;
        assert!(t.say(Command::TakeOver).await.is_err());
        t.say(Command::Token { token: TOKEN.into() }).await.unwrap();
        t.run(MINUTE).await;
        assert!(t.state()["account"].is_null() && t.state()["offer"] == "someone");
        assert!(crate::account::load(&t.dir).is_none());
        t.say(Command::TakeOver).await.unwrap();
        t.run(MINUTE).await;
        assert!(t.state()["offer"].is_null() && t.state()["account"]["login"] == "someone");
        t.world(|w| w.token_bad = true);
        assert!(t.say(Command::Token { token: "old".into() }).await.unwrap_err().contains("expired"));
    }

    fn linked_and_not() -> World {
        let mut w = World::new(START);
        w.campaign("long", "Rust", 48, &[("l1", 60)]);
        w.campaign("soon", "Tarkov", 10, &[("s1", 30)]);
        w.campaign("tight", "Chess", 12, &[("c1", 600)]);
        w.campaign("other", "Palia", 5, &[("p1", 30)]).linked = false;
        for (login, game) in
            [("rust_one", "Rust"), ("tarkov_one", "Tarkov"), ("chess_one", "Chess"), ("palia_one", "Palia")]
        {
            w.channel(login, game);
        }
        w
    }

    async fn in_mode(world: World, mode: Mode) -> Test {
        let mut t = Test::new(world, &[]).await;
        t.miner.store.settings.mode = mode;
        t
    }

    #[tokio::test]
    async fn without_any_choice_the_linked_campaign_that_ends_first_is_mined() {
        let mut t = in_mode(linked_and_not(), Mode::default()).await;
        t.run(5 * MINUTE).await;
        let s = t.state();
        assert_eq!((t.watching().as_str(), s["mode"].as_str().unwrap()), ("tarkov_one", "ending_soonest"));
        assert_eq!(s["queue"], serde_json::json!(["tight", "long"]));
        t.run(30 * MINUTE).await;
        assert_eq!(t.watching(), "chess_one");
        assert!(!t.world(|w| w.minutes.contains_key("p1")));
    }

    #[tokio::test]
    async fn low_availability_takes_the_campaign_with_the_least_time_to_spare() {
        let mut t = in_mode(linked_and_not(), Mode::LowAvailability).await;
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Watching")), ("chess_one", 1));
    }

    #[tokio::test]
    async fn another_mode_counts_at_once() {
        let mut t = in_mode(linked_and_not(), Mode::EndingSoonest).await;
        t.run(MINUTE).await;
        t.say(Command::Games { games: vec!["Rust".into()] }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.say(Command::Mode { mode: Mode::PriorityList }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!((t.watching().as_str(), t.state()["queue"].as_array().unwrap().len()), ("rust_one", 0));
        assert_eq!(Store::open(&t.dir).unwrap().settings.mode, Mode::PriorityList);
        t.say(Command::Mine { campaign: "soon".into() }).await.unwrap();
        t.say(Command::Mode { mode: Mode::LowAvailability }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "chess_one");
    }

    #[tokio::test]
    async fn a_game_linked_later_is_noticed() {
        let mut t = in_mode(linked_and_not(), Mode::EndingSoonest).await;
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.world(|w| w.campaigns[3].linked = true);
        t.say(Command::Refresh).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "palia_one");
    }

    #[tokio::test]
    async fn links_are_asked_for_twice_an_hour_only() {
        let mut t = in_mode(linked_and_not(), Mode::EndingSoonest).await;
        t.run(4 * HOUR).await;
        let asked = t.world(|w| w.asked("Links"));
        assert!((8..=10).contains(&asked), "{asked}");
    }

    #[tokio::test]
    async fn only_badges_need_no_linked_game() {
        let mut world = World::new(START);
        world.campaign("badge", "Dungeons", 48, &[("b1", 15)]).linked = false;
        world.campaigns[0].badges = true;
        world.channel("dungeon", "Dungeons");
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(20 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("b1")));
        assert_eq!((t.noted("Claimed"), t.state()["held"].as_array().unwrap().len()), (1, 0));
    }

    #[tokio::test]
    async fn nothing_linked_is_explained() {
        let mut world = linked_and_not();
        world.campaigns.iter_mut().for_each(|c| c.linked = false);
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(MINUTE).await;
        assert_eq!((t.watching().as_str(), t.idle().contains("linked")), ("nobody", true));
    }

    #[tokio::test]
    async fn a_list_service_that_asks_to_wait_is_not_a_problem() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.world(|w| w.list_status = 429);
        t.run(10 * MINUTE).await;
        assert_eq!((t.noted("campaign list"), t.state()["problem"].is_null()), (0, true));
        assert_eq!(t.world(|w| w.asked("dropsalerts.com")), 3);
        assert_eq!(t.idle(), "Waiting for the list of campaigns");
        t.world(|w| w.list_status = 200);
        t.run(4 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Working again")), ("rust_one", 0));
    }

    #[tokio::test]
    async fn trouble_with_the_links_heals_and_stops_nothing_else() {
        let mut t = in_mode(linked_and_not(), Mode::EndingSoonest).await;
        t.world(|w| w.links_status = 503);
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        t.world(|w| w.links_status = 200);
        t.run(6 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");

        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.world(|w| w.links_error = "not allowed");
        t.run(20 * MINUTE).await;
        assert_eq!((t.noted("Claimed"), t.noted("which games you have linked")), (1, 1));
        assert!(t.state()["problem"].as_str().unwrap().contains("linked"));
        t.world(|w| w.links_error = "");
        t.run(6 * MINUTE).await;
        assert!(t.state()["problem"].is_null());
    }

    #[tokio::test]
    async fn a_failing_question_for_the_links_costs_little() {
        let mut t = in_mode(linked_and_not(), Mode::EndingSoonest).await;
        t.run(5 * MINUTE).await;
        t.world(|w| w.links_status = 503);
        let before = t.world(|w| w.asked("gql Inventory"));
        t.run(2 * HOUR).await;
        let (inventory, links) = t.world(|w| (w.asked("gql Inventory") - before, w.asked("Links")));
        assert!(inventory <= 6 && links <= 40, "{inventory} {links}");
        assert_ne!(t.watching(), "nobody");
    }

    #[tokio::test]
    async fn an_answer_about_the_links_with_a_hole_is_used_and_an_empty_one_is_not() {
        let mut world = linked_and_not();
        world.links_error = "service error";
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(MINUTE).await;
        assert_eq!((t.watching().as_str(), t.state()["problem"].is_null()), ("tarkov_one", true));

        let mut world = linked_and_not();
        world.links_error = "server error";
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(5 * MINUTE).await;
        assert_eq!(t.idle(), "Twitch has not said yet which games you have linked");
        t.world(|w| w.links_error = "");
        t.run(6 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
    }

    #[tokio::test]
    async fn the_links_are_asked_again_for_a_new_list_and_for_a_new_account() {
        let mut t = in_mode(linked_and_not(), Mode::EndingSoonest).await;
        t.world(|w| w.list_status = 429);
        t.run(2 * MINUTE).await;
        t.world(|w| w.list_status = 200);
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");

        t.say(Command::SignOut).await.unwrap();
        t.world(|w| {
            w.campaigns.iter_mut().for_each(|c| c.linked = c.id == "long");
            w.confirmed = true;
        });
        t.say(Command::SignIn).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn the_links_are_found_behind_ended_streams_and_for_very_many_games() {
        let mut world = World::new(START);
        world.stale_list = true;
        for n in 0..130 {
            let game = format!("Game {n:03}");
            world.campaign(&format!("c{n:03}"), &game, 48, &[(&format!("d{n:03}"), 60)]).linked = n == 129;
            world.channel(&format!("a_gone_{n:03}"), &game).on = false;
            world.channel(&format!("b_live_{n:03}"), &game);
        }
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "b_live_129");
    }

    #[tokio::test]
    async fn a_campaign_that_cannot_be_earned_any_more_is_left_at_once() {
        let mut world = two_games();
        world.campaigns[0].drops = vec![("r1".into(), 115)];
        world.campaigns[0].ends = START + 2 * HOUR;
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(3 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.world(|w| w.counts = false);
        t.run(8 * MINUTE).await;
        t.world(|w| w.counts = true);
        t.run(2 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("No progress")), ("tarkov_one", 0));

        let mut world = two_games();
        world.campaigns[0].ends = START + 40 * HOUR;
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(3 * MINUTE).await;
        t.world(|w| w.campaigns[0].linked = false);
        t.run(2 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
    }

    #[tokio::test]
    async fn low_availability_finishes_what_it_started() {
        for (hours, minutes) in [(9, 240), (5, 120), (48, 240)] {
            let mut world = World::new(START);
            for (id, game) in [("a", "Rust"), ("b", "Tarkov"), ("c", "Chess")] {
                world.campaign(id, game, hours, &[(id, minutes)]);
                world.channel(&format!("{id}_one"), game);
            }
            let mut t = in_mode(world, Mode::LowAvailability).await;
            t.run(i64::from(2 * minutes + 10) * MINUTE).await;
            let (claimed, starts) = (t.world(|w| w.claimed.len()), t.noted("Watching"));
            assert!(claimed == 2 && starts <= 3, "{hours} h, {minutes} min: {claimed} claimed, {starts} starts");
        }
    }

    #[tokio::test]
    async fn low_availability_makes_room_for_a_campaign_that_cannot_wait() {
        let mut world = World::new(START);
        world.campaign("big", "Rust", 100, &[("b1", 600)]);
        world.campaign("small", "Tarkov", 0, &[("s1", 60)]).ends = START + 630 * MINUTE;
        world.channel("rust_one", "Rust");
        world.channel("tarkov_one", "Tarkov");
        let mut t = in_mode(world, Mode::LowAvailability).await;
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.run(35 * MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.run(65 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Watching")), ("rust_one", 3));
    }

    #[tokio::test]
    async fn low_availability_gets_several_short_campaigns_that_end_together() {
        let mut world = World::new(START);
        world.campaign("big", "Rust", 0, &[("b1", 240)]).ends = START + 72 * HOUR;
        world.channel("rust_one", "Rust");
        world.channel("tarkov_one", "Tarkov");
        world.channel("chess_one", "Chess");
        let mut t = in_mode(world, Mode::LowAvailability).await;
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.world(|w| {
            w.campaign("x", "Tarkov", 0, &[("x1", 120)]).ends = START + 400 * MINUTE;
            w.campaign("y", "Chess", 0, &[("y1", 120)]).ends = START + 400 * MINUTE;
        });
        t.run(9 * HOUR).await;
        let mut got: Vec<String> = t.world(|w| w.claimed.iter().cloned().collect());
        got.sort();
        assert_eq!(got, ["b1", "x1", "y1"]);
    }

    #[tokio::test]
    async fn low_availability_gets_a_drop_that_ends_long_before_its_campaign() {
        let mut world = World::new(START);
        world.campaign("big", "Rust", 46, &[("b1", 420)]);
        world.campaign("long", "Tarkov", 77, &[("l1", 30)]).drops_end = Some(START + 5 * HOUR);
        world.channel("rust_one", "Rust");
        world.channel("tarkov_one", "Tarkov");
        let mut t = in_mode(world, Mode::LowAvailability).await;
        t.run(9 * HOUR).await;
        assert_eq!(t.world(|w| w.claimed.len()), 2);
        assert!(t.noted("Watching") <= 3);
    }

    #[tokio::test]
    async fn the_page_goes_back_to_the_watched_campaign_when_the_other_one_is_finished() {
        let mut world = two_games();
        world.live("rust_one").credits = Some("tarkov".into());
        let mut t = Test::new(world, &["Rust", "Tarkov"]).await;
        t.run(14 * MINUTE).await;
        assert_eq!(t.state()["current"]["campaign"], "tarkov");
        t.run(4 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("t1")));
        assert_eq!(t.state()["current"]["campaign"], "rust");
    }

    #[tokio::test]
    async fn a_list_service_that_keeps_asking_to_wait_costs_no_inventory() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.run(MINUTE).await;
        t.world(|w| w.list_status = 500);
        t.run(40 * MINUTE).await;
        let before = t.world(|w| w.asked("gql Inventory"));
        t.world(|w| w.list_status = 429);
        t.run(2 * HOUR).await;
        let asked = t.world(|w| w.asked("gql Inventory")) - before;
        assert!(asked <= 5, "{asked}");
        assert_eq!(t.noted("Working again"), 0);
    }

    #[test]
    fn the_page_and_the_program_use_the_same_names_for_the_modes() {
        let page = include_str!("../web/app.js");
        for mode in [Mode::LowAvailability, Mode::EndingSoonest, Mode::PriorityList] {
            let name = serde_json::to_value(mode).unwrap();
            assert!(page.contains(&format!("['{}', '", name.as_str().unwrap())), "{name}");
            let command = serde_json::json!({"do": "mode", "mode": name});
            assert!(matches!(serde_json::from_value(command), Ok(Command::Mode { mode: same }) if same == mode));
        }
    }

    #[tokio::test]
    async fn a_full_drop_of_a_game_that_is_not_linked_waits_for_the_link() {
        let mut world = two_games();
        world.campaigns[1].linked = false;
        world.minutes.insert("t1".into(), 15);
        let mut t = Test::new(world, &["Rust"]).await;
        t.miner.store.settings.claimed.insert("t1".into(), START + 48 * HOUR);
        t.run(5 * MINUTE).await;
        let held = t.state()["held"].clone();
        assert_eq!((held[0]["name"].as_str(), held[0]["game"].as_str()), (Some("Drop t1"), Some("Tarkov")));
        assert_eq!(held[0]["link_url"], "https://example.com/link");
        assert_eq!(held[0]["until"], START + 72 * HOUR);
        assert!(held[0]["image"].as_str().unwrap().starts_with("https://"));
        assert_eq!((t.noted("Claimed"), t.world(|w| w.asked("ClaimDropRewards"))), (0, 0));
        assert!(Store::open(&t.dir).unwrap().settings.claimed.is_empty());
        t.run(25 * MINUTE).await;
        assert!(t.world(|w| w.asked("gql Inventory")) <= 3);
        t.world(|w| w.campaigns[1].linked = true);
        t.run(31 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("t1")));
        assert_eq!(t.state()["held"].as_array().unwrap().len(), 0);
    }

    fn left(t: &Test) -> (String, i64) {
        let s = t.state();
        let (c, of) = (&s["current"], s["campaigns"].as_array().unwrap());
        let drops = of.iter().find(|k| k["id"] == c["campaign"]).unwrap()["drops"].as_array().unwrap();
        let drop = drops.iter().find(|d| d["id"] == c["drop"]).unwrap();
        let seen = c["confirmed"].as_i64().unwrap_or(c["since"].as_i64().unwrap());
        let ahead = (t.now.min(seen + 180) - c["from"].as_i64().expect("a start")).max(0);
        (c["drop"].as_str().unwrap().into(), (drop["need"].as_i64().unwrap() * 60 - ahead).max(0))
    }

    #[tokio::test]
    async fn the_countdown_neither_stops_nor_jumps_back() {
        for (chained, batch) in [(false, 0), (true, 0), (false, 100), (true, 100)] {
            let mut world = two_games();
            world.campaigns[0].drops = vec![("r1".into(), 15), ("r2".into(), 30)];
            world.campaigns[0].chained = chained;
            world.batch = batch;
            let mut t = Test::new(world, &["Rust"]).await;
            t.run(0).await;
            let mut seen = vec![left(&t)];
            while t.now < START + 29 * MINUTE {
                t.run(10).await;
                seen.push(left(&t));
            }
            for (n, pair) in seen.windows(2).enumerate().filter(|(_, p)| p[0].0 == p[1].0) {
                let step = pair[0].1 - pair[1].1;
                assert!(
                    (0..=30).contains(&step) && (step > 0 || pair[1].1 == 0),
                    "{chained} {batch} {} s: {pair:?}",
                    n * 10
                );
            }
            let first = seen.iter().position(|(drop, _)| drop == "r2").unwrap() as i64 * 10;
            assert!((15 * MINUTE..=16 * MINUTE + 20 + batch).contains(&first), "claimed after {first} s");
            let next = seen[first as usize / 10].1;
            assert!(if chained { next > 29 * MINUTE } else { (11 * MINUTE..=15 * MINUTE).contains(&next) }, "{next}");
        }
    }

    #[tokio::test]
    async fn a_drop_is_claimed_as_soon_as_the_countdown_runs_out() {
        let mut world = two_games();
        world.campaigns[0].drops = vec![("r1".into(), 15)];
        world.batch = 70;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(16 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("r1")));
        assert!(t.world(|w| w.asked("gql Progress")) <= 18);
    }

    #[tokio::test]
    async fn without_any_sign_from_twitch_the_countdown_waits() {
        let mut world = two_games();
        world.counts = false;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(8 * MINUTE).await;
        assert_eq!(left(&t), ("r1".into(), 12 * MINUTE));
    }

    #[tokio::test]
    async fn minutes_are_asked_for_once_a_minute_in_the_short_form() {
        let mut world = two_games();
        world.campaigns[0].drops = vec![("r1".into(), 600)];
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(2 * HOUR).await;
        let (short, long) = t.world(|w| (w.asked("gql Progress"), w.asked("gql Inventory")));
        assert!((115..=123).contains(&short) && long <= 6, "{short} {long}");
    }

    #[tokio::test]
    async fn the_last_minute_of_the_channel_before_is_not_a_second_campaign() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.run(5 * MINUTE).await;
        t.say(Command::Mine { campaign: "tarkov".into() }).await.unwrap();
        t.world(|w| w.counts = false);
        t.run(30).await;
        t.world(|w| *w.minutes.get_mut("r1").unwrap() += 1);
        t.run(90).await;
        let s = t.state();
        assert_eq!((s["mining"].clone(), t.noted("Twitch also counted")), (serde_json::json!(["tarkov"]), 0));
        assert!(s["current"]["confirmed"].is_null());
        let rust = s["campaigns"].as_array().unwrap().iter().find(|c| c["id"] == "rust").unwrap().clone();
        assert_eq!(rust["drops"][0]["minutes"], t.world(|w| w.minutes["r1"]));
    }

    #[tokio::test]
    async fn a_second_campaign_that_counts_is_noted_once_and_stays_on_the_page() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.run(3 * MINUTE).await;
        for n in 1..8 {
            let rose = if n % 2 == 0 { vec!["tarkov".into()] } else { vec!["rust".into(), "tarkov".into()] };
            t.miner.notice(t.now + n * MINUTE, rose);
            t.miner.publish(t.now + n * MINUTE);
            assert_eq!(t.state()["mining"], serde_json::json!(["rust", "tarkov"]));
        }
        assert_eq!(t.noted("Twitch also counted"), 1);
        t.miner.notice(t.now + 14 * MINUTE, vec!["rust".into()]);
        t.miner.publish(t.now + 14 * MINUTE);
        assert_eq!(t.state()["mining"], serde_json::json!(["rust"]));
    }

    #[tokio::test]
    async fn the_state_never_holds_a_token() {
        let mut t = Test::open(two_games(), &["Rust"], temp_dir()).await;
        t.say(Command::SignIn).await.unwrap();
        t.run(10).await;
        let waiting = t.page.borrow().clone();
        t.world(|w| w.confirmed = true);
        t.run(20 * MINUTE).await;
        let catalog = t.say(Command::Catalog).await.unwrap();
        let activity = std::fs::read_to_string(t.dir.join("activity.json")).unwrap();
        for text in [waiting, t.page.borrow().clone(), catalog, activity] {
            for secret in [TOKEN, "DEVICECODE", "SIGNATURE", "PLAYBACK", "\"42\"", "claim-"] {
                assert!(!text.contains(secret), "{secret}");
            }
        }
    }

    #[tokio::test]
    async fn stream_servers_never_get_the_login() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(5 * MINUTE).await;
        let log = t.world(|w| std::mem::take(&mut w.log));
        assert!(log.iter().any(|(what, _)| what.starts_with("HEAD /video.example")));
        for (what, login) in log {
            let twitch = what.contains("gql.twitch.tv") || what.contains("id.twitch.tv");
            assert!(twitch || !login, "{what}");
            assert!(!what.contains("video.example") || what.contains("m3u8") || what.starts_with("HEAD"), "{what}");
        }
    }
}

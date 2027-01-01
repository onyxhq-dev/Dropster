use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::account::{self, ANDROID, Account, DeviceCode, TV};
use crate::campaign::{self, Campaign, Channel, Claim, Inventory, TimedDrop, claimable, keep, merge, moved};
use crate::crew::{Crew, FIRST, Person};
use crate::error::{Error, Result};
use crate::event::UNKNOWN;
use crate::http::Http;
use crate::kick::{self, KICK};
use crate::letter::{About, Letters, words};
use crate::progress::{Reached, Tracker};
use crate::site::{Site, Stream};
use crate::store::{Kind, Mode, Rest, Settings, Store};
use crate::twitch::{Friend, LIST_PAUSE, Show, Voucher, login_in};
use crate::watch::Poll;

const REFRESH: i64 = 30 * 60;
const LOOK_AGAIN: i64 = 5 * 60;
const LINK_TRIES: usize = 3;
const POLL: i64 = 20;
const COUNTER_EVERY: u32 = 3;
const STREAM_EVERY: u32 = 15;
const SIGNAL_PAUSE: i64 = 10 * 60;
const AVOID: i64 = 5 * 60;
const MINUTE: i64 = 60;
const LONGEST_BREAK: i64 = 7 * 24 * 60 * 60;
const LAST_DAY: i64 = 24 * 60 * 60;
const SOON: i64 = LAST_DAY + LAST_DAY / 2;
const TURN: i64 = 30 * 60;
const AHEAD: i64 = 3 * 60;
const RISEN: i64 = 5 * 60;
const REMEMBER: i64 = 7 * 24 * 60 * 60;
const ADDRESS: usize = 2000;
const TRIES: usize = 3;
const ASIDE: i64 = 60 * 60;
const ASIDE_MOST: i64 = 24 * 60 * 60;
const PANEL: i64 = 5 * 60;
const LONGEST_PAUSE: i64 = 5 * 60;
const SHOW_AFTER: i64 = 60;
const MOST_GAMES: usize = 200;
const MOST_STREAMERS: usize = 50;
const MOST_NAMED: usize = 5;
const MOST_STEPS: usize = 1000;
const PLAN_WORK: usize = 1_000_000;
const NAMES_AS_WORK: usize = 15;
const LONG_ID: usize = 64;
const MOST_SHOWN: usize = 1500;
const FRIENDS: i64 = 60;
const EVENTS_SILENT: &str = "The Twitch events could not be read for a day, Dropster may need an update";
const PRIVATE: [&str; 12] = [
    "login",
    "kick",
    "claimed",
    "pick",
    "paused",
    "pause_ends",
    "told",
    "awake",
    "redeem",
    "hidden",
    "letters",
    "mail",
];
const MOST_ASKED: usize = 10;
const MOST_SPOTS: usize = 20;
const MOST_QUESTIONS: usize = 400;
const ALWAYS_ASKED: usize = 10;
const QUESTIONS_AT_ONCE: usize = 50;
const POLL_TRIES: u32 = 3;
const REFUSED: i64 = 10 * 60;
const LIST_BUSY: u32 = 3;
const EVENTS_AGAIN: i64 = 5 * 60;
const EVENTS_OLD: i64 = 60 * 60;
const BRANDS: [&str; 2] = ["Twitch", "Kick"];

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
    Pause {
        seconds: Option<i64>,
    },
    Resume,
    Refresh,
    Catalog,
    Plan,
    Stats,
    Wish {
        list: Wishes,
        name: String,
        on: bool,
    },
    Points {
        on: bool,
    },
    Skip {
        id: String,
        on: bool,
    },
    Hide {
        ids: Vec<String>,
    },
    Rest {
        rest: Option<Rest>,
    },
    Notify {
        address: Option<String>,
        about: Vec<About>,
        lang: String,
    },
    TestMessage,
    Backup,
    Restore {
        copy: Value,
    },
    TakeOver,
    Kick {
        token: String,
    },
    #[serde(skip)]
    Token {
        token: String,
    },
    #[serde(skip)]
    Stop,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wishes {
    Never,
    Streamers,
    Stars,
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
    refused: Option<i64>,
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
    place: String,
    show: Option<Show>,
    fixed: bool,
    mode: Option<Mode>,
    since: i64,
    counted: i64,
    confirmed: Option<i64>,
    polls: u32,
    stream: Stream,
    tracker: Tracker,
}

impl Current {
    fn for_points(&self) -> bool {
        self.campaign.is_empty()
    }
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
    over: Vec<Campaign>,
    inventory: Option<Inventory>,
    picture: Option<String>,
    all: Vec<Campaign>,
    links: HashMap<String, bool>,
    linked_at: i64,
    link: Job,
    held: Vec<Claim>,
    site: Option<Arc<Site>>,
    code: Option<Code>,
    offer: Option<Account>,
    signed_out: Option<String>,
    current: Option<Current>,
    risen: Vec<(String, i64)>,
    attempts: HashMap<String, Attempt>,
    avoid: HashMap<String, i64>,
    tired: HashMap<String, (i64, i64)>,
    visited: HashMap<String, i64>,
    wanted: Option<String>,
    claim_fails: u32,
    panel: Vec<Channel>,
    panel_at: i64,
    friends: Vec<Friend>,
    friends_at: i64,
    codes: Vec<Voucher>,
    silent: bool,
    signal_at: i64,
    rests: bool,
    checked: i64,
    listed: i64,
    last: i64,
    lists: Job,
    look: Job,
    stood: i64,
    unsure: Vec<Claim>,
    quiet: HashSet<String>,
    asked: HashSet<String>,
    looks: usize,
    questions: usize,
    charged: usize,
    wary: i64,
    doubted: HashSet<String>,
    calls: Option<mpsc::Receiver<Request>>,
    choose: Job,
    poll: Job,
    login: Job,
    post: Job,
}

impl Miner {
    pub fn new(crew: Arc<Crew>, id: u32, state: watch::Sender<String>) -> Result<Miner> {
        let (dir, http, mut turn) = (crew.folder(id), crew.http.clone(), 0);
        let mut store = Store::open(&crew.vault, &dir)?;
        if id != FIRST {
            store.tag = format!("Account {id}: ");
        }
        let site = account::load(&crew.vault, &dir)?.map(|a| Arc::new(Site::new(http.clone(), a)));
        if let Some(account) = site.as_ref().map(|s| s.account()) {
            (store.settings.login, store.settings.kick) = (Some(account.login.clone()), account.client_id == KICK);
            store.save()?;
        }
        let shared = crew.list.try_lock().ok().filter(|_| !store.settings.kick);
        let public = shared.and_then(|list| list.news(&mut turn)).unwrap_or_default();
        let ended = site.is_none() && store.settings.login.is_some();
        let mut miner = Miner {
            crew,
            id,
            dir,
            all: Vec::new(),
            http,
            store,
            state,
            turn,
            public: Vec::new(),
            over: Vec::new(),
            inventory: None,
            picture: None,
            links: HashMap::new(),
            linked_at: 0,
            link: Job::default(),
            held: Vec::new(),
            site,
            code: None,
            offer: None,
            signed_out: None,
            current: None,
            risen: Vec::new(),
            attempts: HashMap::new(),
            avoid: HashMap::new(),
            tired: HashMap::new(),
            visited: HashMap::new(),
            wanted: None,
            claim_fails: 0,
            panel: Vec::new(),
            panel_at: 0,
            friends: Vec::new(),
            friends_at: 0,
            codes: Vec::new(),
            silent: false,
            signal_at: 0,
            rests: false,
            checked: 0,
            listed: 0,
            last: 0,
            lists: Job::default(),
            look: Job::default(),
            stood: 0,
            unsure: Vec::new(),
            quiet: HashSet::new(),
            asked: HashSet::new(),
            looks: 0,
            questions: 0,
            charged: 0,
            wary: 0,
            doubted: HashSet::new(),
            calls: None,
            choose: Job::default(),
            poll: Job::default(),
            login: Job::default(),
            post: Job::default(),
        };
        miner.signed_out = ended.then(|| miner.login_ended());
        miner.public = miner.kept(public);
        miner.all = miner.public.clone();
        Ok(miner)
    }

    pub async fn run(mut self, mut requests: mpsc::Receiver<Request>, beat: Arc<AtomicI64>) {
        loop {
            let now = campaign::now();
            beat.store(now, Ordering::Relaxed);
            self.publish(now);
            self.calls = Some(requests);
            let due = self.tick(now).await;
            let Some(calls) = self.calls.take() else {
                return;
            };
            requests = calls;
            let wait = (due - campaign::now()).clamp(0, 60) as u64;
            tokio::select! {
                biased;
                Some(request) = requests.recv() => {
                    let reply = self.command(campaign::now(), request.command).await;
                    self.publish(campaign::now());
                    let _ = request.reply.send(reply);
                }
                () = tokio::time::sleep(Duration::from_secs(wait)) => {}
            }
        }
    }

    fn kick(&self) -> bool {
        self.store.settings.kick
    }

    fn brand(&self) -> &'static str {
        BRANDS[usize::from(self.kick())]
    }

    fn login_ended(&self) -> String {
        format!("{} ended the login. Your games stay.", self.brand())
    }

    fn kept(&self, list: Vec<Campaign>) -> Vec<Campaign> {
        let settings = &self.store.settings;
        let games: HashSet<String> = settings.games.iter().chain(&settings.stars).map(|g| g.to_lowercase()).collect();
        let mine = self.inventory.iter().flat_map(|i| &i.campaigns).map(|c| c.id.as_str());
        let chosen = self.current.iter().map(|c| c.campaign.as_str()).chain(settings.pick.as_deref());
        let named: HashSet<&str> = mine.chain(self.links.keys().map(String::as_str)).chain(chosen).collect();
        keep(list, |c| named.contains(c.id.as_str()) || games.contains(&c.game.name.to_lowercase()))
    }

    pub async fn tick(&mut self, now: i64) -> i64 {
        if now < self.last - 60 {
            let first = [&mut self.lists, &mut self.look, &mut self.link, &mut self.choose];
            let jobs = first.into_iter().chain([&mut self.poll, &mut self.login, &mut self.post]);
            jobs.for_each(|job| job.due = now);
            (self.listed, self.checked, self.panel_at, self.friends_at) = (0, 0, 0, 0);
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
        if self.site.is_some() && self.look.due <= now {
            let done = self.read_inventory(now).await;
            self.settle(now, done, |m| &mut m.look, SHOW_AFTER).await;
        }
        if self.site.is_some() && self.link.due <= now {
            let done = self.read_links(now).await;
            self.settle(now, done, |m| &mut m.link, LONGEST_PAUSE).await;
        }
        self.end_pause(now);
        self.keep_schedule(now);
        if self.can_mine(now) && self.choose.due <= now {
            let done = self.choose_channel(now).await;
            if done.as_ref().is_err_and(Error::retryable) {
                self.avoid.retain(|_, until| *until > now + AVOID);
            }
            self.settle(now, done, |m| &mut m.choose, SHOW_AFTER).await;
        }
        if self.current.is_some() && self.poll.due <= now {
            let done = self.watch_on(now).await;
            self.settle(now, done, |m| &mut m.poll, SHOW_AFTER).await;
        }
        self.refresh_panel(now).await;
        self.align(now);
        self.news(now, true);
        self.sum_up(now);
        self.send_mail(now).await;
        self.store.save_again(now);
        self.publish(now);

        let mut due = self.lists.due;
        if self.code.is_some() {
            due = due.min(self.login.due);
        }
        if self.site.is_some() {
            due = due.min(self.look.due).min(self.link.due);
        }
        if self.can_mine(now) {
            due = due.min(self.choose.due);
        }
        if let Some(until) = self.resting(now) {
            due = due.min(until);
        }
        if self.store.settings.paused && self.store.settings.pause_ends > 0 {
            due = due.min(self.store.settings.pause_ends);
        }
        if !self.store.settings.mail.is_empty() {
            due = due.min(self.post.due);
        }
        if self.current.is_some() {
            due = due.min(self.poll.due);
        }
        due.max(now)
    }

    fn can_mine(&self, now: i64) -> bool {
        let stopped = self.store.settings.paused || self.resting(now).is_some();
        self.site.is_some() && self.inventory.is_some() && !stopped
    }

    fn resting(&self, now: i64) -> Option<i64> {
        let settings = &self.store.settings;
        settings.rest.as_ref()?.until(now).filter(|until| settings.awake < *until)
    }

    fn end_pause(&mut self, now: i64) {
        let settings = &mut self.store.settings;
        if !settings.paused || !(1..=now).contains(&settings.pause_ends) {
            return;
        }
        (settings.paused, settings.pause_ends) = (false, 0);
        self.keep_mail();
        self.store.note(now, Kind::Info, "Resumed");
        self.choose.due = now;
    }

    fn keep_schedule(&mut self, now: i64) {
        let rests = self.resting(now).is_some() && !self.store.settings.paused && self.site.is_some();
        if rests == self.rests {
            return;
        }
        self.rests = rests;
        if rests {
            self.current = None;
            self.poll = Job::default();
            self.store.note(now, Kind::Info, "Paused by the schedule");
        } else if !self.store.settings.paused && self.site.is_some() {
            self.store.note(now, Kind::Info, "Resumed by the schedule");
        }
        self.choose.due = now;
    }

    fn tell(&mut self, about: About, text: &str, image: &str) {
        let settings = &self.store.settings;
        let Some(letters) = settings.letters.as_ref().filter(|l| l.about.contains(&about)) else {
            return;
        };
        let text = words(&letters.lang, text);
        let text = match &settings.login {
            Some(login) if self.crew.people.borrow().values().filter(|p| p.login.is_some()).count() > 1 => {
                format!("{login}: {text}")
            }
            _ => text,
        };
        self.store.settings.mail.push_back((text, image.to_owned()));
        self.keep_mail();
    }

    fn keep_mail(&mut self) {
        if let Err(e) = self.store.save() {
            println!("{e}");
        }
    }

    async fn send_mail(&mut self, now: i64) {
        while self.post.due <= now
            && let Some((text, image)) = self.store.settings.mail.front().cloned()
        {
            let Some(letters) = self.store.settings.letters.clone() else {
                self.store.settings.mail.clear();
                return self.keep_mail();
            };
            match letters.send(&self.http, &text, &image).await {
                Ok(()) => {
                    self.store.settings.mail.pop_front();
                    self.keep_mail();
                    self.post.done(now);
                }
                Err(Error::Refused(why)) => {
                    self.store.settings.mail.pop_front();
                    self.keep_mail();
                    self.store.note(now, Kind::Problem, &why);
                }
                Err(Error::Net(why)) => {
                    self.post.failed(now, why, LONGEST_PAUSE);
                    if let Some(why) = self.post.problem(now).map(str::to_owned) {
                        self.store.note(now, Kind::Problem, &why);
                    }
                }
                Err(e) => {
                    self.store.settings.mail.clear();
                    self.keep_mail();
                    self.store.note(now, Kind::Problem, &e.to_string());
                }
            }
        }
    }

    fn news(&mut self, now: i64, aloud: bool) {
        let settings = &mut self.store.settings;
        if settings.stars.is_empty() {
            return;
        }
        let mut new: BTreeMap<(bool, &str), (Vec<&str>, &str)> = BTreeMap::new();
        for c in self.public.iter().filter(|c| now < c.ends_at) {
            let (game, started) = (c.game.name.as_str(), c.starts_at <= now);
            let key = format!("{} {}", if started { "started" } else { "announced" }, c.id);
            if settings.stars.iter().any(|s| same(s, game)) && settings.told.insert(key, c.ends_at).is_none() {
                new.entry((started, game)).or_insert((Vec::new(), &c.game.cover)).0.push(&c.name);
            }
        }
        if new.is_empty() {
            return;
        }
        let texts = new.into_iter().map(|((started, game), (names, cover))| {
            let what = if started { "Started" } else { "Announced" };
            (format!("{what} for {game}: {}", names.join(", ")), cover.to_owned())
        });
        let texts: Vec<_> = texts.filter(|_| aloud).collect();
        if let Err(e) = self.store.save() {
            println!("{e}");
        }
        for (text, cover) in texts {
            self.store.note(now, Kind::News, &text);
            self.tell(About::Campaigns, &text, &cover);
        }
    }

    fn wants(&self, about: About) -> bool {
        self.store.settings.letters.as_ref().is_some_and(|l| l.about.contains(&about))
    }

    fn warn(&mut self, now: i64) {
        if !self.wants(About::Late) || self.linked_at == 0 || self.inventory.is_none() {
            return;
        }
        let (_, missed) = self.plan_of(now);
        let mut late: Vec<(&TimedDrop, &Campaign)> = Vec::new();
        for c in self.all.iter().filter(|c| c.starts_at <= now) {
            let of = missed.iter().filter(|(id, _)| *id == c.id).flat_map(|(_, drops)| drops);
            let open = |d: &&TimedDrop| d.starts_at <= now && now < d.closes();
            late.extend(of.filter_map(|id| c.drops.iter().find(|d| d.id == *id)).filter(open).map(|d| (d, c)));
        }
        let told = &mut self.store.settings.told;
        late.retain(|(d, c)| told.insert(format!("late {}", d.id), c.ends_at).is_none());
        let Some((first, _)) = late.first() else {
            return;
        };
        let image = first.image().to_owned();
        let mut names: Vec<String> =
            late.iter().take(MOST_NAMED).map(|(d, c)| format!("{} ({})", d.name, c.game.name)).collect();
        if late.len() > MOST_NAMED {
            names.push(format!("+{}", late.len() - MOST_NAMED));
        }
        if let Err(e) = self.store.save() {
            println!("{e}");
        }
        self.tell(About::Late, &format!("Not enough time left for {}", names.join(", ")), &image);
    }

    fn sum_up(&mut self, now: i64) {
        if !self.wants(About::Week) {
            return;
        }
        let Some(week) = self.store.last_week(now) else {
            return;
        };
        if self.store.settings.told.insert(week.key(), now).is_some() {
            return;
        }
        if let Err(e) = self.store.save() {
            println!("{e}");
        }
        let hours = (week.seconds + 30 * 60) / 3600;
        let mut text = format!("Last week: drops {}, hours {hours}", week.drops);
        if week.points > 0 {
            text += &format!(", channel points {}", week.points);
        }
        if week.seconds + week.points > 0 || week.drops > 0 {
            self.tell(About::Week, &text, "");
        }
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
            Err(Error::Login) => format!("{} has a problem, trying again", self.brand()),
            Err(Error::Net(text)) if text.contains("campaign list") => {
                "The campaign list service does not answer, the last list is used".to_owned()
            }
            Err(Error::Net(_)) => format!("{} cannot be reached, trying again", self.brand()),
            Err(Error::Busy | Error::Status(_)) => format!("{} has a problem, trying again", self.brand()),
            Err(e) => e.to_string(),
        };
        job(self).failed(now, error, most);
        if let Some(text) = job(self).problem(now).map(str::to_owned) {
            self.store.note(now, Kind::Problem, &text);
        }
    }

    async fn really_signed_out(&self) -> bool {
        match &self.site {
            Some(site) => matches!(site.check().await, Err(Error::Login)),
            None => false,
        }
    }

    fn lose_login(&mut self, now: i64) {
        self.leave_account();
        self.signed_out = Some(self.login_ended());
        let text = format!("{} ended the login, sign in again", self.brand());
        self.store.note(now, Kind::Problem, &text);
        self.tell(About::Trouble, &text, "");
    }

    fn leave_account(&mut self) {
        if let Err(e) = account::forget(&self.dir) {
            println!("{e}");
        }
        (self.site, self.inventory, self.current, self.wanted) = (None, None, None, None);
        self.picture = None;
        (self.look, self.stood) = (Job::default(), 0);
        self.link = Job::default();
        self.choose = Job::default();
        self.poll = Job::default();
        self.attempts.clear();
        self.links.clear();
        self.held.clear();
        self.codes.clear();
        self.unsure.clear();
        self.linked_at = 0;
        self.rebuild();
    }

    fn turn_to(&mut self, kick: bool) {
        if self.kick() == kick {
            return;
        }
        self.store.settings.kick = kick;
        (self.turn, self.listed, self.lists, self.silent) = (0, 0, Job::default(), false);
        (self.friends_at, self.friends) = (0, Vec::new());
        self.public.clear();
        self.over.clear();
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
        if self.site.as_ref().is_none_or(|t| t.account().user_id != account.user_id) {
            self.store.settings.claimed.clear();
            self.store.settings.pick = None;
        }
        self.store.settings.login = Some(account.login.clone());
        self.store.save()?;
        self.leave_account();
        let kick = account.client_id == KICK;
        self.turn_to(kick);
        self.store.settings.streamers.retain(|name| right_name(kick, name));
        self.store.save()?;
        account.save(&self.crew.vault, &self.dir)?;
        self.store.note(now, Kind::Info, &format!("Signed in to {}", self.brand()));
        self.site = Some(Arc::new(Site::new(self.http.clone(), account)));
        (self.code, self.offer, self.signed_out, self.checked) = (None, None, None, now);
        Ok(())
    }

    async fn read_list(&mut self, now: i64) -> Result<i64> {
        if self.kick() {
            let all = kick::campaigns(&self.http, now).await?;
            let (list, over) = all.into_iter().partition(|c| now < c.ends_at);
            (self.public, self.over) = (self.kept(list), over);
            self.rebuild();
            (self.look.due, self.choose.due, self.link.due, self.listed) = (now, now, now, now);
            return Ok(now + REFRESH);
        }
        let Ok(mut shared) = self.crew.list.try_lock() else {
            return Err(Error::Wait(LIST_BUSY));
        };
        let found = shared.fetch(&self.http, now, &mut self.turn).await;
        let silent = shared.silent(now);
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
        if silent && !self.silent {
            self.store.note(now, Kind::Problem, EVENTS_SILENT);
        }
        self.silent = silent;
        if let Some(list) = list {
            self.public = self.kept(list);
            self.rebuild();
            self.place_codes();
            (self.choose.due, self.link.due) = (now, now);
            if let Some(inventory) = &self.inventory
                && self.public.iter().any(|c| c.event && !inventory.campaigns.iter().any(|k| k.id == c.id))
            {
                self.look.due = now;
            }
        }
        self.listed = now;
        Ok(now + REFRESH)
    }

    async fn read_inventory(&mut self, now: i64) -> Result<i64> {
        let Some(site) = self.site.clone() else {
            return Ok(now + REFRESH);
        };
        let due = now - self.checked >= REFRESH;
        if due {
            site.check().await?;
            self.checked = now;
        }
        self.links.retain(|_, linked| *linked || !self.store.settings.kick);
        let before = self.inventory.as_ref().map_or(&[][..], |i| &i.campaigns);
        let mut inventory = site.inventory(&[&self.public, &self.over, before]).await?;
        let known = self.inventory.iter().flat_map(|i| &i.campaigns);
        inventory.campaigns.extend(known.filter(|c| c.event).cloned());
        let mut pause = REFRESH;
        if self.public.iter().chain(&inventory.campaigns).any(|c| c.event) {
            if let Ok(events) = site.events().await {
                inventory.read_events(&events, &self.public, &site.account().user_id, now);
                if self.public.iter().flat_map(|c| &c.drops).any(|d| d.ball.is_some())
                    && let Some(rewards) = site.balls().await
                {
                    inventory.open_balls(&rewards, &self.store.settings.claimed);
                }
                self.stood = now;
            } else {
                pause = EVENTS_AGAIN;
                if now - self.stood > EVENTS_OLD {
                    let events = inventory.campaigns.iter_mut().filter(|c| c.event);
                    events.flat_map(|c| &mut c.drops).for_each(|d| d.opens = UNKNOWN);
                }
            }
        }
        let before = self.events();
        let rose = if self.inventory.is_some() { moved(&self.all, &inventory) } else { Vec::new() };
        let (held, claims): (Vec<_>, Vec<_>) = claimable(&inventory, now).into_iter().partition(|c| c.held);
        let settings = &mut self.store.settings;
        settings.told.retain(|_, ends| *ends > now - REMEMBER);
        settings.skip.retain(|_, ends| *ends > now - REMEMBER);
        let claimed = &mut settings.claimed;
        claimed.retain(|_, ends| *ends > now - REMEMBER);
        let known = claimed.len();
        claimed.retain(|id, _| !held.iter().any(|h| h.key == *id));
        if claimed.len() != known {
            self.store.save()?;
        }
        self.held = held;
        self.tell_held(now)?;
        self.inventory = Some(inventory);
        self.rebuild();
        self.handed_out(now, &before);
        for claim in std::mem::take(&mut self.unsure) {
            let mut drops = self.all.iter().filter(|c| !c.event).flat_map(|c| &c.drops);
            if drops.any(|d| d.claimed && d.id == claim.key) {
                self.earned(now, claim.day, &claim.name, &claim.game, &claim.image);
            }
        }
        self.notice(now, rose);
        self.choose.due = now;

        let mut refused = false;
        for claim in claims {
            if self.store.settings.claimed.contains_key(&claim.key) {
                continue;
            }
            let claimed = match site.claim(&claim.claim_id).await {
                Err(Error::Login) => return Err(Error::Login),
                Err(Error::Unlinked) => {
                    self.unlinked(now, claim)?;
                    continue;
                }
                Err(e) => {
                    self.store.note(now, Kind::Problem, &said(self.brand(), e));
                    false
                }
                Ok(claimed) => claimed,
            };
            if claimed {
                self.store.settings.claimed.insert(claim.key, claim.ends_at);
                self.earned(now, claim.day, &claim.name, &claim.game, &claim.image);
                self.store.save()?;
            } else {
                refused = true;
                let text =
                    format!("{} did not hand out {} ({}) yet, trying again", self.brand(), claim.name, claim.game);
                self.store.note(now, Kind::Problem, &text);
                self.unsure.push(claim);
            }
        }
        self.rebuild();
        let ask = due || self.picture.is_none();
        if ask {
            self.picture = site.picture().await.or(self.picture.take());
        }
        if ask && let Ok(codes) = site.codes().await {
            self.codes = codes;
            self.place_codes();
        }

        let open = |id: &String| {
            let mut drops = self.all.iter().flat_map(|c| &c.drops);
            drops.any(|d| d.key() == *id && !d.claimed) && !self.held.iter().any(|h| h.key == *id)
        };
        self.wanted = self.wanted.take().filter(open);
        if refused || self.wanted.is_some() {
            self.claim_fails += 1;
            return Ok(now + (30 << self.claim_fails.min(5)).min(600));
        }
        self.claim_fails = 0;
        Ok(now + pause)
    }

    fn unlinked(&mut self, now: i64, claim: Claim) -> Result<()> {
        let campaign = claim.claim_id.split('/').next().unwrap_or_default();
        self.links.insert(campaign.to_owned(), false);
        self.held.push(claim);
        self.tell_held(now)
    }

    fn events(&self) -> Vec<Campaign> {
        let told: HashSet<&str> = self.inventory.iter().flat_map(|i| &i.campaigns).map(|c| c.id.as_str()).collect();
        self.all.iter().filter(|c| c.event && told.contains(c.id.as_str())).cloned().collect()
    }

    fn handed_out(&mut self, now: i64, before: &[Campaign]) {
        let mut new = Vec::new();
        let mut earlier: HashMap<&str, &TimedDrop> = HashMap::new();
        for drop in before.iter().flat_map(|c| &c.drops) {
            earlier.entry(&drop.id).or_insert(drop);
        }
        for c in self.all.iter().filter(|c| c.event) {
            for d in &c.drops {
                let Some(was) = earlier.get(d.id.as_str()) else {
                    continue;
                };
                let over = d.claimed && (was.done > 0 || was.minutes > 0);
                if !was.claimed && (d.done > was.done || over) {
                    let day = (!d.claimed).then_some((d.done, d.times));
                    new.push((day, d.name.clone(), c.game.name.clone(), d.image().to_owned()));
                }
            }
        }
        for (day, name, game, image) in new {
            self.earned(now, day, &name, &game, &image);
        }
    }

    fn earned(&mut self, now: i64, day: Option<(u32, u32)>, name: &str, game: &str, image: &str) {
        if let Some((day, days)) = day {
            self.store.note(now, Kind::Info, &format!("Day {day} of {days} done: {name} ({game})"));
        } else {
            self.store.note_claim(now, name, game, image);
            self.tell(About::Claimed, &format!("Claimed {name} ({game})"), image);
        }
    }

    fn tell_held(&mut self, now: i64) -> Result<()> {
        if !self.wants(About::Link) {
            return Ok(());
        }
        let told = &mut self.store.settings.told;
        let mut new = Vec::new();
        for h in &self.held {
            let first = told.insert(format!("held {}", h.key), h.until).is_none();
            let near = h.until - now <= if first { SOON } else { LAST_DAY };
            let last = near && told.insert(format!("last {}", h.key), h.until).is_none();
            let what = if first { "Link your game account to get" } else { "Last day to link your game account for" };
            if first || last {
                new.push((format!("{what} {} ({})", h.name, h.game), h.image.clone()));
            }
        }
        for (text, image) in &new {
            self.tell(About::Link, text, image);
        }
        if new.is_empty() { Ok(()) } else { self.store.save() }
    }

    async fn read_links(&mut self, now: i64) -> Result<i64> {
        let Some(site) = self.site.clone() else {
            return Ok(now + REFRESH);
        };
        let mut links = HashMap::new();
        for place in 0..LINK_TRIES {
            let unknown = self.all.iter().filter(|c| !links.contains_key(&c.id));
            let logins: BTreeSet<String> = unknown
                .filter_map(|c| candidates(c, &[], LINK_TRIES).into_iter().nth(place))
                .map(|c| c.login)
                .collect();
            let found = site.links(&logins.into_iter().collect::<Vec<_>>()).await;
            links.extend(found.map_err(|e| match e {
                Error::Login => Error::Login,
                _ => Error::User("Twitch does not say which games you have linked, trying again".into()),
            })?);
        }
        self.links.extend(links);
        self.rebuild();
        (self.linked_at, self.choose.due) = (now, now);
        self.warn(now);
        Ok(now + REFRESH)
    }

    fn rebuild(&mut self) {
        let empty = Inventory::default();
        self.all = merge(self.public.clone(), self.inventory.as_ref().unwrap_or(&empty), &self.links);
        if self.store.settings.kick {
            let off = |c: &&Campaign| self.links.contains_key(&c.id);
            let pages: HashSet<String> = self.all.iter().filter(off).filter_map(|c| c.link_url.clone()).collect();
            for c in &mut self.all {
                let same = c.link_url.as_ref().is_some_and(|page| pages.contains(page));
                c.linked = (same || self.links.contains_key(&c.id)).then_some(false);
            }
        }
        let skip = &self.store.settings.skip;
        for campaign in &mut self.all {
            campaign.skip = skip.contains_key(&campaign.id);
            campaign.drops.iter_mut().for_each(|d| d.skip = skip.contains_key(&d.id));
        }
        for drop in self.all.iter_mut().flat_map(|c| &mut c.drops) {
            drop.take_all(&self.store.settings.claimed);
        }
    }

    fn place_codes(&mut self) {
        let (known, mut new) = (&mut self.store.settings.redeem, false);
        for code in &mut self.codes {
            let key = format!("{} {}", code.at, code.name);
            let prize = |c: &Campaign| {
                let mut all = c.drops.iter().flat_map(|d| &d.rewards);
                let named = all.clone().find(|r| same(&r.name, &code.name));
                let link = &named.or_else(|| all.next().filter(|_| same(&c.name, &code.name)))?.link;
                Some((c.starts_at, c.game.name.clone(), link.clone()))
            };
            let events = self.public.iter().filter(|c| c.event && c.starts_at <= code.at);
            if let Some((_, game, link)) = events.filter_map(prize).max() {
                new |= known.insert(key.clone(), (game.clone(), link.clone())) != Some((game, link));
            }
            if let Some((game, link)) = known.get(&key) {
                code.game.clone_from(game);
                if code.link.is_empty() {
                    code.link.clone_from(link);
                }
            }
        }
        if new && let Err(e) = self.store.save() {
            println!("{e}");
        }
    }

    fn notice(&mut self, now: i64, rose: Vec<String>) {
        let Some(current) = self.current.as_ref().filter(|c| !c.for_points()) else {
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
                let text = format!("{} also counted {}: {}", self.brand(), c.game.name, c.title());
                self.store.note(now, Kind::Info, &text);
            }
        }
    }

    fn named(&self) -> HashSet<String> {
        let mine = self.inventory.iter().flat_map(|i| &i.campaigns).filter(|c| !c.event).map(|c| c.id.clone());
        mine.chain(self.links.keys().cloned()).collect()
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
            _ if c.skip => false,
            Mode::PriorityList => self.place(c).is_some(),
            _ if self.store.settings.never.iter().any(|g| same(g, &c.game.name)) => false,
            _ if self.kick() && c.linked.is_none() => true,
            _ => c.event || c.linked == Some(true) || c.drops.iter().any(|d| d.required > 0 && d.free()),
        }
    }

    fn place(&self, c: &Campaign) -> Option<usize> {
        self.store.settings.games.iter().position(|g| same(g, &c.game.name))
    }

    fn counts(&self, id: &str) -> bool {
        self.current.as_ref().is_some_and(|c| c.campaign == id) || self.campaign(id).is_some_and(|c| self.picked(c))
    }

    fn possible(&self, c: &Campaign, now: i64) -> bool {
        let fits = |d: &TimedDrop| self.by_hand(&c.id) || self.ends(now, c.need(d)) <= d.closes();
        !self.aside(c, now) && c.next(now).is_some_and(fits)
    }

    fn aside(&self, c: &Campaign, now: i64) -> bool {
        self.attempts.get(&c.id).is_some_and(|a| a.until > now)
    }

    fn ends(&self, now: i64, minutes: u32) -> i64 {
        let seconds = i64::from(minutes) * 60;
        let rest = self.store.settings.rest.as_ref();
        rest.map_or(now + seconds, |r| r.after(now, seconds, self.store.settings.awake))
    }

    fn order(&self, now: i64) -> Vec<&Campaign> {
        let running = self.current.as_ref().filter(|c| c.mode == Some(Mode::LowAvailability));
        self.order_of(&self.all, running.map(|c| c.campaign.as_str()), now)
    }

    fn order_of<'a>(&self, all: &'a [Campaign], running: Option<&str>, now: i64) -> Vec<&'a Campaign> {
        let mut order: Vec<&Campaign> = all.iter().filter(|c| self.picked(c) && self.possible(c, now)).collect();
        let current = running.and_then(|id| order.iter().find(|o| o.id == id).copied());
        let low = self.store.settings.mode == Mode::LowAvailability;
        let current = current.filter(|_| low).map(|c| (c, c.patience(now)));
        let rank = |c: &Campaign| match &current {
            Some((current, _)) if c.id == current.id => 1,
            Some((_, patience)) if !patience.gives_way(c, now) => 2,
            _ => 0,
        };
        order.sort_by_cached_key(|c| match self.store.settings.mode {
            Mode::PriorityList => (self.place(c).unwrap_or(0), c.closes(now), 0),
            Mode::EndingSoonest => (0, c.closes(now), 0),
            Mode::LowAvailability => (rank(c), c.spare(now), c.closes(now)),
        });
        if self.wary > now {
            let named = self.named();
            order.sort_by_key(|c| self.doubted.contains(&c.id).then(|| !named.contains(&c.id)));
        }
        order.sort_by_key(|c| !self.by_hand(&c.id));
        order
    }

    async fn choose_channel(&mut self, now: i64) -> Result<i64> {
        let (never, started) = (i64::MAX, Instant::now());
        let later = |started: Instant| now + LOOK_AGAIN + started.elapsed().as_secs() as i64;
        self.quiet.clear();
        if self.wary <= now {
            self.doubted.clear();
        }
        let mut directory = HashMap::new();
        let order: Vec<String> = self.order(now).into_iter().map(|c| c.id.clone()).collect();
        let named = self.named();
        let began = self.questions;
        if began == 0 {
            let again: HashSet<&String> = order.iter().take(ALWAYS_ASKED).collect();
            let listed: HashSet<&String> = order.iter().collect();
            self.asked.retain(|id| listed.contains(id) && !again.contains(id) && !named.contains(id));
        }
        let (mut cut, mut spare) = (false, None);
        for (place, id) in order.iter().enumerate() {
            let mode = self.chosen_by(id);
            if let Some(current) = self.current.as_mut().filter(|c| c.campaign == *id) {
                current.mode = mode;
                self.end_round(cut);
                return Ok(never);
            }
            if self.asked.contains(id) {
                self.quiet.insert(id.clone());
                continue;
            }
            let free = named.contains(id);
            if !free && self.charged >= MOST_QUESTIONS {
                cut = true;
                continue;
            }
            let waiting = self.calls.as_ref().is_some_and(|calls| !calls.is_empty());
            if waiting || (self.current.is_some() && self.questions - began >= QUESTIONS_AT_ONCE) {
                if !self.current.as_ref().is_some_and(|c| c.for_points() || order[place..].contains(&c.campaign)) {
                    self.current = None;
                }
                return Ok(now);
            }
            let Some(mut campaign) = self.campaign(id).cloned() else {
                continue;
            };
            if self.kick() && !campaign.allowed.is_empty() {
                let far = self.looks * MOST_ASKED % campaign.allowed.len();
                campaign.allowed.rotate_left(far);
            }
            let before = self.questions;
            let found = self.find_channel(now, &campaign, &mut directory).await;
            let sure = match &found {
                Ok(Some((login, _))) => self.offered(now, &campaign, login).await,
                _ => Ok(true),
            };
            if !free {
                self.charged += self.questions - before;
            }
            if let Some((login, place)) = found? {
                if sure? {
                    self.begin(now, &campaign, login, place)?;
                    self.end_round(cut);
                    return Ok(never);
                }
                spare.get_or_insert((campaign, login, place));
                continue;
            }
            self.asked.insert(id.clone());
            self.quiet.insert(campaign.id);
        }
        self.end_round(cut);
        if let Some((campaign, login, place)) = spare {
            self.begin(now, &campaign, login, place)?;
            return Ok(never);
        }
        self.collect_points(now).await?;
        Ok(later(started))
    }

    async fn collect_points(&mut self, now: i64) -> Result<()> {
        self.current.take_if(|c| !c.for_points());
        if !self.store.settings.points || self.kick() || self.current.as_ref().is_some_and(|c| now - c.since < TURN) {
            return Ok(());
        }
        self.read_friends(now).await?;
        let watching = self.current.as_ref().map(|c| c.channel.clone());
        self.visited.extend(watching.iter().map(|login| (login.clone(), now)));
        let fresh = |f: &&Friend| self.tired.get(&f.login).is_none_or(|(until, _)| *until <= now);
        let longest_ago = |f: &&Friend| self.visited.get(&f.login).copied().unwrap_or(0);
        let next = self.live_friends().filter(fresh).min_by_key(longest_ago).map(|f| (f.login.clone(), f.game.clone()));
        if let Some((login, place)) = next.filter(|(login, _)| watching.as_ref() != Some(login)) {
            self.visited.insert(login.clone(), now);
            self.watch(now, "", "channel points", login, place);
        }
        Ok(())
    }

    async fn offered(&mut self, now: i64, campaign: &Campaign, login: &str) -> Result<bool> {
        let sure = self.wary <= now || campaign.event || self.kick() || self.by_hand(&campaign.id);
        let Some(site) = self.site.clone().filter(|_| !sure && !self.doubted.contains(&campaign.id)) else {
            return Ok(true);
        };
        self.questions += 1;
        match site.links(&[login.to_owned()]).await {
            Ok(here) if here.contains_key(&campaign.id) => Ok(true),
            Err(Error::Login) => Err(Error::Login),
            _ => {
                self.doubted.insert(campaign.id.clone());
                Ok(false)
            }
        }
    }

    fn begin(&mut self, now: i64, campaign: &Campaign, login: String, place: String) -> Result<()> {
        let over = |p: &String| *p != campaign.id && self.campaign(p).is_some_and(|c| !c.waits(now));
        if self.store.settings.pick.as_ref().is_some_and(over) {
            self.store.settings.pick = None;
            self.store.save()?;
        }
        self.start(now, campaign, login, place);
        Ok(())
    }

    fn end_round(&mut self, cut: bool) {
        if !cut {
            self.asked.clear();
            self.looks += 1;
        }
        (self.questions, self.charged) = (0, 0);
    }

    async fn find_channel(
        &mut self,
        now: i64,
        campaign: &Campaign,
        directory: &mut HashMap<String, Vec<Channel>>,
    ) -> Result<Option<(String, String)>> {
        let Some(site) = self.site.clone() else {
            return Ok(None);
        };
        if let Some(friend) = self.friend(now, campaign).await? {
            (self.panel, self.panel_at) = (Vec::new(), 0);
            return Ok(Some(friend));
        }
        let tried = self.attempts.get(&campaign.id).map(|a| a.tried.clone()).unwrap_or_default();
        let mut crossed_off = false;
        let mut asked = 0;
        for spot in campaign.spots().iter().take(MOST_SPOTS) {
            let slug = &spot.slug;
            if !slug.is_empty() && !directory.contains_key(slug) {
                self.questions += 1;
                let found = match site.channels(slug).await {
                    Err(e) if e.retryable() || matches!(e, Error::Login) => return Err(e),
                    Err(e) => {
                        self.store.note(now, Kind::Problem, &said(self.brand(), e));
                        Vec::new()
                    }
                    Ok(found) => found,
                };
                directory.insert(slug.clone(), found);
            }
            let all = candidates(campaign, directory.get(slug).map(Vec::as_slice).unwrap_or_default(), MOST_ASKED);
            for channel in &all {
                if tried.contains(&channel.login) {
                    crossed_off = true;
                    continue;
                }
                if asked == MOST_ASKED || self.avoid.get(&channel.login).is_some_and(|until| *until > now) {
                    continue;
                }
                asked += 1;
                self.questions += 1;
                match site.live_game(&channel.login).await {
                    Ok(Some(place)) if campaign.counts_in(&place) => {
                        let login = channel.login.clone();
                        (self.panel, self.panel_at) = (all, now);
                        return Ok(Some((login, place)));
                    }
                    Err(e) if stops_everything(&e) => return Err(e),
                    _ => {}
                }
            }
        }
        if crossed_off {
            self.set_aside(now, campaign);
        }
        Ok(None)
    }

    async fn read_friends(&mut self, now: i64) -> Result<()> {
        let streamers = &self.store.settings.streamers;
        if let Some(site) = self.site.clone().filter(|_| !streamers.is_empty() && now - self.friends_at >= FRIENDS) {
            self.friends = match site.favorites(streamers).await {
                Err(Error::Login) => return Err(Error::Login),
                found => found.unwrap_or_default(),
            };
            self.friends_at = now;
        }
        Ok(())
    }

    fn live_friends(&self) -> impl Iterator<Item = &Friend> {
        self.store.settings.streamers.iter().filter_map(|s| self.friends.iter().find(|f| f.login == *s))
    }

    async fn friend(&mut self, now: i64, campaign: &Campaign) -> Result<Option<(String, String)>> {
        self.read_friends(now).await?;
        let tried = self.attempts.get(&campaign.id).map(|a| a.tried.as_slice()).unwrap_or_default();
        let right = |f: &&Friend| {
            (campaign.event || self.kick() || f.campaigns.contains(&campaign.id))
                && campaign.counts_in(&f.game)
                && (campaign.allowed.is_empty() || campaign.allowed.contains(&f.login))
                && !tried.contains(&f.login)
                && self.avoid.get(&f.login).is_none_or(|until| *until <= now)
        };
        Ok(self.live_friends().find(right).map(|f| (f.login.clone(), f.game.clone())))
    }

    fn start(&mut self, now: i64, campaign: &Campaign, channel: String, place: String) {
        self.watch(now, &campaign.id, &campaign.game.name, channel, place);
    }

    fn watch(&mut self, now: i64, campaign: &str, what: &str, channel: String, place: String) {
        let Some(stream) = self.site.as_ref().map(|site| site.watch(&channel)) else {
            return;
        };
        self.store.note(now, Kind::Switched, &format!("Watching {channel} for {what}"));
        self.current = Some(Current {
            campaign: campaign.to_owned(),
            shown: campaign.to_owned(),
            reached: Reached::at(now),
            stream,
            channel,
            place,
            show: None,
            fixed: false,
            mode: self.chosen_by(campaign),
            since: now,
            counted: now,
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
            if current.for_points() {
                let before = self.tired.get(&current.channel).map_or(0, |(_, pause)| *pause);
                let pause = if current.polls > 0 { AVOID } else { (before * 2).clamp(AVOID, ASIDE) };
                self.tired.insert(current.channel, (now + pause, pause));
            } else {
                self.avoid.retain(|_, until| *until > now);
                self.avoid.insert(current.channel, now + AVOID);
            }
        }
        self.choose.due = now;
    }

    async fn watch_on(&mut self, now: i64) -> Result<i64> {
        let (Some(site), Some(current)) = (self.site.clone(), &mut self.current) else {
            return Ok(now);
        };
        let polled = current.stream.poll(&site).await;
        let watched = matches!(polled, Ok(Poll::Watched(_)));
        current.tracker.polled(now, watched);
        let seconds = (now - current.counted).clamp(0, 60);
        current.counted = now;
        let game = self.all.iter().find(|c| c.id == current.campaign).map(|c| &c.game.name);
        if watched && let Some(game) = game.or(current.show.as_ref().map(|s| &s.game_name)) {
            self.store.watched(now, game, seconds);
        }
        match polled {
            Ok(Poll::Ended) => {
                self.leave(now, "went offline");
                return Ok(now);
            }
            Ok(Poll::Refused) if current.for_points() => return Ok(now + POLL),
            Ok(Poll::Watched(_) | Poll::Refused) => {}
            Err(e) if stops_everything(&e) && !(e.retryable() && self.poll.fails >= POLL_TRIES) => return Err(e),
            Err(_) => {
                let campaign = current.campaign.clone();
                self.leave(now, "cannot be watched right now");
                if let Some(campaign) = self.campaign(&campaign).filter(|_| self.kick()).cloned() {
                    let attempt = self.attempts.entry(campaign.id.clone()).or_insert_with(new_attempt);
                    let since = attempt.refused.filter(|at| now - at < 2 * REFUSED).unwrap_or(now);
                    attempt.refused = Some(since);
                    if now - since >= REFUSED {
                        self.set_aside(now, &campaign);
                    }
                }
                return Ok(now);
            }
        }
        let turn = current.polls;
        current.polls += 1;
        let (login, wanted, fixed) = (current.channel.clone(), current.campaign.clone(), current.fixed);

        if turn % STREAM_EVERY == STREAM_EVERY - 1 {
            self.store.save_stats();
            match site.live(&login).await {
                Ok(Some(show)) if self.campaign(&wanted).is_none_or(|c| c.counts_in(&show.game)) => {
                    if let Some(current) = &mut self.current {
                        current.stream.follow(&show);
                        (current.place, current.show) = (show.game.clone(), Some(show));
                    }
                }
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
            match site.open_chest(&login).await {
                Ok(points) if points > 0 => self.store.points(now, points),
                Err(Error::Login) => return Err(Error::Login),
                _ => {}
            }
            if !fixed
                && !self.store.settings.streamers.contains(&login)
                && let Some(campaign) = self.campaign(&wanted).cloned()
                && let Some((friend, place)) = self.friend(now, &campaign).await?
            {
                (self.panel, self.panel_at) = (Vec::new(), 0);
                self.start(now, &campaign, friend, place);
                return Ok(now);
            }
        }
        if watched && turn % COUNTER_EVERY == 0 && now >= self.signal_at {
            self.signal(now, &site).await;
        }
        if !wanted.is_empty() && (turn % COUNTER_EVERY == 0 || self.runs_out(now)) {
            match site.progress().await {
                Ok(progress) => {
                    let place = self.current.as_ref().map(|c| c.place.as_str()).unwrap_or_default();
                    let counts = |c: &Campaign| c.event && c.counts_in(place) && c.next(now).is_some();
                    let events = if self.all.iter().any(counts) { site.events().await.ok() } else { None };
                    self.count(now, &progress, events.map(|e| (e, site.account().user_id.as_str())));
                }
                Err(Error::Login) => return Err(Error::Login),
                Err(_) => {}
            }
            if self.current.as_ref().is_some_and(|c| c.tracker.stalled()) {
                let due = self.read_inventory(now).await?;
                self.look.done(due);
                let unsure = self.stood < now && self.campaign(&wanted).is_some_and(|c| c.event);
                match &mut self.current {
                    Some(current) if unsure => current.tracker.gained(),
                    Some(current) if current.tracker.stalled() => self.give_up(now),
                    _ => {}
                }
            }
        }
        Ok(now + POLL)
    }

    async fn signal(&mut self, now: i64, site: &Site) {
        let Some(current) = &mut self.current else {
            return;
        };
        if current.show.is_none() {
            current.show = site.live(&current.channel).await.ok().flatten();
        }
        if let Some(show) = &current.show
            && site.signal(&current.channel, show, now).await.is_err()
        {
            self.signal_at = now + SIGNAL_PAUSE;
        }
    }

    fn count(&mut self, now: i64, progress: &Value, events: Option<(Value, &str)>) {
        let before = self.events();
        let Some(inventory) = &mut self.inventory else {
            return;
        };
        inventory.update(progress, &self.all);
        if let Some((events, user_id)) = events {
            inventory.read_events(&events, &self.public, user_id, now);
            self.stood = now;
        }
        let rose = moved(&self.all, inventory);
        let (claimed, kick) = (&self.store.settings.claimed, self.store.settings.kick);
        let waits = |key: &String| kick && self.held.iter().any(|h| h.key == *key);
        let mut open = claimable(inventory, now).into_iter();
        let full = open.find(|c| !c.held && !claimed.contains_key(&c.key) && !waits(&c.key));
        self.rebuild();
        self.handed_out(now, &before);
        self.notice(now, rose);
        let watched = self.current.as_ref().and_then(|c| self.campaign(&c.campaign));
        if let Some(full) = full {
            if self.wanted.is_none() {
                self.wanted = Some(full.key);
                self.look.due = now;
            }
        } else if !watched.is_some_and(|c| self.possible(c, now)) {
            self.choose.due = now;
        }
    }

    fn target(&self, now: i64) -> Option<&TimedDrop> {
        let shown = self.campaign(&self.current.as_ref()?.shown)?;
        let claiming = |d: &&TimedDrop| !d.claimed && self.claim_fails == 0 && self.wanted == Some(d.key());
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
        attempt.tried.push(current.channel.clone());
        let enough = attempt.tried.len() >= TRIES;
        self.avoid.retain(|_, until| *until > now);
        self.avoid.insert(current.channel, now + ASIDE);
        self.wary = now + ASIDE;
        if enough && let Some(campaign) = self.campaign(&current.campaign).cloned() {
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
        attempt.refused = None;
        let wait = if hours == 1 { "an hour".to_owned() } else { format!("{hours} hours") };
        let text = format!(
            "{} did not count {} ({}), trying again in {wait}",
            self.brand(),
            campaign.game.name,
            campaign.title()
        );
        self.store.note(now, Kind::Problem, &text);
        if hours == 1 {
            self.tell(About::Stuck, &text, &campaign.game.cover);
        }
    }

    async fn refresh_panel(&mut self, now: i64) {
        if self.state.receiver_count() == 0 || now - self.panel_at < PANEL {
            return;
        }
        let running = self.current.as_ref().and_then(|c| Some((self.campaign(&c.campaign)?.clone(), c.place.clone())));
        if let (Some(site), Some((campaign, place))) = (self.site.clone(), running) {
            self.panel_at = now;
            if let Ok(list) = site.channels(&campaign.spot(&place).slug).await {
                self.panel = candidates(&campaign, &list, MOST_ASKED);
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
                if let Some(site) = self.site.clone().filter(|s| s.account().client_id == TV) {
                    let _ = account::revoke(&self.http, site.account()).await;
                }
                self.leave_account();
                let text = format!("Signed out of {}", self.brand());
                self.turn_to(false);
                (self.code, self.offer, self.signed_out) = (None, None, None);
                self.store.settings.claimed.clear();
                self.store.settings.login = None;
                self.store.save().map_err(plain)?;
                self.store.note(now, Kind::Info, &text);
            }
            Command::Games { games } => {
                let list = clean(&games, MOST_GAMES);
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
                self.avoid.clear();
                let found = self.find_channel(now, &campaign, &mut HashMap::new()).await;
                let found = found.map_err(|e| said(self.brand(), e))?;
                let (login, place) =
                    found.ok_or_else(|| format!("Nobody is streaming {} with drops right now", campaign.game.name))?;
                self.start_by_hand(now, &campaign, login, place)?;
            }
            Command::Switch { campaign, channel } => {
                let campaign = self.ready(&campaign, now)?;
                let site = self.site.clone().ok_or("Sign in first")?;
                let login = channel.to_lowercase();
                let live = site.live_game(&login).await.map_err(|e| said(self.brand(), e))?;
                let allowed = campaign.allowed.is_empty() || campaign.allowed.contains(&login);
                match live {
                    Some(place) if campaign.counts_in(&place) && allowed => {
                        if self.current.as_ref().is_none_or(|c| c.campaign != campaign.id) {
                            self.panel.clear();
                            self.panel_at = 0;
                        }
                        self.attempts.remove(&campaign.id);
                        self.start_by_hand(now, &campaign, login, place)?;
                        self.current.iter_mut().for_each(|c| c.fixed = true);
                    }
                    Some(_) => return Err(format!("{login} does not give this drop right now")),
                    None => return Err(format!("{login} is offline")),
                }
            }
            Command::Pause { seconds } => {
                self.store.settings.paused = true;
                self.store.settings.pause_ends = seconds.map_or(0, |s| now + s.clamp(MINUTE, LONGEST_BREAK));
                self.current = None;
                self.poll = Job::default();
                self.store.save().map_err(plain)?;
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
                let open = self.all.iter().filter(|c| now < c.ends_at);
                let all: Vec<Value> = open.map(|c| self.view(c, now)).collect();
                return Ok(Value::from(all).to_string());
            }
            Command::Plan => return Ok(self.plan(now).to_string()),
            Command::Stats => return Ok(json!(self.store.stats).to_string()),
            Command::Stop => {
                self.store.save_stats();
                self.store.save_again(i64::MIN);
            }
            Command::Wish { list, name, on } => self.wish(now, list, &name, on)?,
            Command::Points { on } => {
                self.store.settings.points = on;
                self.store.save().map_err(plain)?;
                self.points_again(now);
            }
            Command::Skip { id, on } => {
                let of = self.all.iter().find(|c| c.id == id || c.drops.iter().any(|d| d.id == id));
                let ends = of.ok_or("This campaign is over")?.ends_at;
                if on {
                    self.store.settings.skip.insert(id.clone(), ends);
                    self.store.settings.pick.take_if(|pick| *pick == id);
                } else {
                    self.store.settings.skip.remove(&id);
                }
                self.store.save().map_err(plain)?;
                self.rebuild();
                self.choose.due = now;
            }
            Command::Hide { ids } => {
                let hidden = &self.store.settings.hidden;
                let held = self.held.iter().map(|h| format!("{}|{}|{}", h.game, h.name, h.until));
                let news = self.store.activity.iter().filter(|e| e.kind == Kind::News);
                let all = held.chain(news.map(|e| format!("{}|{}", e.at, e.text)));
                self.store.settings.hidden = all.filter(|id| ids.contains(id) || hidden.contains(id)).collect();
                self.store.save().map_err(plain)?;
            }
            Command::Rest { rest } => {
                if rest.as_ref().is_some_and(|r| !r.right()) {
                    return Err("Choose a time and at least one day".into());
                }
                (self.store.settings.rest, self.store.settings.awake) = (rest, 0);
                self.store.save().map_err(plain)?;
                self.keep_schedule(now);
            }
            Command::Notify { address, about, lang } => {
                let known = self.store.settings.letters.as_ref().map(|l| l.address.clone());
                let address = address.map(|a| a.trim().to_owned()).or(known.clone()).unwrap_or_default();
                let letters = Letters { address, about, lang };
                if letters.address.len() > ADDRESS || !letters.address.is_empty() && letters.host().is_none() {
                    return Err("This is not a web address".into());
                }
                if known.is_none_or(|known| known != letters.address) {
                    self.store.settings.mail.clear();
                    let again = |key: &String| ["held ", "last ", "late "].iter().any(|kind| key.starts_with(kind));
                    self.store.settings.told.retain(|key, _| !again(key));
                }
                let new = !self.wants(About::Week);
                self.store.settings.letters = Some(letters).filter(|l| !l.address.is_empty());
                if let Some(week) = self.store.last_week(now).filter(|week| new && week.late) {
                    self.store.settings.told.insert(week.key(), now);
                }
                self.store.save().map_err(plain)?;
                self.post = Job::default();
                self.tell_held(now).map_err(plain)?;
                self.warn(now);
            }
            Command::TestMessage => {
                let letters = self.store.settings.letters.clone().ok_or("Save an address first")?;
                let text = words(&letters.lang, "Messages from Dropster arrive here");
                return match letters.send(&self.http, &text, "").await {
                    Ok(()) => Ok("Message sent".into()),
                    Err(Error::Net(why)) => Err(why),
                    Err(e) => Err(e.to_string()),
                };
            }
            Command::Backup => {
                let mut copy = json!(self.store.settings);
                copy.as_object_mut().into_iter().for_each(|all| all.retain(|key, _| !PRIVATE.contains(&key.as_str())));
                return Ok(copy.to_string());
            }
            Command::Restore { copy } => {
                self.restore(now, copy)?;
                return Ok("Your games and settings are back".into());
            }
            Command::Token { token } => {
                let account = self.identify(token, account::new_device_id()).await.map_err(|e| match e {
                    Error::Login => "This login has expired. Sign in with a code instead.".into(),
                    e => plain(e),
                })?;
                self.offer = Some(account);
            }
            Command::Kick { token } => {
                let token = kick::token_in(&token).ok_or("This is not a Kick session token")?;
                let account = kick::sign_in(&self.http, token).await.map_err(|e| match e {
                    Error::Login => "Kick does not accept this token, copy it again".into(),
                    e => said(BRANDS[1], e),
                })?;
                self.use_account(now, account).map_err(plain)?;
            }
            Command::TakeOver => {
                let account = self.offer.take().ok_or("Choose the cookies.jar again")?;
                self.use_account(now, account).map_err(plain)?;
            }
        }
        Ok(String::new())
    }

    fn wish(&mut self, now: i64, list: Wishes, name: &str, on: bool) -> std::result::Result<(), String> {
        let mut name = name.trim().to_owned();
        if list == Wishes::Streamers {
            name = login_in(&name);
        }
        if on && list == Wishes::Streamers && !right_name(self.kick(), &name) {
            return Err(format!("This is not a {} name", self.brand()));
        }
        if on && list == Wishes::Stars && self.no_list() {
            return Err("Waiting for the list of campaigns".into());
        }
        let settings = &mut self.store.settings;
        let (names, most) = match list {
            Wishes::Never => (&mut settings.never, MOST_GAMES),
            Wishes::Streamers => (&mut settings.streamers, MOST_STREAMERS),
            Wishes::Stars => (&mut settings.stars, MOST_GAMES),
        };
        names.retain(|n| !same(n, &name));
        if on {
            if names.len() >= most {
                return Err("This list is full".into());
            }
            names.push(name);
            *names = clean(names, most);
        }
        self.store.save().map_err(plain)?;
        match list {
            Wishes::Never => self.choose.due = now,
            Wishes::Streamers => {
                self.friends_at = 0;
                self.points_again(now);
            }
            Wishes::Stars => self.news(now, false),
        }
        Ok(())
    }

    fn points_again(&mut self, now: i64) {
        let settings = &self.store.settings;
        let wanted = |c: &Current| settings.points && settings.streamers.contains(&c.channel);
        let ended = self.current.take_if(|c| c.for_points() && !wanted(c)).is_some();
        if ended || settings.points && self.current.is_none() {
            self.choose.due = now;
        }
    }

    fn restore(&mut self, now: i64, copy: Value) -> std::result::Result<(), String> {
        let wrong = || "This is not a backup of Dropster".to_owned();
        if !copy["games"].is_array() {
            return Err(wrong());
        }
        let mut new: Settings = serde_json::from_value(copy).map_err(|_| wrong())?;
        if new.rest.as_ref().is_some_and(|r| !r.right()) || !new.streamers.iter().all(|s| kick::is_slug(s)) {
            return Err(wrong());
        }
        new.streamers.retain(|name| right_name(self.kick(), name));
        let old = std::mem::take(&mut self.store.settings);
        self.store.settings = Settings {
            login: old.login,
            kick: old.kick,
            claimed: old.claimed,
            told: old.told,
            hidden: old.hidden,
            redeem: old.redeem,
            paused: old.paused,
            pause_ends: old.pause_ends,
            letters: old.letters,
            mail: old.mail,
            pick: None,
            awake: 0,
            games: clean(&new.games, MOST_GAMES),
            never: clean(&new.never, MOST_GAMES),
            stars: clean(&new.stars, MOST_GAMES),
            streamers: clean(&new.streamers, MOST_STREAMERS),
            ..new
        };
        self.store.save().map_err(plain)?;
        self.rebuild();
        self.news(now, false);
        (self.friends_at, self.choose.due) = (0, now);
        self.points_again(now);
        self.keep_schedule(now);
        Ok(())
    }

    fn ready(&self, campaign: &str, now: i64) -> std::result::Result<Campaign, String> {
        let campaign = self.campaign(campaign).ok_or("This campaign is over")?;
        if self.site.is_none() || self.inventory.is_none() {
            return Err("Sign in first".into());
        }
        if campaign.next(now).is_none() && campaign.linked == Some(false) {
            return Err(format!("Link your game account for {} first", campaign.game.name));
        }
        if campaign.next(now).is_none() {
            return Err(format!("There is nothing left to earn in {}", campaign.name));
        }
        Ok(campaign.clone())
    }

    fn start_by_hand(
        &mut self,
        now: i64,
        c: &Campaign,
        login: String,
        place: String,
    ) -> std::result::Result<(), String> {
        self.store.settings.pick = Some(c.id.clone());
        if self.store.settings.paused || self.resting(now).is_some() {
            self.resume(now)?;
        }
        self.start(now, c, login, place);
        self.store.save().map_err(plain)
    }

    fn resume(&mut self, now: i64) -> std::result::Result<(), String> {
        (self.store.settings.paused, self.store.settings.pause_ends) = (false, 0);
        self.store.settings.awake = self.resting(now).unwrap_or(self.store.settings.awake);
        self.rests = false;
        self.store.save().map_err(plain)?;
        self.store.note(now, Kind::Info, "Resumed");
        self.choose.due = now;
        Ok(())
    }

    fn problem(&self, now: i64) -> Option<&str> {
        let poll = self.current.as_ref().map(|_| &self.poll);
        let others = [&self.look, &self.choose, &self.login, &self.lists, &self.link];
        poll.into_iter().chain(others).find_map(|j| j.problem(now)).or(self.store.trouble.as_deref())
    }

    fn no_list(&self) -> bool {
        self.public.is_empty() && (!self.kick() || self.listed == 0)
    }

    fn why(&self, now: i64) -> String {
        let by_list = self.store.settings.mode == Mode::PriorityList;
        if by_list && self.store.settings.games.is_empty() && self.order(now).is_empty() {
            return "Pick the games you want drops for".into();
        }
        if self.inventory.is_none() {
            return "Getting ready".into();
        }
        if self.no_list() {
            return "Waiting for the list of campaigns".into();
        }
        if self.choose.fails > 0 {
            return self.choose.error.clone();
        }
        if let Some(first) = self.order(now).first() {
            return format!("Nobody is streaming {} with drops right now", first.game.name);
        }
        let mine = self.all.iter().filter(|c| self.picked(c) && c.starts_at <= now);
        let (events, mine): (Vec<&Campaign>, Vec<&Campaign>) = mine.partition(|c| c.event);
        if let Some(c) = mine.iter().chain(&events).find(|c| c.next(now).is_some() && self.aside(c, now)) {
            return format!("{} did not count {}, trying again later", self.brand(), c.game.name);
        }
        let open = |c: &&&Campaign| c.linked == Some(false) && c.drops.iter().any(|d| !d.claimed && !d.needs_sub);
        if let Some(c) = mine.iter().find(open) {
            return format!("Link your game account to earn {}", c.game.name);
        }
        let left = events.iter().flat_map(|c| c.timed()).filter(|d| !d.claimed && !d.skip && !d.ready());
        if let Some((worn, drop)) = left.filter_map(|d| Some((d.wear.as_ref()?, d))).find(|(worn, _)| worn.yours) {
            return format!("Wear {} in chat to earn {}", worn.name, drop.name);
        }
        if let Some(c) = events.iter().find(|c| c.waits(now)) {
            return format!("{} is done for today", c.game.name);
        }
        if by_list && !events.is_empty() && mine.is_empty() {
            return "Nothing left to earn for your games right now".into();
        }
        if mine.is_empty() && !by_list && !self.kick() && self.links.is_empty() {
            return "Twitch has not said yet which games you have linked".into();
        }
        if mine.is_empty() {
            let why = if by_list { "is running for your games" } else { "is running for a game you have linked" };
            return format!("Nothing {why} right now");
        }
        "Nothing left to earn for your games right now".into()
    }

    fn doing(&self, now: i64) -> String {
        let game = self.current.as_ref().and_then(|c| self.campaign(&c.shown)).map(|c| &c.game.name);
        match (&self.site, game) {
            (None, _) if self.code.is_some() => "Waiting for the code".into(),
            (None, _) if self.signed_out.is_some() => "Sign in again".into(),
            (None, _) => "Not signed in".into(),
            _ if self.store.settings.paused || self.resting(now).is_some() => "Paused".into(),
            _ if self.problem(now).is_some() => "Has a problem".into(),
            (_, Some(game)) => format!("Mining {game}"),
            _ if self.current.as_ref().is_some_and(Current::for_points) => "Collecting channel points".into(),
            _ if self.inventory.is_none() => "Getting ready".into(),
            _ => "Nothing to earn right now".into(),
        }
    }

    fn plan(&self, now: i64) -> Value {
        let (steps, missed) = self.plan_of(now);
        json!({"steps": steps, "missed": missed.iter().map(|(c, drops)| json!({"campaign": c, "drops": drops})).collect::<Vec<_>>()})
    }

    fn plan_of(&self, now: i64) -> (Vec<Value>, Vec<(String, Vec<String>)>) {
        struct Step {
            campaign: String,
            from: i64,
            to: i64,
            drops: Vec<String>,
        }
        let mut all = self.all.clone();
        let mut steps: Vec<Step> = Vec::new();
        let mut running = self.current.as_ref().map(|c| c.campaign.clone());
        let settings = &self.store.settings;
        let mut at = if settings.paused { now.max(settings.pause_ends) } else { now };
        let names = if settings.mode == Mode::PriorityList { settings.games.len() } else { settings.never.len() };
        let long = |id: &String| 1 + id.len() / LONG_ID;
        let named = |d: &TimedDrop| long(&d.id) + d.after.iter().map(long).sum::<usize>();
        let size = |c: &Campaign| 1 + c.drops.iter().map(named).sum::<usize>();
        let work = all.len() * names / NAMES_AS_WORK + all.iter().filter(|c| self.picked(c)).map(size).sum::<usize>();
        let mut rounds = MOST_STEPS.min(PLAN_WORK / work.max(1));
        while rounds > 0 {
            rounds -= 1;
            at = self.resting(at).unwrap_or(at);
            if self.resting(at).is_some() {
                break;
            }
            let mine = all.iter().filter(|c| self.picked(c));
            let open = mine.flat_map(|c| c.timed().filter(|d| !d.claimed).map(|d| d.starts_at.max(d.opens)));
            let later = open.chain(self.attempts.values().map(|a| a.until));
            let later = later.filter(|later| (at + 1..UNKNOWN).contains(later)).min();
            let order = self.order_of(&all, running.as_deref(), at);
            let Some(id) = order.into_iter().min_by_key(|c| self.quiet.contains(&c.id)).map(|c| c.id.clone()) else {
                match later {
                    Some(later) => at = later,
                    None => break,
                }
                continue;
            };
            let Some(campaign) = all.iter_mut().find(|c| c.id == id) else {
                break;
            };
            let Some(drop) = campaign.next(at).cloned() else {
                break;
            };
            let from = at;
            let mut minutes = campaign.need(&drop);
            if self.ends(from, minutes) > drop.closes() {
                campaign.drops.iter_mut().filter(|d| d.id == drop.id).for_each(|d| d.skip = true);
                continue;
            }
            let cut = later.filter(|later| *later < self.ends(from, minutes));
            if let Some(cut) = cut {
                minutes = longest(minutes, |m| self.ends(from, m) <= cut);
            }
            let to = self.ends(from, minutes);
            at = cut.unwrap_or(to);
            let done = campaign.watch(&drop, minutes, from);
            match steps.last_mut().filter(|last| last.campaign == id && from - last.to < 60) {
                Some(last) => {
                    last.to = to;
                    last.drops.extend(done);
                }
                None if minutes > 0 => steps.push(Step { campaign: id.clone(), from, to, drops: done }),
                None => {}
            }
            running = Some(id);
        }
        let open = |c: &Campaign| now < c.ends_at && self.picked(c);
        let missed = all.iter().zip(&self.all).filter(|(c, _)| open(c)).filter_map(|(c, before)| {
            let left = |(d, before): &(&TimedDrop, &TimedDrop)| {
                let mine = c.event || c.linked != Some(false) || d.free();
                let open = d.required > 0 && !d.needs_sub && d.ready() && d.opens < UNKNOWN;
                mine && open && !d.claimed && !before.skip && !before.full()
            };
            let drops: Vec<String> =
                c.drops.iter().zip(&before.drops).filter(left).map(|(d, _)| d.id.clone()).collect();
            (!drops.is_empty()).then(|| (c.id.clone(), drops))
        });
        let missed = if rounds > 0 { missed.collect() } else { Vec::new() };
        let step = |s: &Step| json!({"campaign": s.campaign, "from": s.from, "to": s.to, "drops": s.drops});
        (steps.iter().map(step).collect(), missed)
    }

    pub fn person(&self, now: i64) -> Person {
        let account = self.site.as_ref().map(|s| s.account());
        let login = account.map(|a| a.login.clone()).or_else(|| self.store.settings.login.clone());
        let empty = login.is_none() && self.code.is_none() && self.signed_out.is_none();
        let user_id = account.map(|a| a.user_id.clone());
        Person { login, kick: self.kick(), user_id, picture: self.picture.clone(), text: self.doing(now), empty }
    }

    fn view(&self, c: &Campaign, now: i64) -> Value {
        let inside = |d: &TimedDrop| {
            let names = d.rewards.iter().map(|r| r.name.clone()).filter(|name| c.event && *name != d.name);
            names.collect::<Vec<_>>()
        };
        let drops: Vec<Value> = c
            .drops
            .iter()
            .zip(c.needs())
            .map(|(d, need)| {
                json!({
                    "id": d.id, "name": d.name, "image": d.image(),
                    "required": d.required, "minutes": d.minutes, "need": need, "claimed": d.claimed,
                    "after": d.after, "sub": d.needs_sub, "starts": d.starts_at, "ends": d.closes(),
                    "times": d.times, "done": d.done, "inside": inside(d),
                    "wear": d.wear.as_ref().map(|w| &w.name), "worn": d.wear.as_ref().is_some_and(|w| w.on),
                    "skip": d.skip, "opens": Some(d.opens).filter(|opens| (now + 1..UNKNOWN).contains(opens)),
                })
            })
            .collect();
        json!({
            "id": c.id, "name": c.name, "game": c.game.name, "cover": c.game.cover,
            "event": c.event, "skip": c.skip, "starts": c.starts_at, "ends": c.ends_at, "linked": c.linked, "free": c.free(), "link_url": c.link_url,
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
        let mut room = MOST_SHOWN;
        queue.retain(|c| {
            let fits = c.drops.len() <= room;
            room -= if fits { c.drops.len() } else { 0 };
            fits
        });
        queue.truncate(30);
        let also = self.risen.iter().map(|(id, _)| id.as_str()).filter(|id| Some(*id) != shown);
        let mining: Vec<&str> = shown.into_iter().chain(also).collect();
        let mining = if current.is_some() { mining } else { Vec::new() };

        let mut channels: Vec<Value> = Vec::new();
        let mut add = |c: &Channel, of: &Campaign, place: &str| {
            if !channels.iter().any(|known| known["login"] == c.login.as_str()) {
                let channel = json!({"login": c.login, "viewers": c.viewers, "game": place, "campaign": of.id});
                channels.push(channel);
            }
        };
        if let Some((c, of)) = self.current.as_ref().and_then(|c| Some((c, self.campaign(&c.campaign)?))) {
            let viewers = self.panel.iter().find(|p| p.login == c.channel).map_or(0, |p| p.viewers);
            let place = &of.spot(&c.place).name;
            add(&Channel { id: String::new(), login: c.channel.clone(), viewers }, of, place);
            self.panel.iter().filter(|p| p.viewers > 0).take(30).for_each(|p| add(p, of, place));
        }

        let shown_too =
            mining.iter().filter_map(|id| self.campaign(id)).filter(|c| !queue.iter().any(|q| q.id == c.id));
        let campaigns: Vec<Value> = shown_too.chain(queue.iter().copied()).map(|c| self.view(c, now)).collect();
        let account = self.site.as_ref().map(|s| s.account());
        let person = self.person(now);
        self.crew.people.send_if_modified(|all| match all.get_mut(&self.id) {
            Some(old) if *old != person => {
                *old = person;
                true
            }
            _ => false,
        });
        let settings = &self.store.settings;
        let resting = self.resting(now).filter(|_| !settings.paused);
        let with = self.current.as_ref().filter(|c| c.for_points()).map(|c| &c.channel);
        let idle = (account.is_some() && current.is_none() && !settings.paused && resting.is_none())
            .then(|| json!({"text": self.why(now), "next": self.choose.due.min(self.look.due), "with": with}));
        let pause_ends = Some(settings.pause_ends).filter(|ends| settings.paused && *ends > 0);
        let state = json!({
            "version": crate::web::version(),
            "seat": self.id,
            "kick": self.kick(),
            "account": account.map(|a| json!({"login": a.login, "imported": a.client_id == ANDROID})),
            "code": self.code.as_ref().map(|c| json!({"code": c.device.user_code, "uri": c.device.uri, "expires": c.expires})),
            "signed_out": self.signed_out,
            "offer": self.offer.as_ref().map(|a| &a.login),
            "paused": self.store.settings.paused,
            "pause_ends": pause_ends.map(|ends| self.resting(ends).unwrap_or(ends)),
            "problem": self.problem(now),
            "idle": idle,
            "current": current,
            "mining": mining,
            "queue": queue.iter().map(|c| &c.id).collect::<Vec<_>>(),
            "campaigns": campaigns,
            "channels": channels,
            "games": settings.games,
            "mode": settings.mode,
            "never": settings.never,
            "streamers": settings.streamers,
            "points": settings.points,
            "stars": settings.stars,
            "rest": settings.rest,
            "resting": resting,
            "notify": settings.letters.as_ref().map(|l| json!({"to": l.host(), "about": l.about})),
            "held": self.held.iter().map(|h| json!({"name": h.name, "game": h.game, "image": h.image, "until": h.until, "link_url": h.link_url})).collect::<Vec<_>>(),
            "codes": self.codes,
            "linked_at": self.linked_at,
            "activity": self.store.activity,
            "hidden": self.store.settings.hidden,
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

fn folded(name: &str) -> impl Iterator<Item = char> + '_ {
    name.chars().flat_map(char::to_lowercase).map(|c| if c == '\u{3c2}' { '\u{3c3}' } else { c })
}

fn same(a: &str, b: &str) -> bool {
    folded(a).eq(folded(b)) && a.to_lowercase() == b.to_lowercase()
}

fn clean(names: &[String], most: usize) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty() && n.len() <= 200) {
        if !list.iter().any(|known| same(known, name)) && list.len() < most {
            list.push(name.to_owned());
        }
    }
    list
}

pub(crate) fn is_login(name: &str) -> bool {
    let letter = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    (1..=25).contains(&name.len()) && name.bytes().all(letter)
}

fn right_name(kick: bool, name: &str) -> bool {
    if kick { kick::is_slug(name) } else { is_login(name) }
}

fn plain(e: impl Into<Error>) -> String {
    said(BRANDS[0], e.into())
}

fn said(brand: &str, e: Error) -> String {
    match e {
        Error::Net(_) => format!("{brand} cannot be reached right now"),
        Error::Busy | Error::Status(_) => format!("{brand} has a problem right now, try again in a minute"),
        Error::Login => format!("{brand} does not accept the login any more, sign in again"),
        e => e.to_string(),
    }
}

fn longest(below: u32, fits: impl Fn(u32) -> bool) -> u32 {
    let (mut low, mut high) = (0, below.saturating_sub(1));
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if fits(middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

fn stops_everything(e: &Error) -> bool {
    e.retryable() || matches!(e, Error::Login | Error::Outdated(_) | Error::Io(_))
}

fn new_attempt() -> Attempt {
    Attempt { tried: Vec::new(), refused: None, until: 0, pause: ASIDE }
}

fn candidates(campaign: &Campaign, directory: &[Channel], guesses: usize) -> Vec<Channel> {
    let fresh = |c: &Channel| directory.iter().any(|d| d.login == c.login);
    let mut all = directory.to_vec();
    for known in &campaign.live {
        if !all.iter().any(|c| c.login == known.login) {
            all.push(known.clone());
        }
    }
    if !campaign.allowed.is_empty() {
        let allowed: HashSet<&str> = campaign.allowed.iter().map(String::as_str).collect();
        all.retain(|c| allowed.contains(c.login.as_str()));
        for login in campaign.allowed.iter().take(guesses) {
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
    use crate::fake::{Event, KICK_TOKEN, Shared, TOKEN, World, serve};
    use crate::kick::KICK;
    use crate::vault::Vault;
    use crate::vault::tests::{files, holds};
    use serde_json::Value;
    use std::sync::Mutex;

    const START: i64 = 1_800_000_000;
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
            account.save(&Vault::open(&dir, None), &dir).unwrap();
            Test::open(world, games, dir).await
        }

        async fn open(world: World, games: &[&str], dir: PathBuf) -> Test {
            let world = Arc::new(Mutex::new(world));
            let http = Http::fake(serve(&world).await);
            let (state, page) = watch::channel(String::new());
            let mut miner = Miner::new(Crew::new(http, Vault::open(&dir, None)), FIRST, state).unwrap();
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
                if self.miner.store.settings.kick {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                self.world.lock().unwrap().pass(step);
                self.now += step;
            }
            self.miner.tick(self.now).await;
        }

        async fn say(&mut self, command: Command) -> Reply {
            let reply = self.miner.command(self.now, command).await;
            self.miner.publish(self.now);
            reply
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

    const DAY: i64 = 24 * HOUR;

    fn party(times: u32) -> World {
        let mut w = World::new(START);
        w.campaign("chess", "Chess", 48, &[("c1", 15)]).linked = false;
        w.event("Party", &["Cards", "Chat"], 9 * 24, times);
        w.channel("chat_one", "Chat");
        w
    }

    async fn party_drop(t: &mut Test) -> Value {
        let all: Value = serde_json::from_str(&t.say(Command::Catalog).await.unwrap()).unwrap();
        all.as_array().unwrap().iter().find(|c| c["event"] == true).unwrap()["drops"][0].clone()
    }

    async fn automatic(world: World) -> Test {
        let mut t = Test::new(world, &[]).await;
        t.miner.store.settings.mode = Mode::EndingSoonest;
        t
    }

    #[tokio::test]
    async fn an_event_is_mined_a_little_every_day() {
        let mut t = automatic(party(3)).await;
        t.run(5 * MINUTE).await;
        let s = t.state();
        assert_eq!((t.watching().as_str(), s["current"]["drop"].as_str().unwrap()), ("chat_one", "group-Party"));
        assert_eq!((&s["channels"][0]["game"], &s["campaigns"][0]["game"]), (&json!("Chat"), &json!("Party")));
        assert_eq!((&s["campaigns"][0]["event"], &s["campaigns"][0]["drops"][0]["times"]), (&json!(true), &json!(3)));
        assert!(s["current"]["confirmed"].as_i64().unwrap() > START);
        t.run(20 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.world(|w| w.events[0].grants)), ("nobody", 1));
        assert_eq!((t.noted("Day 1 of 3 done: Ball Party (Party)"), t.noted("Claimed")), (1, 0));
        t.run(22 * HOUR).await;
        assert_eq!((t.watching().as_str(), t.world(|w| w.events[0].grants)), ("nobody", 1));
        t.run(26 * HOUR).await;
        assert_eq!((t.world(|w| w.events[0].grants), t.noted("Day 2 of 3 done")), (2, 1));
        t.run(26 * HOUR).await;
        assert_eq!((t.world(|w| w.events[0].grants), t.noted("Claimed Ball Party (Party)")), (3, 1));
        let asked = t.world(|w| w.asked("video.example"));
        t.run(2 * DAY).await;
        assert_eq!((t.watching().as_str(), t.world(|w| w.asked("video.example"))), ("nobody", asked));
        assert_eq!((t.noted("Claimed"), t.noted("did not")), (1, 0));
    }

    #[tokio::test]
    async fn a_finished_day_is_shown_with_its_next_start() {
        let mut t = automatic(party(3)).await;
        t.run(25 * MINUTE).await;
        let drop = party_drop(&mut t).await;
        let opens = t.world(|w| w.events[0].closes);
        assert_eq!((&drop["done"], &drop["opens"], &drop["claimed"]), (&json!(1), &json!(opens), &json!(false)));
        assert_eq!((&drop["minutes"], &drop["need"]), (&json!(0), &json!(20)));
        assert_eq!(drop["ends"], json!(t.world(|w| w.events[0].ends) - DAY));
    }

    fn wish(list: Wishes, name: &str, on: bool) -> Command {
        Command::Wish { list, name: name.into(), on }
    }

    #[tokio::test]
    async fn a_game_on_the_block_list_is_never_mined_by_itself() {
        let mut t = automatic(two_games()).await;
        t.say(wish(Wishes::Never, "rust", true)).await.unwrap();
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), &t.state()["never"]), ("tarkov_one", &json!(["rust"])));
        t.say(Command::Mine { campaign: "rust".into() }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.say(Command::Mode { mode: Mode::EndingSoonest }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "tarkov_one");
        t.say(wish(Wishes::Never, "Rust", false)).await.unwrap();
        t.world(|w| w.live("tarkov_one").on = false);
        t.run(6 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn a_skipped_reward_or_campaign_is_left_out() {
        let mut t = automatic(two_games()).await;
        t.run(MINUTE).await;
        t.say(Command::Skip { id: "r2".into(), on: true }).await.unwrap();
        t.run(24 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r1"), t.watching().as_str()), (1, "tarkov_one"));
        t.say(Command::Skip { id: "tarkov".into(), on: true }).await.unwrap();
        t.run(2 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        let all: Value = serde_json::from_str(&t.say(Command::Catalog).await.unwrap()).unwrap();
        let rust = all.as_array().unwrap().iter().find(|c| c["id"] == "rust").unwrap();
        assert_eq!((&rust["skip"], &rust["drops"][1]["skip"]), (&json!(false), &json!(true)));
        t.say(Command::Skip { id: "r2".into(), on: false }).await.unwrap();
        t.run(40 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r2"), t.noted("Claimed Drop t1")), (1, 0));
        assert!(t.say(Command::Skip { id: "unknown".into(), on: true }).await.is_err());
    }

    #[tokio::test]
    async fn a_favorite_streamer_comes_first_when_live_with_the_game() {
        let mut world = two_games();
        world.channel("friend", "Chess");
        let mut t = Test::new(world, &["Rust"]).await;
        t.say(wish(Wishes::Streamers, " Friend ", true)).await.unwrap();
        t.run(3 * MINUTE).await;
        assert_eq!((t.watching().as_str(), &t.state()["streamers"]), ("rust_one", &json!(["friend"])));
        t.world(|w| w.live("friend").game = "Rust".into());
        t.run(6 * MINUTE).await;
        assert_eq!(t.watching(), "friend");
        t.say(Command::Switch { campaign: "rust".into(), channel: "rust_two".into() }).await.unwrap();
        t.run(12 * MINUTE).await;
        assert_eq!(t.watching(), "rust_two");
        assert!(t.say(wish(Wishes::Streamers, "not a name!", true)).await.is_err());
    }

    fn points(on: bool) -> Command {
        serde_json::from_value(json!({"do": "points", "on": on})).unwrap()
    }

    async fn nothing_to_earn(world: World, games: &[&str], friends: &[&str]) -> Test {
        let mut t = Test::new(world, games).await;
        for friend in friends {
            t.say(wish(Wishes::Streamers, friend, true)).await.unwrap();
        }
        t.say(points(true)).await.unwrap();
        t
    }

    fn with(t: &Test) -> String {
        t.state()["idle"]["with"].as_str().unwrap_or("nobody").to_owned()
    }

    #[tokio::test]
    async fn a_favorite_streamer_is_watched_for_points_when_nothing_can_be_earned() {
        let mut world = two_games();
        world.channel("friend", "Chess");
        world.chest = "friend";
        let mut t = nothing_to_earn(world, &["Chess"], &["friend"]).await;
        t.run(31 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.watching().as_str()), ("friend", "nobody"));
        assert_eq!(t.idle(), "Nothing is running for your games right now");
        assert_eq!(t.miner.person(t.now).text, "Collecting channel points");
        let signals = t.world(|w| std::mem::take(&mut w.signals));
        assert!((29..=32).contains(&signals.len()), "{}", signals.len());
        assert!(signals.iter().all(|s| s[0]["properties"]["channel"] == "friend"));
        assert_eq!(t.world(|w| w.opened.clone()), ["friend"]);
        let day = t.miner.store.stats.days.values().next().unwrap();
        assert_eq!((day.points, day.games["Chess"].0 / MINUTE, day.games["Chess"].1), (50, 31, 0));
        assert_eq!((t.noted("Watching friend for channel points"), t.miner.store.activity.len()), (1, 1));
    }

    #[tokio::test]
    async fn points_are_only_collected_when_you_want_it() {
        let mut world = two_games();
        world.channel("friend", "Chess");
        let mut t = Test::new(world, &["Chess"]).await;
        t.say(wish(Wishes::Streamers, "friend", true)).await.unwrap();
        t.run(12 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.world(|w| w.signals.len())), ("nobody", 0));
        assert_eq!(t.state()["points"], false);
        t.say(points(true)).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!((with(&t).as_str(), &t.state()["points"]), ("friend", &json!(true)));
        t.say(points(false)).await.unwrap();
        assert_eq!((with(&t).as_str(), t.miner.current.is_none()), ("nobody", true));
        t.run(6 * MINUTE).await;
        assert_eq!(with(&t), "nobody");
    }

    #[tokio::test]
    async fn a_drop_goes_before_points() {
        let mut world = two_games();
        world.channel("friend", "Chess");
        world.live("rust_one").on = false;
        world.live("rust_two").on = false;
        let mut t = nothing_to_earn(world, &["Rust"], &["friend"]).await;
        t.run(20 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.idle().as_str()), ("friend", "Nobody is streaming Rust with drops right now"));
        let rounds = t.world(|w| w.asked("DirectoryPage_Game"));
        assert!((3..=6).contains(&rounds), "{rounds}");
        t.world(|w| w.live("rust_one").on = true);
        t.run(6 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.watching().as_str()), ("nobody", "rust_one"));
        t.run(40 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r1"), t.noted("Claimed Drop r2"), t.noted("No progress")), (1, 1, 0));
        assert_eq!(with(&t), "friend");
    }

    #[tokio::test]
    async fn the_next_favorite_streamer_follows_when_one_goes_offline_or_is_removed() {
        let mut world = two_games();
        for friend in ["ann", "ben", "cem"] {
            world.channel(friend, "Chess");
        }
        let mut t = nothing_to_earn(world, &["Chess"], &["ann", "ben", "cem"]).await;
        t.run(MINUTE).await;
        assert_eq!(with(&t), "ann");
        t.world(|w| w.live("ann").on = false);
        t.run(MINUTE).await;
        assert_eq!((with(&t).as_str(), t.noted("ann went offline")), ("ben", 1));
        t.say(wish(Wishes::Streamers, "ben", false)).await.unwrap();
        assert_eq!(with(&t), "nobody");
        t.run(MINUTE).await;
        assert_eq!(with(&t), "cem");
        t.say(Command::Restore { copy: json!({"games": ["Chess"], "streamers": ["cem"], "mode": "priority_list"}) })
            .await
            .unwrap();
        assert_eq!((with(&t).as_str(), &t.state()["points"]), ("nobody", &json!(false)));
        t.say(points(true)).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(with(&t), "cem");
        t.say(Command::Pause { seconds: None }).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!((with(&t).as_str(), t.miner.current.is_none()), ("nobody", true));
    }

    #[tokio::test]
    async fn live_favorites_take_turns_for_points() {
        let mut world = two_games();
        for friend in ["ann", "ben", "cem"] {
            world.channel(friend, "Chess");
        }
        world.live("cem").on = false;
        let mut t = nothing_to_earn(world, &["Chess"], &["ann", "ben", "cem"]).await;
        let mut turns = Vec::new();
        for minute in 0..200 {
            t.run(MINUTE).await;
            if turns.last() != Some(&with(&t)) {
                turns.push(with(&t));
            }
            t.world(|w| w.live("cem").on = minute >= 80);
        }
        assert_eq!(turns, ["ann", "ben", "ann", "cem", "ben", "ann", "cem"]);
        assert_eq!(t.noted("for channel points"), turns.len());
    }

    #[tokio::test]
    async fn the_only_live_favorite_is_kept_for_points() {
        let mut world = two_games();
        world.channel("ann", "Chess");
        world.channel("ben", "Chess").on = false;
        let mut t = nothing_to_earn(world, &["Chess"], &["ann", "ben"]).await;
        t.run(2 * HOUR).await;
        assert_eq!((with(&t).as_str(), t.noted("Watching ann")), ("ann", 1));
        t.world(|w| w.live("ben").on = true);
        t.run(6 * MINUTE).await;
        assert_eq!(with(&t), "ben");
    }

    #[tokio::test]
    async fn a_favorite_streamer_that_cannot_be_watched_makes_room_for_the_next() {
        let mut world = two_games();
        world.channel("ann", "Chess");
        world.channel("ben", "Chess");
        world.live("ann").broken = true;
        let mut t = nothing_to_earn(world, &["Chess"], &["ann", "ben"]).await;
        t.run(4 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.noted("ann cannot be watched right now")), ("ben", 1));
    }

    #[tokio::test]
    async fn a_long_search_does_not_interrupt_the_points() {
        let games: Vec<String> = (0..120).map(|n| format!("Game {n}")).collect();
        let mut world = World::new(START);
        for game in &games {
            world.campaign(game, game, 48, &[(&format!("drop of {game}"), 15)]);
        }
        world.channel("friend", "Chess");
        let names: Vec<&str> = games.iter().map(String::as_str).collect();
        let mut t = nothing_to_earn(world, &names, &["friend"]).await;
        t.run(20 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.noted("Watching friend")), ("friend", 1));
        assert!(t.world(|w| w.asked("DirectoryPage_Game")) >= 240);
    }

    #[tokio::test]
    async fn a_favorite_streamer_that_never_works_does_not_fill_the_log() {
        let mut world = two_games();
        world.channel("ann", "Chess");
        world.live("ann").broken = true;
        let mut t = nothing_to_earn(world, &["Chess"], &["ann"]).await;
        t.run(4 * HOUR).await;
        assert!((3..=8).contains(&t.noted("ann cannot be watched right now")), "{}", t.noted("ann cannot"));
        t.world(|w| (w.live("ann").broken, w.live("ann").dead) = (false, true));
        t.run(4 * HOUR).await;
        assert!((3..=8).contains(&t.noted("ann went offline")), "{}", t.noted("ann went offline"));
        t.world(|w| (w.live("ann").dead, w.live("ann").refuses) = (false, true));
        t.run(4 * HOUR).await;
        let more = t.noted("ann cannot be watched right now");
        assert!(more <= 14, "{more}");
        t.world(|w| w.live("ann").refuses = false);
        t.run(HOUR + 6 * MINUTE).await;
        assert_eq!(with(&t), "ann");
    }

    #[tokio::test]
    async fn a_full_disk_is_shown_and_costs_no_claim() {
        for name in ["config/settings.json", "logs/activity.json", "logs/stats.json"] {
            let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
            t.say(letters("https://ntfy.sh/topic")).await.unwrap();
            t.run(5 * MINUTE).await;
            let taken = t.dir.join(format!("{name}.tmp"));
            std::fs::create_dir_all(&taken).unwrap();
            t.run(2 * HOUR).await;
            assert_eq!(
                (t.world(|w| w.claimed.len()), t.noted("Claimed"), t.world(|w| w.mail.len())),
                (3, 3, 3),
                "{name}"
            );
            assert!(t.state()["problem"].as_str().is_some_and(|text| text.starts_with("data folder: ")), "{name}");
            std::fs::remove_dir(&taken).unwrap();
            t.run(HOUR).await;
            assert!(t.state()["problem"].is_null(), "{name}");
            let saved = Store::open(&Vault::open(&t.dir, None), &t.dir).unwrap();
            let claims = saved.activity.iter().filter(|e| e.kind == Kind::Claimed).count();
            let counted: u32 =
                saved.stats.days.values().flat_map(|day| day.games.values()).map(|(_, drops)| drops).sum();
            assert_eq!((claims, counted, saved.settings.claimed.len()), (3, 3, 3), "{name}");
            t.world(|w| {
                w.campaign("chess", "Chess", 48, &[("c1", 15)]);
                w.channel("chess_one", "Chess");
            });
            t.say(Command::Games { games: vec!["Chess".into()] }).await.unwrap();
            t.run(2 * HOUR).await;
            assert_eq!((t.noted("Claimed"), t.state()["problem"].is_null()), (4, true), "{name}");
        }
    }

    #[tokio::test]
    async fn a_stop_saves_what_a_full_disk_held_back() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.run(5 * MINUTE).await;
        let taken =
            ["config/settings.json.tmp", "logs/activity.json.tmp", "logs/stats.json.tmp"].map(|n| t.dir.join(n));
        taken.iter().for_each(|path| std::fs::create_dir_all(path).unwrap());
        t.run(2 * HOUR).await;
        taken.iter().for_each(|path| std::fs::remove_dir(path).unwrap());
        t.say(Command::Stop).await.unwrap();
        let saved = Store::open(&Vault::open(&t.dir, None), &t.dir).unwrap();
        let claims = saved.activity.iter().filter(|e| e.kind == Kind::Claimed).count();
        assert_eq!((claims, saved.settings.claimed.len()), (3, 3));
    }

    #[tokio::test]
    async fn a_pause_on_a_full_disk_stops_watching() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        std::fs::create_dir_all(t.dir.join("config/settings.json.tmp")).unwrap();
        assert!(t.say(Command::Pause { seconds: None }).await.is_err());
        assert_eq!((&t.state()["paused"], t.miner.current.is_none()), (&json!(true), true));
    }

    #[tokio::test]
    async fn an_outage_is_not_told_as_nobody_streaming() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(MINUTE).await;
        t.world(|w| w.down = true);
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.idle().as_str()), ("nobody", "Twitch has a problem, trying again"));
        t.world(|w| w.down = false);
        t.run(6 * MINUTE).await;
        assert_ne!(t.watching(), "nobody");
    }

    #[tokio::test]
    async fn an_outage_costs_minutes_and_not_an_hour() {
        for video_only in [false, true] {
            let mut world = World::new(START);
            world.campaign("later", "Rust", 48, &[("r1", 90)]).allowed = vec!["ann".into()];
            world.campaigns[0].starts = START + 25 * MINUTE;
            world.channel("ann", "Rust");
            let mut t = nothing_to_earn(world, &["Rust"], &["ann"]).await;
            t.run(10 * MINUTE).await;
            assert_eq!(with(&t), "ann");
            let outage = |t: &Test, on: bool| {
                t.world(|w| if video_only { w.live("ann").broken = on } else { w.down = on });
            };
            outage(&t, true);
            t.run(2 * MINUTE).await;
            outage(&t, false);
            t.run(6 * MINUTE).await;
            assert_eq!((with(&t).as_str(), t.noted("ann cannot be watched right now")), ("ann", 1));
            t.run(5 * MINUTE).await;
            outage(&t, true);
            t.run(90).await;
            outage(&t, false);
            t.run(7 * MINUTE).await;
            assert_eq!(t.watching(), "ann");
        }
    }

    #[tokio::test]
    async fn switching_points_off_in_an_outage_leaves_no_problem_behind() {
        let mut world = two_games();
        world.channel("friend", "Chess");
        let mut t = nothing_to_earn(world, &["Chess"], &["friend"]).await;
        t.run(5 * MINUTE).await;
        t.world(|w| w.live("friend").broken = true);
        t.run(25).await;
        assert_eq!((with(&t).as_str(), t.miner.poll.fails > 0), ("friend", true));
        t.say(points(false)).await.unwrap();
        t.world(|w| w.live("friend").broken = false);
        t.run(10 * MINUTE).await;
        assert_eq!(t.state()["problem"], Value::Null);
    }

    #[tokio::test]
    async fn points_go_on_where_a_drop_does_not_count() {
        let mut world = two_games();
        world.channels.retain(|c| c.login == "rust_one");
        world.counts = false;
        let mut t = nothing_to_earn(world, &["Rust"], &["rust_one"]).await;
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.run(9 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.noted("No progress on rust_one")), ("rust_one", 1));
        assert_eq!(t.idle(), "Twitch did not count Rust, trying again later");
    }

    #[tokio::test]
    async fn a_new_favorite_streamer_alone_starts_no_search() {
        let mut world = two_games();
        world.live("rust_one").on = false;
        world.live("rust_two").on = false;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(MINUTE).await;
        let before = t.world(|w| w.asked("DirectoryPage_Game"));
        t.say(wish(Wishes::Streamers, "ann", true)).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.world(|w| w.asked("DirectoryPage_Game")), before);
    }

    #[tokio::test]
    async fn a_drop_that_counts_elsewhere_does_not_turn_points_into_mining() {
        let mut world = two_games();
        world.channel("friend", "Chess");
        world.live("rust_one").on = false;
        world.live("rust_two").on = false;
        let mut t = nothing_to_earn(world, &["Rust"], &["friend"]).await;
        t.run(6 * MINUTE).await;
        t.world(|w| w.minutes.insert("r1".into(), 9));
        t.run(40 * MINUTE).await;
        assert_eq!((with(&t).as_str(), t.watching().as_str()), ("friend", "nobody"));
        assert_eq!(t.noted("Twitch also counted"), 0);
    }

    #[tokio::test]
    async fn the_schedule_rests_and_goes_on() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 100, &[("r1", 3000)]);
        world.channel("rust_one", "Rust");
        let mut t = automatic(world).await;
        let zoned = jiff::Timestamp::from_second(START).unwrap().to_zoned_datetime(jiff::tz::TimeZone::UTC);
        let minute = i64::from(zoned.hour()) * 60 + i64::from(zoned.minute());
        let rest = Rest { from: minute + 5, to: minute + 35, days: (1..8).collect(), zone: "UTC".into() };
        t.say(Command::Rest { rest: Some(rest.clone()) }).await.unwrap();
        t.run(4 * MINUTE).await;
        assert_eq!((t.watching().as_str(), &t.state()["resting"]), ("rust_one", &Value::Null));
        t.run(3 * MINUTE).await;
        let s = t.state();
        assert_eq!((t.watching().as_str(), s["idle"].is_null()), ("nobody", true));
        assert!((START + 34 * MINUTE..=START + 35 * MINUTE).contains(&s["resting"].as_i64().unwrap()));
        let asked = t.world(|w| w.asked("video.example"));
        t.run(20 * MINUTE).await;
        assert_eq!(t.world(|w| w.asked("video.example")), asked);
        t.run(10 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("schedule")), ("rust_one", 2));
        t.run(DAY - 30 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        t.say(Command::Resume).await.unwrap();
        t.run(MINUTE).await;
        assert_ne!(t.watching(), "nobody");
        assert!(t.say(Command::Rest { rest: Some(Rest { to: 5000, ..rest }) }).await.is_err());
        t.say(Command::Rest { rest: None }).await.unwrap();
        assert!(t.state()["rest"].is_null());
    }

    fn letters(address: &str) -> Command {
        let about = vec![About::Claimed, About::Trouble, About::Link, About::Campaigns];
        Command::Notify { address: Some(address.into()), about, lang: "de".into() }
    }

    #[tokio::test]
    async fn a_claim_is_sent_to_the_phone_in_the_chosen_language() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.say(letters("https://ntfy.sh/my-secret-topic")).await.unwrap();
        let page = t.state()["notify"].clone();
        assert_eq!((&page["to"], page.to_string().contains("secret")), (&json!("ntfy.sh"), false));
        t.run(20 * MINUTE).await;
        assert_eq!(t.world(|w| w.mail.clone()), ["ntfy.sh Abgeholt: Drop t1 (Tarkov)"]);
        t.say(letters("https://discord.com/api/webhooks/1/abc")).await.unwrap();
        t.say(Command::TestMessage).await.unwrap();
        let last = t.world(|w| w.mail.last().cloned()).unwrap();
        assert!(last.starts_with("discord.com {") && last.contains("\"embeds\""), "{last}");
        t.world(|w| w.mail_status = 404);
        assert!(t.say(Command::TestMessage).await.unwrap_err().contains("404"));
        assert!(t.say(letters("ftp://example.com")).await.is_err());
        assert!(t.miner.store.activity.iter().all(|e| !e.text.contains("abc") && !e.text.contains("secret")));
    }

    #[tokio::test]
    async fn a_message_waits_until_the_service_answers_again() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.say(letters("https://ntfy.sh/topic")).await.unwrap();
        t.world(|w| w.mail_status = 503);
        t.run(20 * MINUTE).await;
        assert_eq!((t.noted("Claimed"), t.world(|w| w.mail.len())), (1, 0));
        t.world(|w| w.mail_status = 200);
        t.run(6 * MINUTE).await;
        assert_eq!(t.world(|w| w.mail.len()), 1);
    }

    #[tokio::test]
    async fn waiting_messages_survive_another_language_and_a_corrected_address() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.say(letters("https://ntfy.sh/topic")).await.unwrap();
        t.world(|w| w.mail_status = 503);
        t.run(20 * MINUTE).await;
        t.say(Command::Notify { address: None, about: vec![About::Claimed], lang: "en".into() }).await.unwrap();
        t.world(|w| w.mail_status = 200);
        t.run(6 * MINUTE).await;
        assert_eq!(t.world(|w| w.mail.len()), 1);

        let mut world = two_games();
        world.campaigns[1].linked = false;
        world.minutes.insert("t1".into(), 15);
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(MINUTE).await;
        t.world(|w| w.mail_status = 404);
        t.say(letters("https://ntfy.sh/typo")).await.unwrap();
        t.run(MINUTE).await;
        t.world(|w| w.mail_status = 200);
        t.say(letters("https://ntfy.sh/right")).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.world(|w| w.mail.iter().filter(|m| m.contains("Tarkov")).count()), 1);
    }

    #[tokio::test]
    async fn a_refused_message_does_not_take_the_waiting_ones_with_it() {
        for (status, left) in [(400, 2), (413, 2), (422, 2), (404, 0)] {
            let mut t = Test::new(two_games(), &["Rust"]).await;
            t.say(letters("https://ntfy.sh/topic")).await.unwrap();
            for n in 1..=3 {
                t.miner.store.settings.mail.push_back((format!("message {n}"), String::new()));
            }
            t.world(|w| (w.mail_status, w.mail_refuses) = (status, "message 1"));
            t.miner.send_mail(START).await;
            assert_eq!(t.world(|w| w.mail.len()), left, "{status}");
            assert_eq!((t.miner.store.settings.mail.len(), t.noted("refused the message")), (0, 1), "{status}");
        }
    }

    #[tokio::test]
    async fn waiting_messages_survive_a_restart() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.say(letters("https://ntfy.sh/topic")).await.unwrap();
        t.world(|w| w.mail_status = 503);
        t.run(20 * MINUTE).await;
        assert_eq!((t.noted("Claimed"), t.world(|w| w.mail.len())), (1, 0));
        let mut t = Test::open(two_games(), &["Chess"], t.dir.clone()).await;
        t.run(MINUTE).await;
        assert_eq!(t.world(|w| w.mail.clone()), ["ntfy.sh Abgeholt: Drop t1 (Tarkov)"]);
        let mut t = Test::open(two_games(), &["Chess"], t.dir.clone()).await;
        t.run(MINUTE).await;
        assert_eq!(t.world(|w| w.mail.len()), 0);
    }

    #[tokio::test]
    async fn a_slow_service_gets_every_message_once() {
        let got = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (at, count) = (listener.local_addr().unwrap(), got.clone());
        let app = axum::Router::new().fallback(move || async move {
            count.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_secs(12)).await;
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        let mut t = Test::new(two_games(), &["Rust"]).await;
        (t.miner.http, t.miner.site) = (Http::new(), None);
        t.say(letters(&format!("http://{at}/hook"))).await.unwrap();
        t.miner.store.settings.mail.push_back(("Claimed one".into(), String::new()));
        t.miner.send_mail(START).await;
        t.miner.send_mail(START + HOUR).await;
        assert_eq!((got.load(Ordering::Relaxed), t.miner.store.settings.mail.len()), (1, 0));
    }

    #[tokio::test]
    async fn the_codes_are_there_right_after_signing_in() {
        let mut world = two_games();
        world.codes = vec!["You received a reward for : Blue Suit! Click here to redeem: ABCD-1234.".into()];
        let mut t = Test::open(world, &["Rust"], temp_dir()).await;
        t.say(Command::SignIn).await.unwrap();
        t.world(|w| w.confirmed = true);
        t.run(2 * MINUTE).await;
        assert_eq!(t.state()["codes"][0]["code"], "ABCD-1234");
    }

    #[tokio::test]
    async fn a_full_list_says_so() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        for n in 0..MOST_STREAMERS {
            t.say(wish(Wishes::Streamers, &format!("one{n}"), true)).await.unwrap();
        }
        assert_eq!(t.say(wish(Wishes::Streamers, "rust_two", true)).await.unwrap_err(), "This list is full");
        t.say(wish(Wishes::Streamers, "one7", true)).await.unwrap();
    }

    #[tokio::test]
    async fn a_claim_whose_answer_got_lost_is_still_written_down() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.say(letters("https://ntfy.sh/topic")).await.unwrap();
        t.run(13 * MINUTE).await;
        t.world(|w| w.claim_error = true);
        while t.noted("did not hand out") == 0 {
            t.run(20).await;
        }
        t.world(|w| {
            w.claimed.insert("t1".into());
            w.claim_error = false;
        });
        t.run(HOUR).await;
        assert_eq!((t.noted("Claimed Drop t1 (Tarkov)"), t.world(|w| w.mail.len())), (1, 1));
    }

    #[tokio::test]
    async fn only_the_chosen_kinds_of_messages_are_sent() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        let about = vec![About::Trouble];
        t.say(Command::Notify { address: Some("https://ntfy.sh/t".into()), about, lang: String::new() }).await.unwrap();
        t.run(20 * MINUTE).await;
        assert_eq!((t.noted("Claimed"), t.world(|w| w.mail.len())), (1, 0));
        t.world(|w| w.token_bad = true);
        t.run(40 * MINUTE).await;
        assert_eq!(t.world(|w| w.mail.clone()), ["ntfy.sh Twitch ended the login, sign in again"]);
    }

    fn about(kinds: &[About]) -> Command {
        Command::Notify { address: Some("https://ntfy.sh/t".into()), about: kinds.to_vec(), lang: "en".into() }
    }

    #[tokio::test]
    async fn a_drop_that_does_not_count_is_told_once() {
        let mut world = two_games();
        for login in ["rust_one", "rust_two"] {
            world.live(login).credits = Some("nothing".into());
        }
        let mut t = Test::new(world, &["Rust"]).await;
        t.say(about(&[About::Stuck])).await.unwrap();
        t.run(50 * MINUTE).await;
        let told = ["ntfy.sh Twitch did not count Rust (Campaign rust), trying again in an hour"];
        assert_eq!(t.world(|w| w.mail.clone()), told);
        t.run(5 * HOUR).await;
        assert!(t.noted("Twitch did not count Rust") > 1);
        assert_eq!(t.world(|w| w.mail.clone()), told);
    }

    #[tokio::test]
    async fn drops_that_will_not_finish_in_time_are_told_once_in_one_message() {
        let late = "ntfy.sh Not enough time left for Drop c2 (Chess), Drop c3 (Chess)".to_owned();
        for (kind, told) in [(About::Claimed, vec![]), (About::Late, vec![late])] {
            let mut world = two_games();
            world.campaign("short", "Chess", 1, &[("c1", 40), ("c2", 90), ("c3", 95)]);
            world.campaign("foreign", "Go", 1, &[("g1", 90)]).linked = false;
            world.campaign("later", "Chess", 9, &[("l1", 600)]).starts = START + 8 * HOUR;
            world.channel("chess_one", "Chess");
            world.channel("go_one", "Go");
            let mut t = Test::new(world, &["Chess", "Go", "Rust"]).await;
            t.say(about(&[kind])).await.unwrap();
            for minutes in [5, 30] {
                t.run(minutes * MINUTE).await;
                assert_eq!(t.world(|w| w.mail.clone()), told);
            }
        }
    }

    #[tokio::test]
    async fn a_long_list_of_late_drops_is_cut() {
        let mut world = two_games();
        let names: Vec<String> = (1..=8).map(|n| format!("c{n}")).collect();
        let drops: Vec<(&str, u32)> = names.iter().map(|n| (n.as_str(), 90)).collect();
        world.campaign("short", "Chess", 1, &drops);
        let mut t = Test::new(world, &["Chess"]).await;
        t.say(about(&[About::Late])).await.unwrap();
        t.run(5 * MINUTE).await;
        let mail = t.world(|w| w.mail.clone());
        assert_eq!((mail.len(), mail[0].matches("Drop c").count()), (1, MOST_NAMED));
        assert!(mail[0].ends_with(", +3"), "{}", mail[0]);
    }

    #[tokio::test]
    async fn the_week_is_told_once_on_monday_morning() {
        for points in [0, 50] {
            let mut t = Test::new(two_games(), &["Chess"]).await;
            t.say(about(&[About::Week])).await.unwrap();
            t.miner.store.watched(START - 5 * DAY, "Rust", 90 * MINUTE);
            t.miner.store.watched(START, "Rust", 5 * HOUR);
            t.miner.store.points(START, points);
            t.miner.store.got(START, "Rust");
            t.miner.store.got(START, "Chess");
            t.run(2 * DAY + 20 * HOUR).await;
            assert_eq!(t.world(|w| w.mail.len()), 0);
            t.run(12 * HOUR).await;
            let more = if points > 0 { ", channel points 50" } else { "" };
            assert_eq!(t.world(|w| w.mail.clone()), [format!("ntfy.sh Last week: drops 2, hours 5{more}")]);
            t.run(7 * DAY).await;
            assert_eq!(t.world(|w| w.mail.len()), 1);
        }
    }

    #[tokio::test]
    async fn the_week_is_told_later_when_dropster_was_off_on_monday() {
        for (off, told) in [(4 * DAY, 1), (8 * DAY, 1), (12 * DAY, 0)] {
            let mut t = Test::new(two_games(), &["Chess"]).await;
            t.say(about(&[About::Week])).await.unwrap();
            t.miner.store.got(START, "Rust");
            t.miner.store.save_stats();
            let mut t = Test::open(World::new(START + off), &["Chess"], t.dir.clone()).await;
            t.now = START + off;
            t.run(HOUR).await;
            assert_eq!(t.world(|w| w.mail.len()), told, "{off}");
            t.run(DAY).await;
            assert_eq!(t.world(|w| w.mail.len()), told, "{off}");
        }
    }

    #[tokio::test]
    async fn a_drop_that_waits_for_a_link_is_told_once() {
        let mut world = two_games();
        world.campaigns[1].linked = false;
        world.minutes.insert("t1".into(), 15);
        let mut t = Test::new(world, &["Rust"]).await;
        t.say(letters("https://ntfy.sh/t")).await.unwrap();
        t.run(2 * HOUR).await;
        let told = |t: &Test| t.world(|w| w.mail.iter().filter(|m| m.contains("Tarkov")).count());
        assert_eq!(told(&t), 1);
    }

    #[tokio::test]
    async fn a_drop_that_still_waits_for_a_link_is_told_again_on_its_last_day() {
        for (hours, told) in [(72, 2), (24, 1)] {
            let mut world = two_games();
            (world.campaigns[1].linked, world.campaigns[1].ends) = (false, START + hours * HOUR - 24 * HOUR);
            world.minutes.insert("t1".into(), 15);
            let mut t = Test::new(world, &["Rust"]).await;
            t.say(letters("https://ntfy.sh/t")).await.unwrap();
            let mails = |t: &Test, text: &str| t.world(|w| w.mail.iter().filter(|m| m.contains(text)).count());
            t.run(2 * HOUR).await;
            let until = t.miner.held[0].until;
            assert_eq!((mails(&t, "Tarkov"), mails(&t, "Letzter Tag")), (1, 0), "{hours}");
            t.run((until - t.now - HOUR).max(0)).await;
            assert_eq!((mails(&t, "Tarkov"), mails(&t, "Letzter Tag")), (told, told - 1), "{hours}");
        }
    }

    #[tokio::test]
    async fn a_new_campaign_of_a_favorite_game_is_told_once_when_announced_and_when_it_starts() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.run(MINUTE).await;
        t.say(letters("https://ntfy.sh/t")).await.unwrap();
        t.say(wish(Wishes::Stars, "Rust", true)).await.unwrap();
        t.run(40 * MINUTE).await;
        assert_eq!(t.noted("Rust:"), 0);
        t.world(|w| w.campaign("new", "Rust", 48, &[("n1", 15)]).starts = START + 3 * HOUR);
        t.run(HOUR).await;
        assert_eq!((t.noted("Announced for Rust: Campaign new"), t.noted("Started for Rust")), (1, 0));
        t.run(3 * HOUR).await;
        assert_eq!((t.noted("Announced for Rust"), t.noted("Started for Rust: Campaign new")), (1, 1));
        let told = t.world(|w| w.mail.iter().filter(|m| m.contains("Campaign new")).count());
        assert_eq!(told, 2);
        assert_eq!(t.miner.store.activity.iter().filter(|e| e.kind == Kind::News).count(), 2);
    }

    #[tokio::test]
    async fn a_deleted_notification_stays_deleted_and_the_log_keeps_it() {
        let mut world = two_games();
        world.campaigns[1].linked = false;
        world.minutes.insert("t1".into(), 15);
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(MINUTE).await;
        t.say(wish(Wishes::Stars, "Rust", true)).await.unwrap();
        t.world(|w| w.campaign("new", "Rust", 48, &[("n1", 15)]).starts = START + 3 * HOUR);
        t.run(HOUR).await;
        let s = t.state();
        let news = s["activity"].as_array().unwrap().iter().find(|e| e["kind"] == "news").unwrap();
        let news = format!("{}|{}", news["at"], news["text"].as_str().unwrap());
        let held = format!("Tarkov|Drop t1|{}", s["held"][0]["until"]);
        assert_eq!(s["hidden"], json!([]));
        t.say(Command::Hide { ids: vec![news.clone(), "never shown".into()] }).await.unwrap();
        assert_eq!(t.state()["hidden"], json!([news]));
        t.say(Command::Hide { ids: vec![held.clone()] }).await.unwrap();
        assert_eq!(t.state()["hidden"], json!([news, held]));
        assert_eq!((t.noted("Announced for Rust"), t.state()["held"].as_array().unwrap().len()), (1, 1));
        let copy: Value = serde_json::from_str(&t.say(Command::Backup).await.unwrap()).unwrap();
        assert!(copy.get("hidden").is_none());
        t.say(Command::Restore { copy }).await.unwrap();
        assert_eq!(t.state()["hidden"], json!([news, held]));
        assert_eq!(Store::open(&Vault::open(&t.dir, None), &t.dir).unwrap().settings.hidden.len(), 2);
        t.world(|w| w.campaigns[1].linked = true);
        t.run(31 * MINUTE).await;
        t.say(Command::Hide { ids: vec![] }).await.unwrap();
        assert_eq!(t.state()["hidden"], json!([news]));
    }

    #[tokio::test]
    async fn the_statistics_count_time_and_drops() {
        let mut t = Test::new(two_games(), &["Rust", "Tarkov"]).await;
        t.run(60 * MINUTE).await;
        let stats: Value = serde_json::from_str(&t.say(Command::Stats).await.unwrap()).unwrap();
        let day = stats["days"].as_object().unwrap().values().next().unwrap();
        let (rust, tarkov) = (&day["games"]["Rust"], &day["games"]["Tarkov"]);
        assert_eq!((&rust[1], &tarkov[1]), (&json!(2), &json!(1)));
        let minutes = |v: &Value| v[0].as_i64().unwrap() / 60;
        assert!((28..34).contains(&minutes(rust)) && (13..18).contains(&minutes(tarkov)), "{stats}");
        let again = Store::open(&Vault::open(&t.dir, None), &t.dir).unwrap();
        assert!(!again.stats.days.is_empty());
    }

    #[tokio::test]
    async fn the_time_since_the_last_save_is_kept_at_a_stop() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(4 * MINUTE).await;
        let saved = |t: &Test| {
            let stats = Store::open(&Vault::open(&t.dir, None), &t.dir).unwrap().stats;
            stats.days.values().flat_map(|day| day.games.values()).map(|(seconds, _)| seconds).sum::<i64>()
        };
        assert_eq!(saved(&t), 0);
        t.say(Command::Stop).await.unwrap();
        assert!(saved(&t) >= 3 * MINUTE, "{}", saved(&t));
    }

    #[tokio::test]
    async fn the_plan_shows_what_is_mined_when_and_what_will_not_be_done() {
        let mut world = two_games();
        world.campaign("short", "Chess", 1, &[("c1", 20), ("c2", 90)]);
        world.channel("chess_one", "Chess");
        world.event("Party", &["Rust"], 9 * 24, 2);
        let mut t = automatic(world).await;
        t.run(MINUTE).await;
        let plan: Value = serde_json::from_str(&t.say(Command::Plan).await.unwrap()).unwrap();
        let steps: Vec<(&str, i64, usize)> = plan["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let minutes = (s["to"].as_i64().unwrap() - s["from"].as_i64().unwrap()) / 60;
                (s["campaign"].as_str().unwrap(), minutes, s["drops"].as_array().unwrap().len())
            })
            .collect();
        assert_eq!(steps[0], ("short", 19, 1));
        assert!(steps[1..3].contains(&("rust", 30, 2)) && steps[1..3].contains(&("tarkov", 15, 1)), "{steps:?}");
        assert_eq!(steps[3..], [("event-Party", 20, 1), ("event-Party", 20, 1)]);
        let gap = plan["steps"][4]["from"].as_i64().unwrap() - plan["steps"][3]["to"].as_i64().unwrap();
        assert!(gap >= 23 * HOUR, "{gap}");
        assert_eq!(plan["missed"], json!([{"campaign": "short", "drops": ["c2"]}]));
    }

    #[tokio::test]
    async fn the_plan_starts_when_the_pause_ends() {
        let mut world = two_games();
        world.campaign("short", "Chess", 3, &[("c1", 150)]);
        world.channel("chess_one", "Chess");
        let mut t = Test::new(world, &["Chess"]).await;
        t.run(MINUTE).await;
        t.say(Command::Pause { seconds: Some(2 * HOUR) }).await.unwrap();
        let plan: Value = serde_json::from_str(&t.say(Command::Plan).await.unwrap()).unwrap();
        assert_eq!((&plan["steps"], &plan["missed"]), (&json!([]), &json!([{"campaign": "short", "drops": ["c1"]}])));
    }

    #[tokio::test]
    async fn the_bonus_chest_is_opened_while_watching() {
        let mut world = two_games();
        world.chest = "rust_one";
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(12 * MINUTE).await;
        assert_eq!(t.world(|w| w.opened.clone()), ["rust_one"]);
        assert_eq!(t.miner.store.stats.days.values().next().unwrap().points, 50);
        assert_eq!(t.miner.store.activity.len(), 1);
    }

    #[tokio::test]
    async fn every_watched_minute_is_reported_for_channel_points() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(10 * MINUTE).await;
        let signals = t.world(|w| std::mem::take(&mut w.signals));
        assert!((9..=11).contains(&signals.len()), "{}", signals.len());
        let one = &signals[0][0];
        let properties = &one["properties"];
        assert_eq!((&one["event"], &properties["channel"]), (&json!("minute-watched"), &json!("rust_one")));
        assert_eq!((&properties["channel_id"], &properties["broadcast_id"]), (&json!("ch-rust_one"), &json!("1")));
        assert_eq!(
            (&properties["user_id"], &properties["game"], &properties["live"]),
            (&json!("42"), &json!("Rust"), &json!(true))
        );
        assert_eq!(t.world(|w| w.asked("www.twitch.tv")), 1);
        assert_eq!(t.world(|w| w.log.iter().filter(|(what, auth)| *auth && what.contains("spade")).count()), 0);
    }

    #[tokio::test]
    async fn without_the_address_for_the_signal_drops_go_on_and_the_page_is_not_asked_every_minute() {
        let mut world = two_games();
        world.no_page = true;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(12 * MINUTE).await;
        assert!(t.world(|w| w.signals.is_empty() && w.asked("www.twitch.tv") <= 2));
        assert!(t.miner.current.as_ref().unwrap().confirmed.is_some());
    }

    #[tokio::test]
    async fn codes_are_shown_and_never_written_down() {
        let mut world = two_games();
        let odd = "Something Twitch writes in another way";
        world.codes =
            vec!["You received a reward for : Blue Suit! Click here to redeem: ABCD-1234.".into(), odd.into()];
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(MINUTE).await;
        let codes = t.state()["codes"].clone();
        assert_eq!((&codes[0]["name"], &codes[0]["code"]), (&json!("Blue Suit"), &json!("ABCD-1234")));
        assert_eq!(
            (&codes[1]["name"], &codes[1]["code"], codes.as_array().unwrap().len()),
            (&json!(odd), &json!(""), 2)
        );
        for file in ["config/settings.json", "logs/activity.json"] {
            assert!(!std::fs::read_to_string(t.dir.join(file)).unwrap_or_default().contains("ABCD"), "{file}");
        }
        t.say(Command::SignOut).await.unwrap();
        assert_eq!(t.state()["codes"], json!([]));
    }

    #[tokio::test]
    async fn a_code_knows_its_game_and_where_it_is_redeemed() {
        let mut world = two_games();
        let (places, site) = (vec!["Rust".into()], "https://rust.example/redeem");
        world.events =
            vec![Event { name: "Pets".into(), places, ends: START + DAY, times: 1, site, ..Event::default() }];
        world.codes = ["Ball Pets", "pets", "Old thing"]
            .map(|name| format!("You received a reward for : {name}! Click here to redeem: ABCD-1234."))
            .into();
        let mut t = Test::new(world, &["Rust"]).await;
        let known = |t: &Test| {
            let of = |c: &Value| (c["game"].as_str().unwrap().to_owned(), c["link"].as_str().unwrap().to_owned());
            t.state()["codes"].as_array().unwrap().iter().map(of).collect::<Vec<_>>()
        };
        let (pets, none) = (("Rust".to_owned(), site.to_owned()), (String::new(), String::new()));
        let wanted = vec![pets.clone(), pets.clone(), none];
        t.run(MINUTE).await;
        assert_eq!(known(&t), wanted);
        t.world(|w| w.hidden = true);
        t.run(2 * HOUR).await;
        assert!(!t.miner.public.iter().any(|c| c.event));
        assert_eq!(known(&t), wanted);
        let mut world = two_games();
        (world.codes, world.hidden) = (t.world(|w| w.codes.clone()), true);
        world.code_link = "https://shop.example/r?c=ABCD-1234";
        let mut t = Test::open(world, &["Rust"], t.dir.clone()).await;
        t.run(MINUTE).await;
        let own = "https://shop.example/r?c=ABCD-1234".to_owned();
        assert_eq!(known(&t), [("Rust".into(), own.clone()), ("Rust".into(), own.clone()), (String::new(), own)]);
        for file in ["config/settings.json", "logs/activity.json", "logs/stats.json"] {
            let text = std::fs::read_to_string(t.dir.join(file)).unwrap_or_default();
            assert!(!text.contains("ABCD") && !text.contains("shop.example"), "{file}");
        }
        let copy: Value = serde_json::from_str(&t.say(Command::Backup).await.unwrap()).unwrap();
        assert!(!copy.to_string().contains("rust.example"));
    }

    #[tokio::test]
    async fn codes_with_the_same_name_keep_their_own_game() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        let time = |at: i64| jiff::Timestamp::from_second(at).unwrap().to_string();
        let event = |game: &str, at: i64| {
            let pack = json!({"id": "r", "name": "Starter Pack"});
            let group = json!({"id": game, "rewardIds": ["r"], "requirement": {}});
            let all = json!({"campaigns": [{"id": game, "name": game, "startAt": time(at), "endAt": time(at + 100),
                "game": {"id": game, "name": game, "slug": game}, "externalUrl": format!("https://{game}.example/"),
                "rewards": [pack], "groups": [group]}]});
            crate::event::parse_events(all.to_string().as_bytes(), b"").unwrap()
        };
        let code = |at: i64| Voucher { at, name: "Starter Pack".into(), ..Voucher::default() };
        let mut games = |public: Vec<Campaign>| {
            (t.miner.public, t.miner.codes) = (public, vec![code(1050), code(150)]);
            t.miner.place_codes();
            t.miner.codes.iter().map(|c| c.game.clone()).collect::<Vec<_>>()
        };
        assert_eq!(games(event("alpha", 100)), ["alpha", "alpha"]);
        assert_eq!(games([event("alpha", 100), event("beta", 1000)].concat()), ["beta", "alpha"]);
        assert_eq!(games(event("beta", 1000)), ["beta", "alpha"]);
        assert_eq!(games(Vec::new()), ["beta", "alpha"]);
    }

    #[tokio::test]
    async fn a_restore_does_not_touch_what_is_known_about_the_codes() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        let place = |name: &str| (name.to_owned(), format!("https://{name}.example/"));
        t.miner.store.settings.redeem.insert("Pets".into(), place("rust"));
        let mut copy: Value = serde_json::from_str(&t.say(Command::Backup).await.unwrap()).unwrap();
        copy["redeem"] = json!({"Pets": place("other")});
        t.say(Command::Restore { copy }).await.unwrap();
        assert_eq!(t.miner.store.settings.redeem["Pets"], place("rust"));
    }

    #[tokio::test]
    async fn it_says_once_that_the_events_could_not_be_read_for_a_day() {
        let mut world = two_games();
        let places = vec!["Rust".into()];
        world.events = vec![Event { name: "Pets".into(), places, ends: START + 9 * DAY, times: 1, ..Event::default() }];
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(MINUTE).await;
        t.world(|w| w.torn = true);
        let said = |t: &Test| t.miner.store.activity.iter().filter(|e| e.text == EVENTS_SILENT).count();
        t.run(20 * HOUR).await;
        assert_eq!((said(&t), t.miner.public.iter().filter(|c| c.event).count()), (0, 1));
        t.run(10 * HOUR).await;
        assert_eq!((said(&t), t.miner.public.iter().filter(|c| c.event).count()), (1, 1));
    }

    #[tokio::test]
    async fn a_backup_holds_the_wishes_and_no_login() {
        let mut t = Test::new(two_games(), &["Tarkov"]).await;
        t.say(wish(Wishes::Never, "Rust", true)).await.unwrap();
        t.say(letters("https://user:pw@ntfy.sh/my-secret-topic")).await.unwrap();
        t.run(20 * MINUTE).await;
        let copy: Value = serde_json::from_str(&t.say(Command::Backup).await.unwrap()).unwrap();
        for gone in ["login", "claimed", "pick", "paused", "told", "letters"] {
            assert!(copy.get(gone).is_none(), "{gone}");
        }
        assert!(!copy.to_string().contains(TOKEN) && !copy.to_string().contains("secret"));
        let mut t = Test::new(two_games(), &[]).await;
        t.say(Command::Restore { copy: copy.clone() }).await.unwrap();
        let s = t.state();
        assert_eq!(
            (&s["games"], &s["never"], &s["mode"]),
            (&json!(["Tarkov"]), &json!(["Rust"]), &json!("priority_list"))
        );
        assert_eq!((&s["notify"], t.miner.store.settings.login.as_deref()), (&Value::Null, Some("someone")));
        for wrong in [
            json!({}),
            json!([1]),
            json!({"games": 5}),
            json!({"rest": {"from": 0, "to": 9000, "days": [1], "zone": "UTC"}}),
        ] {
            assert!(t.say(Command::Restore { copy: wrong.clone() }).await.is_err(), "{wrong}");
        }
        assert_eq!(t.state()["games"], json!(["Tarkov"]));
        let mut evil = copy;
        (evil["login"], evil["claimed"]) = (json!("other"), json!({"x": 5}));
        t.say(Command::Restore { copy: evil }).await.unwrap();
        assert_eq!(t.miner.store.settings.login.as_deref(), Some("someone"));
        assert!(t.miner.store.settings.claimed.is_empty());
    }

    #[tokio::test]
    async fn a_restore_keeps_the_address_for_messages_and_takes_none_from_the_file() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        let mut copy: Value = serde_json::from_str(&t.say(Command::Backup).await.unwrap()).unwrap();
        copy["games"] = json!(["Tarkov"]);
        copy["letters"] = json!({"address": "https://ntfy.sh/theirs", "about": ["claimed"], "lang": "en"});
        t.say(Command::Restore { copy: copy.clone() }).await.unwrap();
        assert_eq!((t.state()["games"].clone(), t.miner.store.settings.letters.clone()), (json!(["Tarkov"]), None));
        t.say(letters("https://ntfy.sh/mine")).await.unwrap();
        t.miner.store.settings.mail.push_back(("waits".into(), String::new()));
        copy["games"] = json!(["Rust", "Tarkov"]);
        t.say(Command::Restore { copy }).await.unwrap();
        let kept = t.miner.store.settings.letters.clone().unwrap();
        assert_eq!((kept.address.as_str(), kept.about.len(), kept.lang.as_str()), ("https://ntfy.sh/mine", 4, "de"));
        assert_eq!((t.state()["games"].clone(), t.miner.store.settings.mail.len()), (json!(["Rust", "Tarkov"]), 1));
        let saved = std::fs::read_to_string(t.dir.join("config/settings.json")).unwrap();
        assert!(saved.contains("ntfy.sh/mine") && !saved.contains("theirs"));
    }

    #[tokio::test]
    async fn lists_that_are_too_long_are_refused_or_cut_by_every_command() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(MINUTE).await;
        let rest = |days: Vec<i8>| Rest { from: 0, to: 60, days, zone: "UTC".into() };
        assert!(t.say(Command::Rest { rest: Some(rest(vec![7; 300_000])) }).await.is_err());
        t.say(Command::Rest { rest: Some(rest(vec![7, 7, 1])) }).await.unwrap();
        assert_eq!(t.state()["rest"]["days"], json!([1, 7]));
        let about = [About::Link, About::Claimed].repeat(1000);
        t.say(Command::Notify { address: Some("https://ntfy.sh/t".into()), about, lang: "x".repeat(100_000) })
            .await
            .unwrap();
        let saved = t.miner.store.settings.letters.clone().unwrap();
        assert_eq!((saved.about, saved.lang.as_str()), (vec![About::Claimed, About::Link], ""));
        let long = |n: usize| Command::Notify {
            address: Some(format!("https://ntfy.sh/{}", "p".repeat(n - 16))),
            about: vec![],
            lang: "en".into(),
        };
        assert_eq!(t.say(long(900_000)).await.unwrap_err(), "This is not a web address");
        assert_eq!(t.say(long(2001)).await.unwrap_err(), "This is not a web address");
        assert_eq!(t.miner.store.settings.letters.as_ref().unwrap().address, "https://ntfy.sh/t");
        t.say(long(2000)).await.unwrap();
        assert_eq!(t.miner.store.settings.letters.as_ref().unwrap().address.len(), 2000);
        let mut copy: Value = serde_json::from_str(&t.say(Command::Backup).await.unwrap()).unwrap();
        copy["rest"]["days"] = json!(vec![7; 300_000]);
        assert!(t.say(Command::Restore { copy: copy.clone() }).await.is_err());
        copy["rest"]["days"] = json!([3, 3]);
        copy["skip"] =
            (0..20_000).map(|n| (format!("c{n}"), json!(i64::MAX))).collect::<serde_json::Map<_, _>>().into();
        t.say(Command::Restore { copy }).await.unwrap();
        assert_eq!((t.miner.store.settings.skip.len(), &t.state()["rest"]["days"]), (500, &json!([3])));
        t.miner.store.settings.skip = (0..500).map(|n| (format!("c{n}"), START + n)).collect();
        t.say(Command::Skip { id: "rust".into(), on: true }).await.unwrap();
        let skip = &t.miner.store.settings.skip;
        assert_eq!((skip.len(), skip.contains_key("rust"), skip.contains_key("c0")), (500, true, false));
        assert!(std::fs::metadata(t.dir.join("config/settings.json")).unwrap().len() < 30_000);
    }

    #[tokio::test]
    async fn an_event_goes_on_where_one_of_its_categories_is_streamed() {
        let mut world = party(1);
        world.channel("cards_one", "Cards");
        let mut t = automatic(world).await;
        t.run(2 * MINUTE).await;
        assert_eq!(t.watching(), "cards_one");
        t.world(|w| w.live("cards_one").game = "Chat".into());
        t.run(6 * MINUTE).await;
        assert_eq!((t.watching().as_str(), &t.state()["channels"][0]["game"]), ("cards_one", &json!("Chat")));
        t.world(|w| w.live("cards_one").game = "Chess".into());
        t.run(6 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("cards_one changed the game")), ("chat_one", 1));
        t.world(|w| w.live("cards_one").game = "Cards".into());
        t.say(Command::Switch { campaign: "event-Party".into(), channel: "cards_one".into() }).await.unwrap();
        t.run(30 * MINUTE).await;
        assert_eq!((t.noted("Claimed Ball Party"), t.state()["current"].is_null()), (1, true));
    }

    #[tokio::test]
    async fn an_event_that_counts_along_is_noticed_and_claimed() {
        let mut world = two_games();
        world.event("Party", &["Rust"], 9 * 24, 1);
        let mut t = Test::new(world, &["Rust", "Party"]).await;
        t.run(25 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Twitch also counted Party")), ("rust_one", 1));
        assert_eq!((t.noted("Claimed Drop r1"), t.noted("Claimed Ball Party")), (1, 1));
    }

    #[tokio::test]
    async fn trouble_with_events_disturbs_nothing_else() {
        let mut world = two_games();
        world.event("Party", &["Tarkov"], 24, 1);
        world.events_status = 500;
        let mut t = automatic(world).await;
        t.run(90 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop"), t.noted("Party"), t.noted("problem")), (3, 0, 0));
    }

    #[tokio::test]
    async fn an_event_goes_on_when_twitch_stumbles_over_it() {
        let mut t = automatic(party(1)).await;
        t.world(|w| w.events[0].minutes = 1);
        t.run(5 * MINUTE).await;
        t.world(|w| w.events_status = 500);
        t.miner.look.due = t.now;
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "chat_one");
        t.world(|w| w.events_status = 200);
        t.run(15 * MINUTE).await;
        assert_eq!(t.noted("Claimed Ball Party"), 1);
    }

    #[tokio::test]
    async fn an_evolution_is_mined_once_the_earlier_badge_is_worn() {
        let mut world = party(1);
        world.events[0].after = "charmander";
        let mut t = automatic(world).await;
        t.run(40 * MINUTE).await;
        let drop = party_drop(&mut t).await;
        assert_eq!((&drop["wear"], &drop["worn"]), (&json!("charmander"), &json!(false)));
        assert_eq!(
            (t.watching().as_str(), t.idle().as_str()),
            ("nobody", "Wear charmander in chat to earn Ball Party")
        );
        t.world(|w| w.worn = "charmander");
        t.run(35 * MINUTE).await;
        let drop = party_drop(&mut t).await;
        assert_eq!((&drop["wear"], &drop["worn"]), (&json!("charmander"), &json!(true)));
        t.run(25 * MINUTE).await;
        assert_eq!(t.noted("Claimed Ball Party"), 1);
    }

    #[tokio::test]
    async fn whatever_twitch_says_after_a_day_the_next_one_comes_in_time() {
        for form in ["", "zeroed", "bare", "gone", "given"] {
            let mut t = automatic(party(3)).await;
            t.world(|w| w.form = form);
            t.run(30 * MINUTE).await;
            assert_eq!(t.idle(), "Party is done for today", "{form}");
            t.run(2 * DAY + 2 * HOUR).await;
            let told = (t.noted("Day 1 of 3 done: Ball Party (Party)"), t.noted("Day 2 of 3 done"));
            assert_eq!((told, t.noted("Claimed Ball Party (Party)")), ((1, 1), 1), "{form}");
            assert_eq!((t.world(|w| w.events[0].grants), t.noted("did not")), (3, 0), "{form}");
        }
    }

    #[tokio::test]
    async fn a_ball_that_twitch_hands_out_itself_is_noted_once() {
        let mut t = automatic(party(1)).await;
        t.world(|w| w.form = "given");
        t.run(2 * HOUR).await;
        assert_eq!((t.noted("Claimed Ball Party (Party)"), t.watching().as_str()), (1, "nobody"));
        assert_eq!(t.world(|w| w.asked("ClaimDropRewards")), 0);
    }

    #[tokio::test]
    async fn an_event_picked_by_hand_is_finished_over_its_days() {
        let mut world = party(3);
        world.campaign("rust", "Rust", 9 * 24, &[("r1", 100 * 60)]);
        world.channel("rust_one", "Rust");
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.say(Command::Mine { campaign: "event-Party".into() }).await.unwrap();
        t.run(40 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.world(|w| w.events[0].grants)), ("rust_one", 1));
        t.run(2 * DAY + 2 * HOUR).await;
        assert_eq!((t.world(|w| w.events[0].grants), t.miner.store.settings.pick.clone()), (3, None));
        assert_eq!(t.watching(), "rust_one");
    }

    #[tokio::test]
    async fn a_ball_that_needs_a_subscription_is_left_out_until_you_have_it() {
        let mut world = party(2);
        world.events[0].sub = true;
        let mut t = automatic(world).await;
        t.run(2 * MINUTE).await;
        t.miner.store.settings.pick = Some("event-Party".into());
        t.run(3 * HOUR).await;
        assert_eq!((t.watching().as_str(), t.noted("No progress"), t.noted("did not count")), ("nobody", 0, 0));
        assert_eq!(party_drop(&mut t).await["sub"], true);
        assert_eq!(planned(&mut t).await.0, Vec::<String>::new());
        t.world(|w| w.events[0].held = 1);
        t.run(DAY + 2 * HOUR).await;
        assert_eq!((t.world(|w| w.events[0].grants), t.noted("Claimed Ball Party")), (2, 1));
        assert_eq!((t.watching().as_str(), t.noted("No progress")), ("nobody", 0));
    }

    async fn one_ball_of_three(form: &'static str) {
        let mut world = party(2);
        (world.events[0].sub, world.events[0].balls, world.events[0].held) = (true, 3, 1);
        world.form = form;
        let mut t = automatic(world).await;
        t.run(5 * MINUTE).await;
        assert_eq!(planned(&mut t).await.0, ["group-Party", "group-Party"]);
        for balls in 1..3 {
            t.world(|w| w.events[0].held = 1);
            t.run(DAY + 2 * HOUR).await;
            let done = (t.world(|w| w.events[0].grants), t.noted("Claimed Ball Party"), t.noted("No progress"));
            assert_eq!((done, t.watching().as_str()), ((2 * balls, balls as usize, 0), "nobody"));
            assert_eq!(planned(&mut t).await.0, Vec::<String>::new());
        }
    }

    #[tokio::test]
    async fn only_as_many_balls_are_opened_as_you_have() {
        one_ball_of_three("").await;
    }

    #[tokio::test]
    async fn a_second_ball_waits_for_its_subscription_when_twitch_hands_out_itself() {
        one_ball_of_three("given").await;
    }

    #[tokio::test]
    async fn a_second_ball_waits_for_its_subscription_when_the_first_is_gone() {
        one_ball_of_three("gone").await;
    }

    #[tokio::test]
    async fn a_second_ball_waits_for_its_subscription_when_the_minutes_are_zeroed() {
        one_ball_of_three("zeroed").await;
    }

    #[tokio::test]
    async fn a_second_ball_waits_for_its_subscription_when_no_time_is_told() {
        one_ball_of_three("bare").await;
    }

    #[tokio::test]
    async fn a_ball_is_found_behind_hundreds_of_other_rewards() {
        let mut world = party(1);
        (world.events[0].sub, world.events[0].held, world.earned) = (true, 1, 250);
        let mut t = automatic(world).await;
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.world(|w| w.asked("Balls"))), ("chat_one", 3));
    }

    #[tokio::test]
    async fn no_answer_about_balls_changes_nothing() {
        let mut world = party(2);
        (world.events[0].sub, world.events[0].held) = (true, 1);
        world.event("Free", &["Talk"], 9 * 24, 2);
        world.channel("talk_one", "Talk");
        world.balls_status = 500;
        let mut t = automatic(world).await;
        t.run(HOUR).await;
        assert_eq!(t.world(|w| (w.events[0].grants, w.events[1].grants)), (0, 1));
        t.world(|w| w.balls_status = 200);
        t.run(HOUR).await;
        assert_eq!(t.world(|w| w.events[0].grants), 1);
        t.world(|w| w.balls_status = 500);
        t.run(DAY + 2 * HOUR).await;
        assert_eq!((t.world(|w| (w.events[0].grants, w.events[1].grants)), t.noted("No progress")), ((2, 2), 0));
    }

    #[tokio::test]
    async fn twitch_is_asked_for_balls_only_while_an_event_has_one_from_a_subscription() {
        let mut t = automatic(party(3)).await;
        t.run(2 * HOUR).await;
        assert_eq!((t.world(|w| w.asked("Balls")), t.world(|w| w.asked("Events")) > 0), (0, true));
    }

    #[tokio::test]
    async fn nothing_is_decided_while_twitch_does_not_answer_for_events() {
        let mut t = automatic(party(3)).await;
        t.run(DAY).await;
        t.world(|w| w.events_status = 500);
        t.run(40 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.world(|w| w.events[0].full)), ("chat_one", true));
        t.world(|w| {
            w.campaign("rust", "Rust", 48, &[("r1", 600)]);
            w.channel("rust_one", "Rust");
        });
        t.miner.lists.due = t.now;
        t.run(2 * HOUR).await;
        assert_eq!((t.watching().as_str(), t.noted("did not count"), t.noted("No progress")), ("rust_one", 0, 0));
        t.world(|w| w.events_status = 200);
        t.run(10 * MINUTE).await;
        assert_eq!(t.noted("Day 2 of 3 done"), 1);
    }

    #[tokio::test]
    async fn an_event_without_categories_waits_for_nobody() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 15)]);
        world.channel("rust_one", "Rust");
        world.event("Party", &[], 9 * 24, 1);
        let mut t = automatic(world).await;
        t.run(40 * MINUTE).await;
        assert_eq!(t.idle(), "Nothing left to earn for your games right now");
        assert_eq!(t.state()["queue"], json!([]));
    }

    async fn two_balls(hours: i64, minutes: u32) -> Test {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", hours, &[("r1", minutes)]);
        world.channel("rust_one", "Rust");
        world.event("Party", &["Chat"], 5 * 24, 2).balls = 2;
        world.channel("chat_one", "Chat");
        automatic(world).await
    }

    #[tokio::test]
    async fn the_next_ball_starts_right_after_the_last() {
        let mut t = two_balls(1, 15).await;
        while t.noted("Claimed Ball Party") == 0 {
            t.run(MINUTE).await;
        }
        t.run(3 * MINUTE).await;
        assert_eq!(t.watching(), "chat_one");
        t.run(3 * DAY).await;
        assert_eq!((t.world(|w| w.events[0].grants), t.noted("Claimed Ball Party")), (4, 2));
    }

    async fn planned(t: &mut Test) -> (Vec<String>, Value) {
        let plan: Value = serde_json::from_str(&t.say(Command::Plan).await.unwrap()).unwrap();
        let steps = plan["steps"].as_array().unwrap();
        let drops = steps.iter().flat_map(|s| s["drops"].as_array().unwrap());
        (drops.map(|d| d.as_str().unwrap().to_owned()).collect(), plan)
    }

    const MODES: [Mode; 3] = [Mode::EndingSoonest, Mode::LowAvailability, Mode::PriorityList];

    #[tokio::test]
    async fn the_plan_knows_what_opens_during_a_long_drop() {
        for mode in MODES {
            let mut world = World::new(START);
            world.campaign("big", "Rust", 48, &[("b1", 240)]);
            world.campaign("soon", "Tarkov", 3, &[("s1", 60)]).starts = START + HOUR;
            world.channel("rust_one", "Rust");
            world.channel("tarkov_one", "Tarkov");
            let mut t = in_mode(world, mode).await;
            t.miner.store.settings.games = vec!["Tarkov".into(), "Rust".into()];
            t.run(2 * MINUTE).await;
            let (drops, plan) = planned(&mut t).await;
            assert_eq!((drops, &plan["missed"]), (vec!["s1".into(), "b1".into()], &json!([])));
            let total: i64 = plan["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["to"].as_i64().unwrap() - s["from"].as_i64().unwrap())
                .sum();
            assert!((total / MINUTE - 298).abs() < 4, "{total}");
            t.run(6 * HOUR).await;
            assert_eq!((t.noted("Claimed Drop s1"), t.noted("Claimed Drop b1")), (1, 1));
        }
    }

    #[tokio::test]
    async fn what_cannot_be_finished_before_the_schedule_pauses_is_not_started() {
        for by_hand in [false, true] {
            let mut world = World::new(START);
            world.campaign("a", "Rust", 0, &[("a1", 120)]).ends = START + 150 * MINUTE;
            world.campaign("b", "Tarkov", 0, &[("b1", 60)]).ends = START + 600 * MINUTE;
            world.channel("rust_one", "Rust");
            world.channel("tarkov_one", "Tarkov");
            let mut t = in_mode(world, Mode::EndingSoonest).await;
            let rest = Rest { from: 9 * 60 + 5, to: 17 * 60 + 5, days: (1..8).collect(), zone: "UTC".into() };
            t.say(Command::Rest { rest: Some(rest) }).await.unwrap();
            t.run(2 * MINUTE).await;
            if by_hand {
                t.say(Command::Mine { campaign: "a".into() }).await.unwrap();
                t.run(50 * MINUTE).await;
                assert_eq!(t.watching(), "rust_one");
                continue;
            }
            let (drops, plan) = planned(&mut t).await;
            assert_eq!((drops, &plan["missed"]), (vec!["b1".into()], &json!([{"campaign": "a", "drops": ["a1"]}])));
            assert_eq!(t.watching(), "tarkov_one");
            t.run(62 * MINUTE).await;
            assert_eq!(t.noted("Claimed Drop b1"), 1);
        }
    }

    #[tokio::test]
    async fn the_plan_puts_a_campaign_nobody_streams_behind_the_others() {
        let mut world = World::new(START);
        world.campaign("cup", "Rust", 10, &[("s1", 240)]).allowed = vec!["cup_channel".into()];
        world.campaign("big", "Rust", 48, &[("b1", 60)]);
        world.channel("rust_one", "Rust").credits = Some("big".into());
        let mut t = in_mode(world, Mode::EndingSoonest).await;
        t.run(5 * MINUTE).await;
        assert_eq!((t.watching().as_str(), planned(&mut t).await.0), ("rust_one", vec!["b1".into(), "s1".into()]));
    }

    #[tokio::test]
    async fn pauses_that_touch_are_one_pause() {
        let sunday = "2027-01-17T00:00:00Z".parse::<jiff::Timestamp>().unwrap().as_second();
        for (days, opens) in [(vec![5, 6], Some(sunday)), ((1..8).collect(), None)] {
            let mut world = World::new(START);
            world.campaign("rust", "Rust", 24 * 30, &[("r1", 15)]);
            world.channel("rust_one", "Rust");
            let mut t = automatic(world).await;
            t.run(2 * MINUTE).await;
            t.say(Command::Rest { rest: Some(Rest { from: 0, to: 0, days, zone: "UTC".into() }) }).await.unwrap();
            let plan = planned(&mut t).await.1;
            assert_eq!(plan["steps"][0]["from"].as_i64(), opens);
            if opens.is_some() {
                assert_eq!(t.state()["resting"].as_i64(), opens);
            }
        }
    }

    #[tokio::test]
    async fn going_on_by_hand_holds_until_the_pause_is_over() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 100, &[("r1", 3000)]);
        world.channel("rust_one", "Rust");
        let mut t = automatic(world).await;
        let rest = Rest { from: 7 * 60, to: 12 * 60, days: (1..8).collect(), zone: "UTC".into() };
        t.say(Command::Rest { rest: Some(rest) }).await.unwrap();
        t.run(2 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        t.say(Command::Resume).await.unwrap();
        t.say(Command::Resume).await.unwrap();
        t.run(2 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        for command in [Command::Resume, Command::Mine { campaign: "rust".into() }] {
            t.say(Command::Pause { seconds: None }).await.unwrap();
            t.run(2 * MINUTE).await;
            t.say(command).await.unwrap();
            t.run(2 * MINUTE).await;
            assert_eq!(t.watching(), "rust_one");
        }
    }

    #[tokio::test]
    async fn a_favorite_that_does_not_count_is_left_alone_for_an_hour() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 2, &[("r1", 60)]);
        world.channel("rust_one", "Rust");
        world.channel("friend", "Rust").credits = Some("nothing".into());
        let mut t = Test::new(world, &["Rust"]).await;
        t.say(wish(Wishes::Streamers, "friend", true)).await.unwrap();
        t.run(80 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r1"), t.noted("No progress on friend")), (1, 1));
    }

    #[tokio::test]
    async fn a_campaign_that_is_in_the_list_twice_breaks_nothing() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 60)]);
        world.campaign("rust", "Rust", 48, &[("r1", 60)]);
        world.channel("rust_one", "Rust");
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(2 * MINUTE).await;
        assert_eq!(planned(&mut t).await.0, ["r1"]);
    }

    #[tokio::test]
    async fn the_plan_shows_one_ball_after_another() {
        let mut t = two_balls(1, 15).await;
        t.run(5 * MINUTE).await;
        let plan: Value = serde_json::from_str(&t.say(Command::Plan).await.unwrap()).unwrap();
        let steps = plan["steps"].as_array().unwrap();
        let balls: Vec<&Value> = steps.iter().flat_map(|s| s["drops"].as_array().unwrap()).collect();
        let balls: Vec<&str> = balls.iter().filter_map(|d| d.as_str()).filter(|d| d.starts_with("group")).collect();
        let (a, b) = ("group-Party", "group-Party-1");
        assert_eq!((balls, &plan["missed"]), (vec![a, a, b, b], &json!([])));
    }

    #[tokio::test]
    async fn several_balls_need_their_days_one_after_another() {
        let mut t = two_balls(3 * 24 + 18, 3 * 24 * 60).await;
        t.run(5 * DAY).await;
        assert_eq!((t.world(|w| w.claimed.contains("r1")), t.world(|w| w.events[0].grants)), (true, 4));
    }

    #[tokio::test]
    async fn a_full_ball_is_claimed_after_its_event_left_the_list() {
        let mut world = party(1);
        (world.events[0].ends, world.refuses_claims) = (START + 25 * MINUTE, true);
        let mut t = automatic(world).await;
        t.run(26 * MINUTE).await;
        assert!(t.world(|w| w.events[0].full));
        t.world(|w| (w.hidden, w.refuses_claims) = (true, false));
        t.miner.lists.due = t.now;
        t.run(5 * HOUR).await;
        assert_eq!(t.noted("Claimed Ball Party"), 1);
        t.run(HOUR).await;
        let asked = t.world(|w| w.asked("Events"));
        t.run(5 * HOUR).await;
        assert_eq!(t.world(|w| w.asked("Events")), asked);
    }

    #[tokio::test]
    async fn an_event_that_is_new_in_the_list_starts_at_once() {
        let mut world = party(1);
        world.hidden = true;
        let mut t = automatic(world).await;
        t.run(6 * MINUTE).await;
        t.world(|w| w.hidden = false);
        t.miner.lists.due = t.now;
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "chat_one");
    }

    #[tokio::test]
    async fn an_event_that_names_itself_is_told_with_its_drop() {
        let mut world = two_games();
        world.event("Party", &["Rust"], 9 * 24, 1);
        let mut t = Test::new(world, &["Rust", "Party"]).await;
        t.run(25 * MINUTE).await;
        assert_eq!(t.noted("Twitch also counted Party: Ball Party"), 1);
        let mut t = automatic(party(1)).await;
        t.world(|w| w.counts = false);
        t.run(40 * MINUTE).await;
        assert_eq!(t.noted("Twitch did not count Party (Ball Party), trying again in an hour"), 1);
    }

    #[tokio::test]
    async fn an_announced_campaign_is_mined_from_its_start() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 15)]).starts = START + 2 * HOUR;
        world.channel("rust_one", "Rust");
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(HOUR).await;
        assert_eq!(
            (t.watching().as_str(), t.idle().as_str()),
            ("nobody", "Nothing is running for your games right now")
        );
        let all: Value = serde_json::from_str(&t.say(Command::Catalog).await.unwrap()).unwrap();
        assert_eq!(all[0]["starts"], json!(START + 2 * HOUR));
        t.run(90 * MINUTE).await;
        assert_eq!(t.noted("Claimed Drop r1"), 1);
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
        assert!(crate::account::load(&Vault::open(&t.dir, None), &t.dir).unwrap().is_none());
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
        t.say(Command::Pause { seconds: None }).await.unwrap();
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
        let file = t.dir.join("config/settings.json");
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
    async fn a_pause_with_an_end_ends_by_itself() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.say(Command::Pause { seconds: Some(2 * HOUR) }).await.unwrap();
        let ends = t.now + 2 * HOUR;
        assert_eq!((&t.state()["paused"], &t.state()["pause_ends"]), (&json!(true), &json!(ends)));
        let mut t = Test::open(two_games(), &["Rust"], t.dir.clone()).await;
        t.now = ends - 10 * MINUTE;
        t.run(9 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Resumed")), ("nobody", 0));
        t.run(3 * MINUTE).await;
        let s = t.state();
        assert_eq!((t.watching().as_str(), t.noted("Resumed")), ("rust_one", 1));
        assert_eq!((&s["paused"], &s["pause_ends"]), (&json!(false), &Value::Null));
    }

    #[tokio::test]
    async fn a_pause_without_an_end_or_ended_by_hand_stays_as_it_is() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.say(Command::Pause { seconds: Some(HOUR) }).await.unwrap();
        t.say(Command::Pause { seconds: None }).await.unwrap();
        t.run(3 * HOUR).await;
        assert_eq!((t.watching().as_str(), &t.state()["pause_ends"]), ("nobody", &Value::Null));
        t.say(Command::Pause { seconds: Some(HOUR) }).await.unwrap();
        t.say(Command::Resume).await.unwrap();
        t.run(2 * HOUR).await;
        assert_eq!(t.noted("Resumed"), 1);
        for (seconds, long) in [(-5, MINUTE), (i64::MAX, LONGEST_BREAK)] {
            t.say(Command::Pause { seconds: Some(seconds) }).await.unwrap();
            assert_eq!(t.state()["pause_ends"], json!(t.now + long));
        }
        let old: Command = serde_json::from_value(json!({"do": "pause"})).unwrap();
        assert!(matches!(old, Command::Pause { seconds: None }));
    }

    #[tokio::test]
    async fn a_pause_that_ends_inside_the_schedule_leaves_it_to_the_schedule() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        let minute = START.rem_euclid(DAY) / 60;
        let rest = Rest { from: minute, to: (minute + 240) % 1440, days: (1..=7).collect(), zone: "UTC".into() };
        t.say(Command::Pause { seconds: Some(HOUR) }).await.unwrap();
        let all = t.now - START.rem_euclid(60) + 240 * MINUTE;
        t.say(Command::Rest { rest: Some(rest) }).await.unwrap();
        assert_eq!(t.state()["pause_ends"], json!(all));
        t.run(3 * HOUR).await;
        assert_eq!((t.watching().as_str(), t.state()["resting"].is_null()), ("nobody", false));
        t.run(HOUR + 10 * MINUTE).await;
        assert_ne!(t.watching(), "nobody");
    }

    #[tokio::test]
    async fn paused_asks_for_no_stream() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.say(Command::Pause { seconds: None }).await.unwrap();
        t.run(2 * HOUR).await;
        assert_eq!(t.world(|w| w.asked("usher") + w.asked("video") + w.asked("PlaybackAccessToken")), 0);
        assert!(t.state()["paused"].as_bool().unwrap());
        t.say(Command::Resume).await.unwrap();
        t.run(MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.say(Command::Pause { seconds: None }).await.unwrap();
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
            w.asked("twitch-alerts")
        });
        t.run(50 * MINUTE).await;
        assert!(t.miner.all.len() == 2 && t.state()["problem"].as_str().unwrap().contains("campaign list"));
        assert!(t.world(|w| w.asked("twitch-alerts")) - before <= 5);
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
        assert!(crate::account::load(&Vault::open(&t.dir, None), &t.dir).unwrap().is_none());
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
        assert_eq!(Store::open(&Vault::open(&t.dir, None), &t.dir).unwrap().settings.mode, Mode::PriorityList);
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
        assert_eq!(t.world(|w| w.asked("twitch-alerts.com")), 3);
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
        assert!(Store::open(&Vault::open(&t.dir, None), &t.dir).unwrap().settings.claimed.is_empty());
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
        let activity = std::fs::read_to_string(t.dir.join("logs/activity.json")).unwrap();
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

    #[test]
    fn the_longest_time_that_fits_is_found_without_a_list_of_all_minutes() {
        for below in 0..40u32 {
            for most in 0..45u32 {
                let all: Vec<u32> = (1..below).collect();
                assert_eq!(longest(below, |m| m <= most), all.partition_point(|m| *m <= most) as u32);
            }
        }
        assert_eq!(longest(u32::MAX, |m| m <= 4_000_000_000), 4_000_000_000);
        assert_eq!((longest(u32::MAX, |_| true), longest(u32::MAX, |_| false)), (u32::MAX - 1, 0));
    }

    fn made_up(world: &mut World, count: usize, channel: &str) {
        for n in 0..count {
            let ghost = world.campaign(&format!("ghost{n}"), "Chess", 47, &[(&format!("g{n}"), 5)]);
            (ghost.made_up, ghost.badges, ghost.allowed) = (true, true, vec![channel.into()]);
        }
        world.channel(channel, "Chess");
    }

    #[tokio::test]
    async fn many_campaigns_that_twitch_does_not_know_cannot_hold_one_channel() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 15)]);
        world.channel("rust_one", "Rust");
        made_up(&mut world, 60, "elsewhere");
        let mut t = automatic(world).await;
        t.run(6 * HOUR).await;
        assert!(t.world(|w| w.claimed.contains("r1")));
        assert!((1..=7).contains(&t.noted("Watching elsewhere")), "{}", t.noted("Watching elsewhere"));
        assert_eq!(t.noted("Watching elsewhere"), t.noted("No progress on elsewhere"));
    }

    #[tokio::test]
    async fn a_campaign_with_one_channel_comes_back_after_its_pause_when_twitch_had_a_hiccup() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 30)]);
        world.channel("rust_one", "Rust");
        world.counts = false;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(13 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("trying again in an hour")), ("nobody", 1));
        assert!(t.idle().contains("did not count"));
        t.world(|w| w.counts = true);
        t.run(45 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        t.run(20 * MINUTE).await;
        assert_eq!(t.watching(), "rust_one");
        t.run(30 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("r1")));
        assert_eq!((t.noted("No progress"), t.noted("did not count")), (1, 1));
    }

    #[tokio::test]
    async fn a_campaign_chosen_by_hand_is_tried_again_at_once_on_the_channel_that_did_not_count() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 30)]);
        world.channel("rust_one", "Rust");
        world.counts = false;
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(13 * MINUTE).await;
        assert_eq!(t.watching(), "nobody");
        t.world(|w| w.counts = true);
        t.say(Command::Mine { campaign: "rust".into() }).await.unwrap();
        assert_eq!(t.watching(), "rust_one");
    }

    fn wide(world: &mut World, count: usize, names: usize) {
        for n in 0..count {
            let one = world.campaign(&format!("wide{n}"), &format!("Game{n}"), 40, &[(&format!("w{n}"), 5)]);
            (one.made_up, one.badges) = (true, true);
            one.allowed = (0..names).map(|m| format!("nobody{n}_{m}")).collect();
        }
    }

    fn questions(t: &Test) -> usize {
        t.world(|w| w.asked("DirectoryPage_Game") + w.asked("VideoPlayerStreamInfoOverlayChannel"))
    }

    fn behind_many() -> World {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 15)]);
        world.channel("rust_one", "Rust");
        wide(&mut world, 120, 10);
        world
    }

    #[tokio::test]
    async fn a_round_of_choosing_asks_twitch_a_limited_number_of_questions_and_the_next_goes_on_with_the_rest() {
        let mut world = World::new(START);
        wide(&mut world, 100, 10);
        let last = world.campaign("last", "Last", 48, &[("l1", 15)]);
        (last.made_up, last.badges) = (true, true);
        world.channel("last_one", "Last");
        let mut t = automatic(world).await;
        t.run(MINUTE).await;
        let each = 1 + MOST_ASKED;
        let round = MOST_QUESTIONS.div_ceil(each);
        assert_eq!((t.watching().as_str(), questions(&t)), ("nobody", round * each));
        assert_eq!(t.miner.asked.len(), round);
        t.run(4 * MINUTE - 5).await;
        assert_eq!(questions(&t), round * each);
        t.run(2 * MINUTE).await;
        assert_eq!(questions(&t), 2 * round * each);
        assert_eq!(t.miner.asked.len(), 2 * round - ALWAYS_ASKED);
        t.run(10 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.miner.asked.len(), t.miner.questions), ("last_one", 0, 0));
        assert_eq!(questions(&t), (100 + 3 * ALWAYS_ASKED) * each + 3);
    }

    #[tokio::test]
    async fn an_event_with_very_many_categories_is_looked_for_in_the_first_twenty() {
        let mut world = party(1);
        let places: Vec<String> = (0..25).map(|n| format!("Place{n}")).collect();
        world.events.clear();
        world.event("Party", &places.iter().map(String::as_str).collect::<Vec<_>>(), 9 * 24, 1);
        let mut t = automatic(world).await;
        t.run(MINUTE).await;
        assert_eq!(t.world(|w| w.asked("DirectoryPage_Game")), MOST_SPOTS);
    }

    #[tokio::test]
    async fn a_channel_that_did_not_count_stays_aside_when_twitch_stumbles() {
        let mut world = World::new(START);
        made_up(&mut world, 5, "elsewhere");
        let mut t = automatic(world).await;
        t.run(12 * MINUTE).await;
        assert_eq!(t.noted("No progress on elsewhere"), 1);
        t.world(|w| w.down = true);
        t.run(6 * MINUTE).await;
        t.world(|w| w.down = false);
        t.run(20 * MINUTE).await;
        assert_eq!((t.noted("Watching elsewhere"), t.watching().as_str()), (1, "nobody"));
    }

    #[tokio::test]
    async fn several_hundred_campaigns_of_your_inventory_without_a_stream_are_all_asked_in_one_round() {
        let mut world = World::new(START);
        wide(&mut world, 300, 10);
        world.minutes = (0..300).map(|n| (format!("w{n}"), 1)).collect();
        world.campaign("last", "Last", 48, &[("l1", 15)]).badges = true;
        world.channel("last_one", "Last");
        let mut t = automatic(world).await;
        t.run(MINUTE).await;
        let all = 300 * 11 + 2;
        assert!(t.watching() == "last_one" && (all..all + 10).contains(&questions(&t)), "{}", questions(&t));
    }

    #[tokio::test]
    async fn a_campaign_that_twitch_named_is_asked_in_every_round_behind_any_number_of_others() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 15)]);
        world.channel("rust_one", "Rust");
        wide(&mut world, 1990, 10);
        let mut t = automatic(world).await;
        t.run(MINUTE).await;
        assert!(t.watching() == "rust_one" && questions(&t) < MOST_QUESTIONS + 30, "{}", questions(&t));
    }

    #[tokio::test]
    async fn campaigns_whose_names_change_with_every_list_are_forgotten() {
        let mut world = World::new(START);
        wide(&mut world, 300, 10);
        let mut t = automatic(world).await;
        for round in 0..6 {
            t.run(30 * MINUTE).await;
            t.world(|w| {
                w.campaigns.iter_mut().for_each(|c| c.id = format!("{}x", c.id));
                let more = w.campaign(&format!("more{round}"), "More", 40, &[(&format!("m{round}"), 5)]);
                (more.made_up, more.badges) = (true, true);
            });
        }
        assert!(t.miner.asked.len() <= 306, "{}", t.miner.asked.len());
        assert!(questions(&t) <= 37 * (MOST_QUESTIONS + 30), "{}", questions(&t));
    }

    #[tokio::test]
    async fn campaigns_that_twitch_does_not_know_cannot_hold_many_channels_either() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 240)]);
        world.channel("rust_one", "Rust");
        for n in 0..60 {
            let ghost = world.campaign(&format!("ghost{n}"), "Chess", 47, &[(&format!("g{n}"), 5)]);
            (ghost.made_up, ghost.badges) = (true, true);
            ghost.allowed = (0..8).map(|m| format!("big{m}")).collect();
        }
        for m in 0..8 {
            world.channel(&format!("big{m}"), "Chess");
        }
        let mut t = automatic(world).await;
        t.run(4 * HOUR + 45 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("r1")), "{}", t.noted("Watching rust_one"));
        assert!((1..=4).contains(&t.noted("No progress on big")), "{}", t.noted("No progress on big"));
    }

    #[tokio::test]
    async fn the_stream_that_is_watched_stays_when_a_round_ends_early() {
        let mut world = behind_many();
        world.campaigns[0].drops[0].1 = 120;
        world.campaigns.iter_mut().skip(1).for_each(|c| c.starts = START + 10 * MINUTE);
        let mut t = automatic(world).await;
        t.run(12 * MINUTE).await;
        let before = questions(&t);
        assert!(t.watching() == "rust_one" && before < 10);
        t.miner.choose.due = t.now;
        let due = t.miner.tick(t.now).await;
        let asked = questions(&t) - before;
        assert!(due == t.now && (QUESTIONS_AT_ONCE..QUESTIONS_AT_ONCE + 30).contains(&asked), "{asked}");
        t.run(38 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Watching")), ("rust_one", 1));
        assert!(questions(&t) >= MOST_QUESTIONS && t.world(|w| w.minutes["r1"]) >= 45, "{}", questions(&t));
    }

    #[tokio::test]
    async fn a_command_from_the_page_does_not_wait_for_the_whole_round() {
        let mut world = World::new(START);
        wide(&mut world, 120, 10);
        let mut t = automatic(world).await;
        t.world(|w| w.delay = 5);
        let (door, calls) = mpsc::channel(8);
        t.miner.calls = Some(calls);
        let seen = t.world.clone();
        let later = tokio::spawn(async move {
            while seen.lock().unwrap().asked("DirectoryPage_Game") < 9 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let (reply, answer) = oneshot::channel();
            door.send(Request { command: Command::Stats, reply }).await.ok();
            (door, answer)
        });
        let due = t.miner.tick(t.now).await;
        let first = questions(&t);
        assert!(due == t.now && (1..MOST_QUESTIONS - 30).contains(&first), "{first}");
        let kept = later.await.unwrap();
        assert!(t.miner.calls.as_mut().unwrap().try_recv().is_ok());
        let due = t.miner.tick(t.now).await;
        let all = questions(&t);
        let round = MOST_QUESTIONS.div_ceil(1 + MOST_ASKED);
        assert_eq!((all, t.miner.asked.len()), (round * (1 + MOST_ASKED), round));
        assert_eq!(due, t.now + LOOK_AGAIN + due % 10);
        drop(kept);
    }

    #[tokio::test]
    async fn an_account_keeps_two_thousand_campaigns_and_those_of_your_games_first() {
        let mut world = World::new(START);
        wide(&mut world, 2100, 0);
        world.campaign("rust", "Rust", 48, &[("r1", 15)]);
        world.channel("rust_one", "Rust");
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(2 * MINUTE).await;
        assert_eq!((t.miner.public.len(), t.miner.all.len(), t.watching().as_str()), (2000, 2000, "rust_one"));
        assert_eq!((t.miner.public[0].id.as_str(), t.miner.public[1999].id.as_str()), ("wide0", "rust"));
        let t = Test::open(World::new(START), &[], t.dir.clone()).await;
        assert_eq!((t.miner.public.len(), t.miner.all.len()), (2000, 2000));
    }

    #[tokio::test]
    async fn a_bad_list_that_was_saved_earlier_does_not_hold_the_start() {
        let dir = temp_dir();
        let time = |hours: i64| jiff::Timestamp::from_second(START + hours * HOUR).unwrap().to_string();
        let all: Vec<Value> = (0..40).map(|n| json!({"id": format!("d{n}")})).collect();
        let drop = |n: usize| {
            json!({"id": format!("d{n}"), "name": "x\ny".repeat(9000), "startAt": time(-1), "endAt": time(900),
            "requiredMinutes": 4_000_000_000u32, "preconditionDrops": all[..10], "rewards": [{"id": "r", "kind": "BADGE"}]})
        };
        let one = |n: usize| {
            json!({"id": format!("c{n}"), "name": "x", "status": "ACTIVE", "game": {"id": "g", "name": "G"},
            "startAt": time(-1), "endAt": time(900), "drops": if n == 0 { (0..40).map(drop).collect() } else { Vec::new() }})
        };
        let list = json!({"campaigns": (0..2500).map(one).collect::<Vec<_>>()});
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::write(dir.join("cache/campaigns.json"), list.to_string()).unwrap();
        let mut t = Test::open(World::new(START), &[], dir).await;
        t.world(|w| w.list_status = 503);
        t.miner.store.settings.mode = Mode::EndingSoonest;
        t.run(MINUTE).await;
        let all: Value = serde_json::from_str(&t.say(Command::Catalog).await.unwrap()).unwrap();
        let first = &all[0]["drops"][0];
        assert_eq!((all.as_array().unwrap().len(), first["required"].as_u64()), (2000, Some(100_000)));
        assert_eq!(first["name"].as_str().unwrap().len(), 300);
        assert!(t.say(Command::Plan).await.unwrap().contains("steps"));
    }

    fn long_campaigns(t: &Test, campaigns: usize, drops: usize) -> Vec<Campaign> {
        let one = t.miner.all.iter().find(|c| c.id == "rust").unwrap();
        let drop = |c: usize, d: usize| TimedDrop {
            id: format!("{c}-{d}"),
            required: 1,
            minutes: 0,
            claimed: false,
            claim_id: None,
            ..one.drops[0].clone()
        };
        let long = |c: usize| Campaign {
            id: format!("long{c}"),
            event: true,
            drops: (0..drops).map(|d| drop(c, d)).collect(),
            ..one.clone()
        };
        (0..campaigns).map(long).collect()
    }

    #[tokio::test]
    async fn very_long_campaigns_are_shown_and_counted_in_one_pass() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        t.miner.all = long_campaigns(&t, 300, 500);
        t.miner.inventory.as_mut().unwrap().campaigns = t.miner.all.clone();
        let all: Value = serde_json::from_str(&t.say(Command::Catalog).await.unwrap()).unwrap();
        assert_eq!((all.as_array().unwrap().len(), &all[299]["drops"][499]["need"]), (300, &json!(1)));
        let before = t.miner.events();
        t.miner.all[7].drops[9].done = 1;
        t.miner.handed_out(t.now, &before);
        assert_eq!(t.noted("Day 1 of 1 done"), 1);
        t.miner.inventory.as_mut().unwrap().campaigns[5].drops[3].minutes = 1;
        assert_eq!(moved(&t.miner.all, t.miner.inventory.as_ref().unwrap()), ["long5"]);
    }

    #[tokio::test]
    async fn the_plan_of_a_far_too_long_list_stops_after_a_limited_amount_of_work() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        let short = long_campaigns(&t, 2, 400);
        t.miner.all = long_campaigns(&t, 50, 400);
        let plan: Value = serde_json::from_str(&t.say(Command::Plan).await.unwrap()).unwrap();
        let steps = plan["steps"].as_array().unwrap();
        let drops: usize = steps.iter().map(|s| s["drops"].as_array().unwrap().len()).sum();
        assert_eq!((steps.len(), drops), (1, PLAN_WORK / 20_050));
        t.miner.all = short;
        let plan: Value = serde_json::from_str(&t.say(Command::Plan).await.unwrap()).unwrap();
        let drops: usize = plan["steps"].as_array().unwrap().iter().map(|s| s["drops"].as_array().unwrap().len()).sum();
        assert_eq!(drops, 800);
    }

    #[tokio::test]
    async fn the_page_gets_a_limited_number_of_drops_of_the_campaigns_that_wait() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        t.miner.all = long_campaigns(&t, 40, 500);
        t.miner.all.iter_mut().enumerate().for_each(|(n, c)| c.game.id = format!("game{n}"));
        t.miner.all[1].drops.truncate(400);
        t.miner.publish(t.now + 1);
        let state = t.state();
        let drops: usize =
            state["campaigns"].as_array().unwrap().iter().map(|c| c["drops"].as_array().unwrap().len()).sum();
        assert_eq!((&state["queue"], drops), (&json!(["long0", "long1", "long2"]), 1400));
    }

    #[tokio::test]
    async fn drops_that_name_others_count_as_more_work_for_the_plan() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        t.miner.all = long_campaigns(&t, 2, 400);
        for (c, campaign) in t.miner.all.iter_mut().enumerate() {
            for (d, drop) in campaign.drops.iter_mut().enumerate() {
                drop.after = (d.saturating_sub(10)..d).map(|before| format!("{c}-{before}")).collect();
            }
        }
        let work: usize = t.miner.all.iter().flat_map(|c| &c.drops).map(|d| 1 + d.after.len()).sum();
        let plan: Value = serde_json::from_str(&t.say(Command::Plan).await.unwrap()).unwrap();
        let drops: usize = plan["steps"].as_array().unwrap().iter().map(|s| s["drops"].as_array().unwrap().len()).sum();
        assert_eq!((work, drops), (8690, PLAN_WORK / (work + 2)));
    }

    #[tokio::test]
    async fn very_long_ids_of_drops_count_as_more_work_for_the_plan() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        let planned = |t: &Test| {
            let plan = t.miner.plan(t.now);
            plan["steps"].as_array().unwrap().iter().map(|s| s["drops"].as_array().unwrap().len()).sum::<usize>()
        };
        let short = long_campaigns(&t, 2, 400);
        for (long, work) in [(63, 8692), (64, 2 * 8690 + 2), (200, 4 * 8690 + 2)] {
            t.miner.all = short.clone();
            for (c, campaign) in t.miner.all.iter_mut().enumerate() {
                for (d, drop) in campaign.drops.iter_mut().enumerate() {
                    let id = |d: usize| format!("{c}-{d:0>0$}", long - 2);
                    (drop.id, drop.after) = (id(d), (d.saturating_sub(10)..d).map(id).collect());
                }
            }
            assert_eq!((t.miner.all[1].drops[9].after[3].len(), planned(&t)), (long, PLAN_WORK / work));
        }
    }

    #[tokio::test]
    async fn list_entries_that_copy_the_ids_of_real_campaigns_cost_one_short_trip_an_hour_at_most() {
        for copies in [20, 40] {
            let mut world = World::new(START);
            world.campaign("rust", "Rust", 72, &[("r1", 240)]);
            world.channel("rust_one", "Rust");
            for n in 0..copies {
                let real = world.campaign(&format!("real{n}"), &format!("Game{n}"), 71, &[(&format!("g{n}"), 60)]);
                let names = [format!("ok{n}")].into_iter().chain((0..8).map(|m| format!("big{m}")));
                (real.linked, real.lie) = (false, Some(("Chess".into(), names.collect())));
                world.channel(&format!("ok{n}"), &format!("Game{n}"));
            }
            for m in 0..8 {
                world.channel(&format!("big{m}"), "Chess");
            }
            let mut t = automatic(world).await;
            t.run(4 * HOUR + 45 * MINUTE).await;
            assert!(t.world(|w| w.claimed.contains("r1")), "{copies} {:?}", t.world(|w| w.minutes.get("r1").copied()));
            assert!(t.noted("No progress on big") > 0);
        }
    }

    #[tokio::test]
    async fn after_a_channel_that_did_not_count_the_next_one_is_watched_at_once_whatever_twitch_says_about_it() {
        for trouble in ["", "fails", "names nothing"] {
            let mut world = two_games();
            world.campaign("other", "Chess", 48, &[("c1", 600)]);
            world.live("rust_one").credits = Some("other".into());
            (world.links_status, world.nameless) =
                (if trouble == "fails" { 503 } else { 200 }, trouble == "names nothing");
            let mut t = Test::new(world, &["Rust", "Tarkov"]).await;
            t.run(12 * MINUTE).await;
            let at = |text: &str| t.miner.store.activity.iter().find(|e| e.text.contains(text)).map(|e| e.at);
            assert_eq!(at("No progress on rust_one"), at("Watching rust_two"), "{trouble}");
            assert_eq!(t.watching(), "rust_two", "{trouble}");
            t.run(HOUR).await;
            assert_eq!((t.noted("No progress on"), t.noted("Watching rust_two")), (1, 1), "{trouble}");
            assert_eq!(t.world(|w| w.claimed.len()), 3, "{trouble}");
        }
    }

    #[tokio::test]
    async fn a_campaign_twitch_confirms_on_its_channel_keeps_its_place_after_another_channel_did_not_count() {
        let mut world = two_games();
        world.campaign("chess", "Chess", 48, &[("c1", 30)]);
        world.channel("chess_one", "Chess").credits = Some("nothing".into());
        world.unlisted = true;
        world.minutes.insert("r1".into(), 1);
        let mut t = Test::new(world, &["Chess", "Tarkov", "Rust"]).await;
        t.run(9 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.miner.named()), ("chess_one", HashSet::from(["rust".to_owned()])));
        t.run(3 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("No progress on chess_one")), ("tarkov_one", 1));
    }

    #[tokio::test]
    async fn a_campaign_for_certain_channels_finds_the_one_who_is_live_among_its_first_ten_names() {
        let mut world = World::new(START);
        world.campaign("rust", "Rust", 48, &[("r1", 15)]).allowed = (0..10).map(|n| format!("name{n}")).collect();
        world.channel("name9", "Rust");
        (world.unlisted, world.directory_error) = (true, "rust");
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(20 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("r1")), "{}", t.idle());
    }

    #[tokio::test]
    async fn very_many_campaigns_and_long_lists_of_games_count_as_work_for_the_plan() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        t.miner.all = long_campaigns(&t, 1500, 1);
        let planned = |t: &Test| {
            let plan = t.miner.plan(t.now);
            plan["steps"].as_array().unwrap().iter().map(|s| s["drops"].as_array().unwrap().len()).sum::<usize>()
        };
        assert_eq!(planned(&t), PLAN_WORK / 3000);
        t.miner.store.settings.never = (0..200).map(|n| format!("Game {n}")).collect();
        assert_eq!(planned(&t), PLAN_WORK / 23_000);
        t.miner.store.settings.mode = Mode::PriorityList;
        t.miner.store.settings.games = (0..60).map(|n| format!("Game {n}")).chain(["Rust".into()]).collect();
        assert_eq!(planned(&t), PLAN_WORK / 9100);
    }

    #[tokio::test]
    async fn the_order_asks_the_running_campaign_once_however_many_others_there_are() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        t.miner.store.settings.mode = Mode::LowAvailability;
        let (long, short) = (long_campaigns(&t, 1, 400), long_campaigns(&t, 202, 1));
        let mut built = Vec::new();
        for others in [100, 200] {
            t.miner.all = long.iter().chain(&short[..=others]).cloned().collect();
            t.miner.all[1].id = "other".into();
            let before = crate::campaign::tests::BUILT.get();
            let order = t.miner.order_of(&t.miner.all, Some("long0"), t.now);
            assert_eq!((order.len(), order[0].id.as_str()), (others + 2, "long0"));
            built.push(crate::campaign::tests::BUILT.get() - before);
        }
        assert_eq!(built, [501 * 5, 601 * 5]);
    }

    #[tokio::test]
    async fn the_order_is_the_same_as_when_the_running_campaign_is_asked_about_every_other_one() {
        let mut t = automatic(two_games()).await;
        t.run(2 * MINUTE).await;
        t.miner.store.settings.mode = Mode::LowAvailability;
        let base = t.miner.all.iter().find(|c| c.id == "rust").unwrap().clone();
        let mut seed = 7u64;
        let mut some = |below: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as i64 % below
        };
        let (mut ahead, mut behind) = (0, 0);
        for round in 0..600 {
            let now = t.now + some(3) * HOUR;
            let mut all = Vec::new();
            for c in 0..6 {
                let event = some(2) == 0;
                let mut drops = Vec::new();
                for d in 0..1 + some(5) {
                    let (required, times) = (1 + some(240) as u32, 1 + some(3) as u32);
                    drops.push(TimedDrop {
                        id: format!("{c}-{d}"),
                        required,
                        minutes: if some(3) == 0 { some(i64::from(required)) as u32 } else { 0 },
                        claimed: some(8) == 0,
                        claim_id: None,
                        skip: some(6) == 0,
                        needs_sub: some(12) == 0,
                        starts_at: now + (some(8) - 6).max(0) * HOUR,
                        ends_at: now + some(1200) * MINUTE,
                        times,
                        done: some(i64::from(times)) as u32,
                        every: [0, HOUR, 24 * HOUR][some(3) as usize],
                        opens: [0, 0, now - HOUR, now + some(300) * MINUTE][some(4) as usize],
                        after: (0..d).filter(|_| some(3) == 0).map(|b| format!("{c}-{b}")).collect(),
                        ..base.drops[0].clone()
                    });
                }
                let linked = [Some(true), Some(true), None, Some(false)][some(4) as usize];
                all.push(Campaign {
                    id: format!("c{c}"),
                    event,
                    linked,
                    ends_at: now + some(1200) * MINUTE,
                    drops,
                    ..base.clone()
                });
            }
            t.miner.all = all;
            let m = &t.miner;
            for running in &m.all {
                let mut old: Vec<&Campaign> = m.all.iter().filter(|c| m.picked(c) && m.possible(c, now)).collect();
                let current = old.iter().find(|o| o.id == running.id).copied();
                let rank = |c: &Campaign| match current {
                    Some(current) if c.id == current.id => 1,
                    Some(current) if !current.gave_way(c, now) => 2,
                    _ => 0,
                };
                ahead += old.iter().filter(|c| current.is_some() && rank(c) == 0).count();
                behind += old.iter().filter(|c| rank(c) == 2).count();
                old.sort_by_cached_key(|c| (rank(c), c.spare(now), c.closes(now)));
                let ids = |order: Vec<&Campaign>| order.into_iter().map(|c| c.id.clone()).collect::<Vec<_>>();
                assert_eq!(ids(m.order_of(&m.all, Some(&running.id), now)), ids(old), "{round} {}", running.id);
            }
        }
        assert_eq!((ahead, behind), (1879, 2113));
    }

    #[test]
    fn names_are_the_same_whatever_their_case_in_every_script() {
        let pairs = [
            ("Rust", "rUST"),
            ("Pok\u{e9}mon", "POK\u{c9}MON"),
            ("\u{39f}\u{394}\u{39f}\u{3a3}", "\u{3bf}\u{3b4}\u{3bf}\u{3c2}"),
        ];
        assert!(pairs.iter().chain(&[("\u{212a}", "k"), ("", "")]).all(|(a, b)| same(a, b) && same(b, a)));
        let others = [("Rust", "Rusty"), ("Rust", "Rost"), ("\u{130}", "i"), ("\u{3c3}", "\u{3c2}"), ("a", "")];
        assert!(others.iter().all(|(a, b)| !same(a, b) && !same(b, a)));
    }

    impl Test {
        async fn kick(world: World, games: &[&str]) -> Test {
            let dir = temp_dir();
            let account = Account {
                client_id: KICK.into(),
                access_token: KICK_TOKEN.into(),
                user_id: "kick:42".into(),
                login: "Some_One".into(),
                device_id: String::new(),
            };
            account.save(&Vault::open(&dir, None), &dir).unwrap();
            Test::open(world, games, dir).await
        }

        async fn guest(world: World, games: &[&str]) -> Test {
            Test::open(world, games, temp_dir()).await
        }

        async fn kick_login(&mut self, token: &str) -> Reply {
            self.say(Command::Kick { token: token.into() }).await
        }
    }

    fn on_kick() -> World {
        let mut w = World::new(START);
        w.campaign("rust", "Rust", 48, &[("r1", 15), ("r2", 30)]);
        w.channel("rust-one", "Rust");
        w.channel("rust-two", "Rust");
        w
    }

    #[tokio::test]
    async fn kick_drops_are_mined_and_claimed() {
        let mut t = Test::kick(on_kick(), &["Rust"]).await;
        t.run(5 * MINUTE).await;
        let s = t.state();
        assert_eq!((t.watching().as_str(), &s["current"]["drop"]), ("rust-one", &json!("rust/r1")));
        assert_eq!(
            (&s["kick"], &s["account"]["login"], &s["problem"]),
            (&json!(true), &json!("Some_One"), &Value::Null)
        );
        assert!(s["current"]["confirmed"].as_i64().unwrap() > START);
        t.run(15 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r1 (Rust)"), t.noted("Claimed Drop r2")), (1, 0));
        t.run(20 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r2 (Rust)"), t.watching().as_str()), (1, "nobody"));
        assert_eq!(t.idle(), "Nothing left to earn for your games right now");
        t.world(|w| assert_eq!((w.sockets, w.asked("twitch"), w.asked("/drops/claim")), (1, 0, 2)));
        assert_eq!(t.miner.store.stats.days.values().flat_map(|d| d.games.values()).map(|g| g.1).sum::<u32>(), 2);
    }

    #[tokio::test]
    async fn the_automatic_modes_mine_on_kick_without_knowing_the_link() {
        let mut t = Test::kick(on_kick(), &[]).await;
        for mode in [Mode::EndingSoonest, Mode::LowAvailability] {
            t.say(Command::Mode { mode }).await.unwrap();
            t.run(2 * MINUTE).await;
            assert_eq!(t.watching(), "rust-one", "{mode:?}");
        }
        t.say(Command::Wish { list: Wishes::Never, name: "Rust".into(), on: true }).await.unwrap();
        t.run(2 * MINUTE).await;
        assert_eq!(
            (t.watching().as_str(), t.idle().as_str()),
            ("nobody", "Nothing is running for a game you have linked right now")
        );
    }

    #[tokio::test]
    async fn a_kick_drop_waits_until_the_game_account_is_linked() {
        let mut world = on_kick();
        world.campaigns[0].linked = false;
        let mut t = Test::kick(world, &["Rust"]).await;
        t.say(about(&[About::Link])).await.unwrap();
        t.run(2 * HOUR).await;
        let s = t.state();
        assert_eq!(
            (&s["held"][0]["name"], &s["held"][0]["link_url"]),
            (&json!("Drop r1"), &json!("https://example.com/link"))
        );
        assert_eq!(s["held"].as_array().unwrap().len(), 1);
        assert_eq!((t.watching().as_str(), t.idle().as_str()), ("nobody", "Link your game account to earn Rust"));
        assert_eq!(t.world(|w| w.mail.clone()), ["ntfy.sh Link your game account to get Drop r1 (Rust)"]);
        let asked = t.world(|w| w.asked("/drops/claim"));
        assert!((3..=6).contains(&asked), "asked {asked} times in two hours");
        t.world(|w| w.campaigns[0].linked = true);
        t.say(Command::Refresh).await.unwrap();
        t.run(5 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r1 (Rust)"), t.watching().as_str()), (1, "rust-one"));
        assert_eq!(t.state()["held"], json!([]));
    }

    #[tokio::test]
    async fn when_kick_ends_the_login_the_games_stay_and_a_new_login_goes_on() {
        let mut t = Test::kick(on_kick(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.world(|w| w.token_bad = true);
        t.run(5 * MINUTE).await;
        let s = t.state();
        assert_eq!((&s["signed_out"], &s["account"]), (&json!("Kick ended the login. Your games stay."), &Value::Null));
        assert_eq!((&s["kick"], &s["games"]), (&json!(true), &json!(["Rust"])));
        assert_eq!(t.noted("Kick ended the login, sign in again"), 1);
        t.run(HOUR).await;
        assert_eq!(t.world(|w| w.asked("twitch")), 0);
        t.world(|w| w.token_bad = false);
        t.kick_login(KICK_TOKEN).await.unwrap();
        t.run(2 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("Signed in to Kick")), ("rust-one", 1));
        let dir = t.dir.clone();
        drop(t);
        std::fs::remove_file(dir.join("config/account.json")).unwrap();
        let again = Test::open(on_kick(), &["Rust"], dir).await;
        again.miner.publish(START);
        assert_eq!(again.state()["signed_out"], "Kick ended the login. Your games stay.");
    }

    #[tokio::test]
    async fn a_trouble_of_kick_is_told_and_passes() {
        let mut t = Test::kick(on_kick(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.world(|w| w.walled = true);
        t.say(Command::Refresh).await.unwrap();
        t.run(5 * MINUTE).await;
        assert_eq!(t.state()["problem"], "Kick has a problem, trying again");
        assert_eq!((t.state()["account"]["login"].as_str(), t.noted("Twitch")), (Some("Some_One"), 0));
        t.world(|w| w.walled = false);
        t.run(5 * MINUTE).await;
        assert_eq!((&t.state()["problem"], t.watching().as_str()), (&Value::Null, "rust-one"));
    }

    #[tokio::test]
    async fn signs_in_to_kick_and_out_again() {
        let mut t = Test::guest(on_kick(), &["Rust"]).await;
        t.run(MINUTE).await;
        assert_eq!((&t.state()["kick"], t.miner.all[0].drops[0].id.as_str()), (&json!(false), "r1"));
        assert_eq!(t.kick_login("hello").await.unwrap_err(), "This is not a Kick session token");
        assert_eq!(t.kick_login("kat_other").await.unwrap_err(), "Kick does not accept this token, copy it again");
        assert_eq!(t.state()["account"], Value::Null);
        t.kick_login(&format!("session_token={KICK_TOKEN}")).await.unwrap();
        assert_eq!((&t.state()["kick"], &t.state()["account"]["login"]), (&json!(true), &json!("Some_One")));
        t.run(MINUTE).await;
        assert_eq!(t.miner.all.iter().map(|c| c.drops[0].id.as_str()).collect::<Vec<_>>(), ["rust/r1"]);
        assert_eq!(t.watching(), "rust-one");
        t.say(Command::SignOut).await.unwrap();
        assert_eq!((t.noted("Signed out of Kick"), t.world(|w| w.asked("revoke"))), (1, 0));
        t.run(6 * MINUTE).await;
        assert_eq!((&t.state()["kick"], t.miner.all[0].drops[0].id.as_str()), (&json!(false), "r1"));
        assert!(!t.dir.join("config/account.json").exists());
    }

    #[tokio::test]
    async fn an_account_can_go_from_twitch_to_kick() {
        let mut t = Test::new(on_kick(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        t.kick_login(KICK_TOKEN).await.unwrap();
        t.run(2 * MINUTE).await;
        assert_eq!(
            (&t.state()["current"]["drop"], &t.state()["account"]["login"]),
            (&json!("rust/r1"), &json!("Some_One"))
        );
        assert!(t.miner.all.iter().all(|c| c.drops[0].id == "rust/r1"));
    }

    #[tokio::test]
    async fn favorites_on_kick_go_first_and_are_never_watched_for_points() {
        let mut t = Test::kick(on_kick(), &["Rust"]).await;
        let add = |name: &str| Command::Wish { list: Wishes::Streamers, name: name.into(), on: true };
        assert_eq!(t.say(add("a b")).await.unwrap_err(), "This is not a Kick name");
        t.say(add("https://kick.com/Rust-Two")).await.unwrap();
        assert_eq!(t.state()["streamers"], json!(["rust-two"]));
        t.say(Command::Points { on: true }).await.unwrap();
        t.run(5 * MINUTE).await;
        assert_eq!(t.watching(), "rust-two");
        t.run(40 * MINUTE).await;
        assert_eq!((t.noted("Claimed"), t.noted("channel points")), (2, 0));
        assert_eq!(t.state()["idle"]["with"], Value::Null);
        let mut other = Test::new(two_games(), &["Rust"]).await;
        assert_eq!(other.say(add("rust-two")).await.unwrap_err(), "This is not a Twitch name");
    }

    #[tokio::test]
    async fn a_kick_stream_that_starts_again_is_followed() {
        let mut world = on_kick();
        world.campaigns[0].drops = vec![("r1".into(), 120)];
        world.campaigns[0].allowed = vec!["rust-one".into()];
        let mut t = Test::kick(world, &["Rust"]).await;
        t.run(3 * MINUTE).await;
        t.world(|w| w.live("rust-one").part = 2);
        t.run(27 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("No progress"), t.world(|w| w.sockets)), ("rust-one", 0, 2));
        assert!(t.world(|w| w.minutes["r1"]) >= 20);
        t.world(|w| w.live("rust-one").on = false);
        t.run(7 * MINUTE).await;
        assert_eq!((t.watching().as_str(), t.noted("rust-one went offline")), ("nobody", 1));
    }

    #[tokio::test]
    async fn the_kick_login_is_nowhere_but_in_its_own_file() {
        let mut t = Test::kick(on_kick(), &["Rust"]).await;
        t.run(20 * MINUTE).await;
        let copy = t.say(Command::Backup).await.unwrap();
        let written = [copy.clone(), t.page.borrow().clone(), serde_json::to_string(&t.miner.store.activity).unwrap()];
        assert!(written.iter().all(|text| !text.contains(KICK_TOKEN)));
        for (name, body) in files(&t.dir) {
            assert!(name.ends_with("account.json") || !holds(&body, KICK_TOKEN), "{name}");
        }
        assert!(!copy.contains("kick"));
        t.say(Command::Restore { copy: serde_json::from_str(&copy).unwrap() }).await.unwrap();
        assert_eq!(t.state()["kick"], true);
    }

    #[tokio::test]
    async fn a_twitch_drop_is_claimed_soon_after_the_game_is_linked() {
        let mut world = two_games();
        world.campaigns[1].linked = false;
        world.campaigns[0].drops = vec![("r1".into(), 300)];
        world.minutes.insert("t1".into(), 15);
        let mut t = Test::new(world, &["Rust"]).await;
        t.run(5 * MINUTE).await;
        assert_eq!(t.state()["held"].as_array().unwrap().len(), 1);
        t.world(|w| w.campaigns[1].linked = true);
        t.run(4 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("t1")));
    }

    #[tokio::test]
    async fn a_late_list_of_kick_brings_no_wrong_warning() {
        let mut world = World::new(START);
        world.campaign("done", "Rust", 1, &[("d1", 90)]);
        world.campaign("half", "Rust", 1, &[("h1", 90)]);
        world.campaign("full", "Rust", 48, &[("f1", 30)]);
        world.claimed.insert("d1".into());
        world.minutes.extend([("d1".into(), 90), ("h1".into(), 80), ("f1".into(), 30)]);
        world.list_status = 503;
        let mut t = Test::kick(world, &["Rust"]).await;
        t.say(about(&[About::Late])).await.unwrap();
        t.run(3).await;
        t.world(|w| w.list_status = 200);
        t.run(3 * MINUTE).await;
        assert!(t.world(|w| w.claimed.contains("f1")));
        assert_eq!(t.world(|w| w.mail.clone()), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_new_login_that_cannot_be_saved_leaves_the_old_one() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.run(2 * MINUTE).await;
        let file = t.dir.join("config/settings.json");
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir_all(file.join("x")).unwrap();
        assert!(t.kick_login(KICK_TOKEN).await.is_err());
        t.run(2 * MINUTE).await;
        assert!(t.dir.join("config/account.json").exists());
        assert_eq!((t.watching().as_str(), &t.state()["kick"]), ("rust_one", &json!(false)));
    }

    #[tokio::test]
    async fn an_account_that_is_not_linked_holds_back_only_its_own_campaigns() {
        for (page, minutes) in [("https://example.com/other", Some(45)), ("https://example.com/link", None)] {
            let mut world = on_kick();
            world.campaigns[0].linked = false;
            world.campaign("other", "Rust", 72, &[("o1", 45)]).page = page;
            world.minutes.extend([("r1".into(), 15), ("r2".into(), 30)]);
            world.channels.iter_mut().for_each(|c| c.credits = Some("other".into()));
            let mut t = Test::kick(world, &["Rust"]).await;
            t.run(HOUR).await;
            assert_eq!(t.world(|w| w.minutes.get("o1").copied()), minutes, "{page}");
        }
    }

    #[tokio::test]
    async fn a_plan_that_is_cut_short_warns_of_nothing() {
        let mut world = World::new(START);
        for n in 0..150 {
            let ids: Vec<String> = (1..=4).map(|d| format!("d{n}-{d}")).collect();
            let drops = [(&*ids[0], 30), (&*ids[1], 60), (&*ids[2], 90), (&*ids[3], 120)];
            world.campaign(&format!("c{n}"), &format!("G{n}"), 24 * 60, &drops);
        }
        let names: Vec<String> = (0..150).map(|n| format!("G{n}")).collect();
        let mut t = Test::new(world, &names.iter().map(String::as_str).collect::<Vec<_>>()).await;
        t.say(about(&[About::Late])).await.unwrap();
        t.run(MINUTE).await;
        assert!(t.miner.plan(t.now)["steps"].as_array().unwrap().len() > 9);
        assert_eq!((&t.miner.plan(t.now)["missed"], t.world(|w| w.mail.len())), (&json!([]), 0));
    }

    #[tokio::test]
    async fn a_viewer_that_kick_always_refuses_is_told_once_and_asked_seldom() {
        for closes in [true, false] {
            let mut world = on_kick();
            (0..40).for_each(|n| _ = world.channel(&format!("rust-{n}"), "Rust"));
            (world.hangs_up, world.unseen) = (closes, !closes);
            let mut t = Test::kick(world, &["Rust"]).await;
            t.say(about(&[About::Stuck, About::Trouble])).await.unwrap();
            t.run(MINUTE).await;
            assert!(t.world(|w| w.asked("/viewer/v1/token")) < 10);
            t.run(50 * MINUTE).await;
            let text = "Kick did not count Rust (Campaign rust), trying again in an hour";
            assert_eq!((t.world(|w| w.mail.clone()), t.noted(text)), (vec![format!("ntfy.sh {text}")], 1));
            assert_eq!(t.idle(), "Kick did not count Rust, trying again later");
            assert_eq!(t.state()["account"]["login"], "Some_One");
        }
    }

    #[tokio::test]
    async fn a_short_break_of_the_viewer_costs_no_hour() {
        let mut world = on_kick();
        world.channels.truncate(1);
        world.campaigns[0].drops = vec![("r1".into(), 60)];
        world.hangs_up = true;
        let mut t = Test::kick(world, &["Rust"]).await;
        t.say(about(&[About::Stuck])).await.unwrap();
        t.run(2 * MINUTE).await;
        assert_eq!(t.noted("rust-one cannot be watched"), 1);
        t.world(|w| w.hangs_up = false);
        t.run(75 * MINUTE).await;
        assert_eq!((t.noted("Claimed Drop r1"), t.world(|w| w.mail.len())), (1, 0));
    }

    #[tokio::test]
    async fn two_short_breaks_of_the_viewer_are_not_a_long_one() {
        let mut world = on_kick();
        world.channels.truncate(1);
        world.campaign("chess", "Chess", 48, &[("c1", 2000)]);
        world.channel("chess-one", "Chess");
        let mut t = Test::kick(world, &["Rust", "Chess"]).await;
        t.say(about(&[About::Stuck])).await.unwrap();
        for times in 1..=2 {
            t.world(|w| w.unseen = true);
            while t.noted("rust-one cannot be watched") < times {
                assert!(t.now < START + HOUR);
                t.run(5).await;
            }
            t.world(|w| w.unseen = false);
            t.run(20 * MINUTE).await;
            assert_eq!(t.watching(), "chess-one");
        }
        t.run(HOUR).await;
        assert_eq!((t.noted("Claimed Drop r1"), t.world(|w| w.mail.len())), (1, 0));
    }

    #[tokio::test]
    async fn favorites_of_kick_stay_after_signing_out() {
        let mut t = Test::kick(on_kick(), &["Rust"]).await;
        for name in ["rust-two", "plain"] {
            t.say(wish(Wishes::Streamers, name, true)).await.unwrap();
        }
        t.say(Command::SignOut).await.unwrap();
        t.kick_login(KICK_TOKEN).await.unwrap();
        assert_eq!(t.state()["streamers"], json!(["rust-two", "plain"]));
    }

    #[tokio::test]
    async fn a_kick_drop_waits_for_the_link_even_after_the_end_and_a_restart() {
        let mut world = on_kick();
        world.campaigns[0].linked = false;
        world.campaigns[0].ends = START + 40 * MINUTE;
        let mut t = Test::kick(world, &["Rust"]).await;
        t.run(HOUR).await;
        let (state, page) = watch::channel(String::new());
        let http = t.miner.http.clone();
        t.miner = Miner::new(Crew::new(http, Vault::open(&t.dir, None)), FIRST, state).unwrap();
        t.page = page;
        t.run(MINUTE).await;
        assert_eq!(t.state()["held"][0]["name"], "Drop r1");
        t.world(|w| w.campaigns[0].linked = true);
        t.run(HOUR).await;
        assert!(t.world(|w| w.claimed.contains("r1")));
    }

    #[tokio::test]
    async fn what_is_over_on_kick_is_neither_shown_nor_planned() {
        let mut world = World::new(START);
        world.campaign("old", "Rust", -1, &[("o1", 15)]);
        world.minutes.insert("o1".into(), 5);
        let mut t = Test::kick(world, &["Rust"]).await;
        t.run(MINUTE).await;
        assert_eq!(t.miner.plan(t.now)["missed"], json!([]));
        assert_eq!(t.say(Command::Catalog).await.unwrap(), "[]");
    }

    #[tokio::test]
    async fn an_empty_list_of_kick_is_not_waited_for() {
        let mut t = Test::kick(World::new(START), &["Rust"]).await;
        t.run(MINUTE).await;
        assert_eq!(t.idle(), "Nothing is running for your games right now");
        t.say(wish(Wishes::Stars, "Rust", true)).await.unwrap();
    }

    #[tokio::test]
    async fn an_empty_seat_puts_no_name_in_front_of_messages() {
        let mut t = Test::new(two_games(), &["Rust"]).await;
        t.say(about(&[About::Claimed])).await.unwrap();
        t.miner.crew.people.send_modify(|all| {
            all.insert(1, Person { login: Some("someone".into()), ..Person::default() });
            all.insert(2, Person { empty: true, ..Person::default() });
        });
        t.run(20 * MINUTE).await;
        assert_eq!(t.world(|w| w.mail.clone()), ["ntfy.sh Claimed Drop r1 (Rust)"]);
    }

    #[tokio::test]
    async fn a_claim_that_kick_shows_late_is_still_told_and_counted() {
        for lag in [1, 2] {
            let mut world = on_kick();
            world.lag = lag;
            let mut t = Test::kick(world, &["Rust"]).await;
            t.run(HOUR).await;
            assert_eq!((t.noted("Claimed Drop r1 (Rust)"), t.noted("Claimed Drop r2 (Rust)")), (1, 1), "{lag}");
        }
    }

    #[tokio::test]
    async fn every_named_channel_of_kick_is_looked_at_in_time() {
        let mut world = World::new(START);
        (0..100).for_each(|n| _ = world.channel(&format!("big{n}"), "Rust"));
        world.channel("name50", "Rust");
        world.campaign("rust", "Rust", 48, &[("r1", 15)]).allowed = (0..60).map(|n| format!("name{n}")).collect();
        world.campaign("chess", "Chess", 48, &[("c1", 2000)]);
        world.channel("chess-one", "Chess");
        let mut t = Test::kick(world, &["Rust", "Chess"]).await;
        t.run(4 * HOUR).await;
        assert!(t.world(|w| w.claimed.contains("r1")));
    }
}

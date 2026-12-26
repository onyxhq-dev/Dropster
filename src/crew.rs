use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::future::join_all;
use serde::Serialize;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::campaign::now;
use crate::error::{Error, Result};
use crate::http::Http;
use crate::miner::{Command, Miner, Reply, Request};
use crate::twitch::List;
use crate::vault::{ACCOUNTS, Vault};

pub const FIRST: u32 = 1;
const MOST: usize = 10;
const GOODBYE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 5 });

#[derive(Clone, Default, PartialEq, Serialize)]
pub struct Person {
    pub login: Option<String>,
    pub kick: bool,
    #[serde(skip)]
    pub user_id: Option<String>,
    pub picture: Option<String>,
    pub text: String,
    pub empty: bool,
}

pub struct Seat {
    pub state: watch::Sender<String>,
    pub requests: mpsc::Sender<Request>,
    pub beat: Arc<AtomicI64>,
    pub task: JoinHandle<()>,
}

pub struct Crew {
    pub http: Http,
    pub list: tokio::sync::Mutex<List>,
    pub people: watch::Sender<BTreeMap<u32, Person>>,
    seats: Mutex<BTreeMap<u32, Seat>>,
    adding: Mutex<()>,
    pub vault: Arc<Vault>,
}

impl Crew {
    pub fn new(http: Http, vault: Arc<Vault>) -> Arc<Crew> {
        Arc::new(Crew {
            http,
            list: tokio::sync::Mutex::new(List::load(&vault.root)),
            people: watch::channel(BTreeMap::new()).0,
            seats: Mutex::default(),
            adding: Mutex::default(),
            vault,
        })
    }

    pub fn folder(&self, id: u32) -> PathBuf {
        let root = &self.vault.root;
        if id == FIRST { root.clone() } else { root.join(ACCOUNTS).join(id.to_string()) }
    }

    pub fn start(self: &Arc<Self>) -> Result<()> {
        self.launch(FIRST)?;
        let found = fs::read_dir(self.vault.root.join(ACCOUNTS)).into_iter().flatten().flatten();
        let mut ids: Vec<u32> = found.filter_map(|f| f.file_name().to_str()?.parse().ok()).collect();
        ids.sort_unstable();
        ids.dedup();
        for id in ids.into_iter().filter(|id| *id > FIRST) {
            if let Err(e) = self.launch(id) {
                println!("Account {id} cannot be opened: {e}");
            }
        }
        Ok(())
    }

    fn launch(self: &Arc<Self>, id: u32) -> Result<()> {
        let (state, requests) = (watch::channel(String::new()).0, mpsc::channel(16));
        let beat = Arc::new(AtomicI64::new(now()));
        let miner = Miner::new(self.clone(), id, state.clone())?;
        let person = miner.person(now());
        self.people.send_modify(|all| {
            all.insert(id, person);
        });
        let task = tokio::spawn(miner.run(requests.1, beat.clone()));
        self.put(id, Seat { state, requests: requests.0, beat, task });
        Ok(())
    }

    fn seats(&self) -> MutexGuard<'_, BTreeMap<u32, Seat>> {
        self.seats.lock().expect("never held while something fails")
    }

    pub fn put(&self, id: u32, seat: Seat) {
        self.seats().insert(id, seat);
    }

    pub fn add(self: &Arc<Self>) -> Result<u32> {
        let _one = self.adding.lock().expect("never held while something fails");
        let used: Vec<(u32, bool)> = self.people.borrow().iter().map(|(id, p)| (*id, p.login.is_none())).collect();
        if let Some((free, _)) = used.iter().find(|(_, free)| *free) {
            return Ok(*free);
        }
        if used.len() >= MOST {
            return Err(Error::User(format!("{MOST} accounts are the most")));
        }
        let id = (FIRST..).find(|id| !self.folder(*id).exists()).expect("only a few are used");
        self.launch(id)?;
        Ok(id)
    }

    async fn remove(&self, id: u32) -> Result<()> {
        let Some(seat) = self.seats().remove(&id) else {
            return Ok(());
        };
        self.people.send_modify(|all| {
            all.remove(&id);
        });
        seat.task.abort();
        let _ = seat.task.await;
        Ok(fs::remove_dir_all(self.folder(id))?)
    }

    pub fn taken(&self, id: u32, user_id: &str) -> bool {
        self.people.borrow().iter().any(|(other, p)| *other != id && p.user_id.as_deref() == Some(user_id))
    }

    pub async fn tell(self: &Arc<Self>, id: u32, command: Command) -> Option<Reply> {
        let crew = self.clone();
        tokio::spawn(async move { crew.pass_on(id, command).await }).await.ok()?
    }

    async fn pass_on(&self, id: u32, command: Command) -> Option<Reply> {
        let requests = self.seats().get(&id)?.requests.clone();
        let leaves = id != FIRST && matches!(command, Command::SignOut);
        let (reply, answer) = oneshot::channel();
        requests.send(Request { command, reply }).await.ok()?;
        let answer = answer.await.ok()?;
        if leaves && answer.is_ok() {
            return Some(self.remove(id).await.map(|()| String::new()).map_err(|e| e.to_string()));
        }
        Some(answer)
    }

    pub async fn stop(&self) {
        let ids: Vec<u32> = self.seats().keys().copied().collect();
        let all = ids.into_iter().map(|id| self.pass_on(id, Command::Stop));
        let _ = timeout(GOODBYE, join_all(all)).await;
    }

    pub fn state(&self, id: u32) -> Option<watch::Receiver<String>> {
        let (seats, people) = (self.seats(), self.people.borrow());
        let gone = !seats.contains_key(&id) || people.get(&id).is_some_and(|p| p.empty);
        let other = people.iter().find(|(_, p)| gone && p.user_id.is_some()).map(|(other, _)| other);
        let seat = other.and_then(|other| seats.get(other)).or_else(|| seats.get(&id)).or_else(|| seats.get(&FIRST));
        seat.map(|seat| seat.state.subscribe())
    }

    pub fn quiet(&self, now: i64) -> i64 {
        self.seats().values().map(|seat| now - seat.beat.load(Ordering::Relaxed)).max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::tests::temp_dir;
    use crate::account::{Account, TV};
    use crate::fake::{Shared, TOKEN, World, serve};
    use crate::vault::tests::{KEY, files, holds};
    use serde_json::Value;
    use std::path::Path;

    fn account(dir: &Path, user_id: &str, login: &str) {
        let account = Account {
            client_id: TV.into(),
            access_token: TOKEN.into(),
            user_id: user_id.into(),
            login: login.into(),
            device_id: "DEVICE".into(),
        };
        account.save(&Vault::open(dir, None), dir).unwrap();
    }

    async fn open(dir: &Path) -> (Arc<Crew>, Shared) {
        let (crew, world) = seated(Vault::open(dir, None)).await;
        crew.start().unwrap();
        (crew, world)
    }

    async fn seated(vault: Arc<Vault>) -> (Arc<Crew>, Shared) {
        let mut world = World::new(now());
        world.campaign("rust", "Rust", 48, &[("r1", 15)]);
        world.channel("rust_one", "Rust");
        let world = Arc::new(Mutex::new(world));
        (Crew::new(Http::fake(serve(&world).await), vault), world)
    }

    async fn until(crew: &Crew, id: u32, right: impl Fn(&Value) -> bool) -> Value {
        let mut page = crew.state(id).unwrap();
        let found = async {
            loop {
                let state = serde_json::from_str(&page.borrow_and_update()).unwrap_or_default();
                if right(&state) {
                    return state;
                }
                page.changed().await.unwrap();
            }
        };
        tokio::time::timeout(Duration::from_secs(20), found).await.expect("the state comes")
    }

    #[tokio::test]
    async fn every_account_mines_on_its_own_with_one_question_for_the_list() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        account(&dir.join("accounts/2"), "43", "two");
        let (crew, world) = open(&dir).await;
        for (id, login) in [(1, "one"), (2, "two")] {
            let state = until(&crew, id, |s| s["current"]["channel"] == "rust_one").await;
            assert_eq!((state["seat"].as_u64(), state["account"]["login"].as_str()), (Some(id.into()), Some(login)));
        }
        assert_eq!(world.lock().unwrap().asked("twitch-alerts"), 1);
        crew.tell(2, Command::Pause { seconds: None }).await.unwrap().unwrap();
        until(&crew, 2, |s| s["paused"] == true).await;
        assert_eq!(until(&crew, 1, |_| true).await["paused"], false);
        let people = crew.people.borrow().clone();
        let shown: Vec<_> = people.values().map(|p| (p.login.as_deref().unwrap(), p.text.as_str())).collect();
        assert_eq!(shown, [("one", "Mining Rust"), ("two", "Paused")]);
    }

    #[tokio::test]
    async fn every_account_saves_its_statistics_at_a_stop() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        account(&dir.join("accounts/2"), "43", "two");
        let (crew, _world) = open(&dir).await;
        for id in [1, 2] {
            until(&crew, id, |s| s["current"]["channel"] == "rust_one").await;
        }
        let places = ["logs/stats.json", "accounts/2/logs/stats.json"].map(|name| dir.join(name));
        assert!(places.iter().all(|place| !place.exists()));
        crew.stop().await;
        assert!(places.iter().all(|place| place.exists()));
    }

    #[tokio::test]
    async fn an_account_that_does_not_answer_does_not_hold_the_stop() {
        let (state, (requests, _kept)) = (watch::channel(String::new()).0, mpsc::channel(1));
        let (crew, task) = (Crew::new(Http::new(), Vault::open(&temp_dir(), None)), tokio::spawn(async {}));
        crew.put(FIRST, Seat { state, requests, beat: Arc::default(), task });
        let start = tokio::time::Instant::now();
        crew.stop().await;
        assert_eq!(start.elapsed().as_secs(), GOODBYE.as_secs());
    }

    #[tokio::test]
    async fn with_a_key_old_logins_are_taken_over_and_only_that_key_mines_on() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        account(&dir.join("accounts/2"), "43", "two");
        for _ in 0..2 {
            let (crew, _world) = seated(Vault::open(&dir, Some(KEY))).await;
            crew.start().unwrap();
            for (id, login) in [(1, "one"), (2, "two")] {
                let state = until(&crew, id, |s| s["current"]["channel"] == "rust_one").await;
                assert_eq!(state["account"]["login"], login);
            }
            crew.seats().values().for_each(|seat| seat.task.abort());
            let saved = files(&dir);
            assert!(saved.len() >= 6, "{}", saved.len());
            for (name, body) in saved {
                let public = ["campaigns.", "rewards.", "badges."].iter().any(|list| name.contains(list));
                assert_eq!(body.starts_with(b"DROPSTER"), !public, "{name}");
                for private in [TOKEN, "DEVICE", "\"one\"", "\"two\"", "\"42\"", "\"43\""] {
                    assert!(!holds(&body, private), "{name} {private}");
                }
            }
        }
        let saved = files(&dir);
        let (crew, _world) = seated(Vault::open(&dir, None)).await;
        assert!(crew.start().is_err() && crew.add().is_err() && crew.people.borrow().is_empty());
        assert_eq!(files(&dir), saved);
    }

    #[tokio::test]
    async fn logins_in_the_places_from_before_mine_on_under_their_numbers() {
        for key in [None, Some(KEY)] {
            let dir = temp_dir();
            account(&dir, "42", "one");
            account(&dir.join("accounts/3"), "43", "two");
            for folder in [dir.clone(), dir.join("accounts/3")] {
                std::fs::rename(folder.join("config/account.json"), folder.join("account.json")).unwrap();
                std::fs::remove_dir(folder.join("config")).unwrap();
            }
            let vault = Vault::open(&dir, key);
            assert!(vault.closed.is_none() && vault.sorted);
            let (crew, _world) = seated(vault).await;
            crew.start().unwrap();
            for (id, login) in [(1, "one"), (3, "two")] {
                let state = until(&crew, id, |s| s["current"]["channel"] == "rust_one").await;
                assert_eq!(state["account"]["login"], login);
            }
            assert_eq!(crew.add().unwrap(), 2);
            crew.seats().values().for_each(|seat| seat.task.abort());
            let inside = |folder: &Path| -> Vec<String> {
                let mut names: Vec<String> =
                    std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
                names.sort();
                names
            };
            assert_eq!(inside(&dir), ["accounts", "cache", "config", "logs"]);
            assert_eq!(inside(&dir.join("accounts/3")), ["config", "logs"]);
        }
    }

    #[tokio::test]
    async fn an_account_is_added_kept_and_signed_out() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        let (crew, world) = open(&dir).await;
        until(&crew, 1, |s| s["current"].is_object()).await;
        assert_eq!((crew.add().unwrap(), crew.add().unwrap()), (2, 2));
        crew.tell(2, Command::SignIn).await.unwrap().unwrap();
        {
            let mut world = world.lock().unwrap();
            (world.confirmed, world.user) = (true, "43");
        }
        until(&crew, 2, |s| s["account"].is_object()).await;
        assert!(dir.join("accounts/2/config/account.json").exists());
        crew.tell(2, Command::SignOut).await.unwrap().unwrap();
        assert!(!dir.join("accounts/2").exists() && dir.join("config/account.json").exists());
        assert!(crew.tell(2, Command::Pause { seconds: None }).await.is_none());
        assert_eq!(crew.people.borrow().keys().copied().collect::<Vec<_>>(), [1]);
        assert!(until(&crew, 2, |_| true).await["seat"] == 1);
        crew.tell(1, Command::SignOut).await.unwrap().unwrap();
        assert!(dir.join("config/settings.json").exists());
        assert_eq!(crew.add().unwrap(), 1);
    }

    #[tokio::test]
    async fn the_same_account_is_not_added_twice() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        let (crew, world) = open(&dir).await;
        until(&crew, 1, |s| s["current"].is_object()).await;
        crew.add().unwrap();
        crew.tell(2, Command::SignIn).await.unwrap().unwrap();
        world.lock().unwrap().confirmed = true;
        let state = until(&crew, 2, |s| s["signed_out"].is_string()).await;
        assert!(state["account"].is_null() && state["signed_out"].as_str().unwrap().contains("already"));
        assert!(!dir.join("accounts/2/config/account.json").exists());
    }

    async fn soon<T>(what: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(4), what).await.expect("nothing waits for the list")
    }

    #[tokio::test]
    async fn nobody_waits_while_another_account_asks_for_the_list() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        let crew =
            Crew::new(Http::fake(serve(&Arc::new(Mutex::new(World::new(now())))).await), Vault::open(&dir, None));
        let asking = crew.list.lock().await;
        soon(async { crew.start().unwrap() }).await;
        soon(crew.tell(1, Command::Pause { seconds: None })).await.unwrap().unwrap();
        let both = soon(async { tokio::join!(async { crew.add() }, async { crew.add() }) }).await;
        assert_eq!((both.0.unwrap(), both.1.unwrap(), crew.seats().len()), (2, 2, 2));
        drop(asking);
    }

    #[tokio::test]
    async fn an_account_whose_login_ended_keeps_its_name_and_its_place() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        let lost = dir.join("accounts/2");
        std::fs::create_dir_all(&lost).unwrap();
        crate::vault::tests::put(lost.join("config/settings.json"), br#"{"login":"two","games":["Rust"]}"#).unwrap();
        let (crew, _world) = open(&dir).await;
        let state = until(&crew, 2, |s| s["seat"] == 2).await;
        assert!(state["signed_out"].as_str().unwrap().contains("ended the login") && state["account"].is_null());
        let two = crew.people.borrow()[&2].clone();
        assert_eq!((two.login.as_deref(), two.text.as_str(), two.empty), (Some("two"), "Sign in again", false));
        assert_eq!(crew.add().unwrap(), 3);
        crew.tell(2, Command::SignOut).await.unwrap().unwrap();
        assert!(!lost.exists());
        until(&crew, 1, |s| s["current"].is_object()).await;
        assert!(std::fs::read_to_string(dir.join("config/settings.json")).unwrap().contains("\"one\""));
    }

    #[tokio::test]
    async fn a_page_without_a_choice_opens_on_an_account_that_is_signed_in() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        account(&dir.join("accounts/2"), "43", "two");
        let (crew, _world) = open(&dir).await;
        until(&crew, 1, |s| s["current"].is_object()).await;
        until(&crew, 2, |s| s["current"].is_object()).await;
        crew.tell(1, Command::SignOut).await.unwrap().unwrap();
        for id in [1, 2, 7] {
            assert_eq!(until(&crew, id, |_| true).await["seat"], 2);
        }
    }

    #[tokio::test]
    async fn signing_out_is_finished_when_the_page_is_closed_meanwhile() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        account(&dir.join("accounts/2"), "43", "two");
        let (crew, _world) = open(&dir).await;
        until(&crew, 2, |s| s["current"].is_object()).await;
        assert!(tokio::time::timeout(Duration::ZERO, crew.tell(2, Command::SignOut)).await.is_err());
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !dir.join("accounts/2").exists() {
                return;
            }
        }
        panic!("the folder is still there");
    }

    #[tokio::test]
    async fn a_folder_that_cannot_be_used_does_not_stop_new_accounts() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        std::fs::create_dir_all(dir.join("accounts")).unwrap();
        std::fs::write(dir.join("accounts/2"), b"").unwrap();
        let (crew, _world) = open(&dir).await;
        assert_eq!(crew.add().unwrap(), 3);
    }

    #[tokio::test]
    async fn ten_accounts_are_the_most() {
        let dir = temp_dir();
        for id in 1..=10 {
            let place = if id == 1 { dir.clone() } else { dir.join(format!("accounts/{id}")) };
            account(&place, &id.to_string(), "someone");
        }
        let (crew, _world) = open(&dir).await;
        for id in 1..=10 {
            until(&crew, id, |s| s["account"].is_object()).await;
        }
        assert!(crew.add().unwrap_err().to_string().contains("10"));
    }
}

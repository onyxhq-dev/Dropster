use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::campaign::now;
use crate::error::{Error, Result};
use crate::http::Http;
use crate::miner::{Command, Miner, Reply, Request};
use crate::twitch::List;

pub const FIRST: u32 = 1;
const FOLDER: &str = "accounts";
const MOST: usize = 10;

#[derive(Clone, Default, PartialEq, Serialize)]
pub struct Person {
    pub login: Option<String>,
    #[serde(skip)]
    pub user_id: Option<String>,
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
    dir: PathBuf,
}

impl Crew {
    pub fn new(http: Http, dir: &Path) -> Arc<Crew> {
        Arc::new(Crew {
            http,
            list: tokio::sync::Mutex::new(List::load(dir)),
            people: watch::channel(BTreeMap::new()).0,
            seats: Mutex::default(),
            dir: dir.to_owned(),
        })
    }

    pub fn folder(&self, id: u32) -> PathBuf {
        if id == FIRST { self.dir.clone() } else { self.dir.join(FOLDER).join(id.to_string()) }
    }

    pub async fn start(self: &Arc<Self>) -> Result<()> {
        self.launch(FIRST).await?;
        let found = fs::read_dir(self.dir.join(FOLDER)).into_iter().flatten().flatten();
        let mut ids: Vec<u32> = found.filter_map(|f| f.file_name().to_str()?.parse().ok()).collect();
        ids.sort_unstable();
        for id in ids.into_iter().filter(|id| *id > FIRST) {
            if let Err(e) = self.launch(id).await {
                println!("Account {id} cannot be opened: {e}");
            }
        }
        Ok(())
    }

    async fn launch(self: &Arc<Self>, id: u32) -> Result<()> {
        let (state, requests) = (watch::channel(String::new()).0, mpsc::channel(16));
        let beat = Arc::new(AtomicI64::new(now()));
        let miner = Miner::new(self.clone(), id, state.clone()).await?;
        self.people.send_modify(|all| {
            all.insert(id, Person::default());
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

    pub async fn add(self: &Arc<Self>) -> Result<u32> {
        let used: Vec<(u32, bool)> = self.people.borrow().iter().map(|(id, p)| (*id, p.login.is_none())).collect();
        if let Some((free, _)) = used.iter().find(|(_, free)| *free) {
            return Ok(*free);
        }
        if used.len() >= MOST {
            return Err(Error::User(format!("{MOST} accounts are the most")));
        }
        let id = (FIRST..).find(|id| !used.iter().any(|(other, _)| other == id)).expect("only a few are used");
        self.launch(id).await?;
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

    pub async fn tell(&self, id: u32, command: Command) -> Option<Reply> {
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

    pub fn state(&self, id: u32) -> Option<watch::Receiver<String>> {
        let seats = self.seats();
        seats.get(&id).or_else(|| seats.get(&FIRST)).map(|seat| seat.state.subscribe())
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
    use serde_json::Value;
    use std::time::Duration;

    fn account(dir: &Path, user_id: &str, login: &str) {
        let account = Account {
            client_id: TV.into(),
            access_token: TOKEN.into(),
            user_id: user_id.into(),
            login: login.into(),
            device_id: "DEVICE".into(),
        };
        account.save(dir).unwrap();
    }

    async fn open(dir: &Path) -> (Arc<Crew>, Shared) {
        let mut world = World::new(now());
        world.campaign("rust", "Rust", 48, &[("r1", 15)]);
        world.channel("rust_one", "Rust");
        let world = Arc::new(Mutex::new(world));
        let crew = Crew::new(Http::fake(serve(&world).await), dir);
        crew.start().await.unwrap();
        (crew, world)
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
        assert_eq!(world.lock().unwrap().asked("dropsalerts"), 1);
        crew.tell(2, Command::Pause).await.unwrap().unwrap();
        until(&crew, 2, |s| s["paused"] == true).await;
        assert_eq!(until(&crew, 1, |_| true).await["paused"], false);
        let people = crew.people.borrow().clone();
        let shown: Vec<_> = people.values().map(|p| (p.login.as_deref().unwrap(), p.text.as_str())).collect();
        assert_eq!(shown, [("one", "Mining Rust"), ("two", "Paused")]);
    }

    #[tokio::test]
    async fn an_account_is_added_kept_and_signed_out() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        let (crew, world) = open(&dir).await;
        until(&crew, 1, |s| s["current"].is_object()).await;
        assert_eq!((crew.add().await.unwrap(), crew.add().await.unwrap()), (2, 2));
        crew.tell(2, Command::SignIn).await.unwrap().unwrap();
        {
            let mut world = world.lock().unwrap();
            (world.confirmed, world.user) = (true, "43");
        }
        until(&crew, 2, |s| s["account"].is_object()).await;
        assert!(dir.join("accounts/2/account.json").exists());
        crew.tell(2, Command::SignOut).await.unwrap().unwrap();
        assert!(!dir.join("accounts/2").exists() && dir.join("account.json").exists());
        assert!(crew.tell(2, Command::Pause).await.is_none());
        assert_eq!(crew.people.borrow().keys().copied().collect::<Vec<_>>(), [1]);
        assert!(until(&crew, 2, |_| true).await["seat"] == 1);
        crew.tell(1, Command::SignOut).await.unwrap().unwrap();
        assert!(dir.join("settings.json").exists());
        assert_eq!(crew.add().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn the_same_account_is_not_added_twice() {
        let dir = temp_dir();
        account(&dir, "42", "one");
        let (crew, world) = open(&dir).await;
        until(&crew, 1, |s| s["current"].is_object()).await;
        crew.add().await.unwrap();
        crew.tell(2, Command::SignIn).await.unwrap().unwrap();
        world.lock().unwrap().confirmed = true;
        let state = until(&crew, 2, |s| s["signed_out"].is_string()).await;
        assert!(state["account"].is_null() && state["signed_out"].as_str().unwrap().contains("already"));
        assert!(!dir.join("accounts/2/account.json").exists());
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
        assert!(crew.add().await.unwrap_err().to_string().contains("10"));
    }
}

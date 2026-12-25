use std::fs;
use std::io::Write;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::pbkdf2;

use crate::error::{Error, Result};

pub const ACCOUNTS: &str = "accounts";
const PRIVATE: [&str; 6] = [
    "config/account.json",
    "config/settings.json",
    "logs/activity.json",
    "logs/stats.json",
    "config/session.key",
    "config/password.hash",
];
const LISTS: [&str; 6] = [
    "cache/campaigns.json",
    "cache/campaigns.etag",
    "cache/rewards.json",
    "cache/rewards.etag",
    "cache/badges.json",
    "cache/badges.etag",
];
const SORTED: [&str; 2] = ["config", "logs"];
const TRIAL: &str = "trial";
const MARK: &[u8] = b"DROPSTER";
const VERSION: u8 = 1;
pub const SALT: usize = 16;
const HEAD: usize = MARK.len() + 1 + SALT;
const NONCE: usize = 12;
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const NO_KEY: &str = "DATA_KEY is not set, but the saved data is encrypted";
const WRONG_KEY: &str = "DATA_KEY does not fit the saved data";
pub const GUARDED: usize = 32;
const DOOR: [&str; 2] = ["config/password.hash", "config/session.key"];
const OPENS: &str = "and only PASSWORD in the settings of the container opens Dropster again";
const NOT_A_KEY: &str = "DATA_KEY is not a real key, make one with: openssl rand -base64 32";

pub struct Vault {
    pub root: PathBuf,
    pub closed: Option<String>,
    pub taken: Vec<String>,
    pub sorted: bool,
    pub stays: Vec<String>,
    key: Option<(RandomizedNonceKey, [u8; HEAD])>,
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut other = path.as_os_str().to_owned();
    other.push(end);
    other.into()
}

fn before(folder: &Path, name: &str) -> PathBuf {
    folder.join(Path::new(name).file_name().unwrap_or_default())
}

pub fn erase(folder: &Path, name: &str) -> Result<()> {
    for path in [before(folder, name), folder.join(name)] {
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

pub fn write_file(path: &Path, body: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = beside(path, ".tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&partial)?;
    file.write_all(body)?;
    file.sync_all()?;
    drop(file);
    Ok(fs::rename(&partial, path)?)
}

pub fn stretch(salt: &[u8], secret: &[u8]) -> [u8; 32] {
    let mut derived = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, ROUNDS, salt, secret, &mut derived);
    derived
}

impl Vault {
    pub fn open(root: &Path, key: Option<&str>) -> Arc<Vault> {
        Vault::open_for(root, key, true)
    }

    pub fn open_for(root: &Path, key: Option<&str>, owner: bool) -> Arc<Vault> {
        let mut vault =
            Vault { root: root.to_owned(), closed: None, taken: vec![], sorted: false, stays: vec![], key: None };
        let key = key.map(str::trim).filter(|k| !k.is_empty());
        let ready = vault.sort().and_then(|()| vault.unlock(key, owner)).and_then(|()| vault.try_out());
        vault.closed = ready.err().map(|e| e.to_string());
        Arc::new(vault)
    }

    pub fn encrypted(&self) -> bool {
        self.key.is_some()
    }

    fn try_out(&self) -> Result<()> {
        for folder in SORTED {
            let path = self.root.join(folder).join(TRIAL);
            write_file(&path, b"Dropster")?;
            fs::remove_file(path)?;
        }
        Ok(())
    }

    fn folders(&self) -> Vec<(PathBuf, bool)> {
        let more = fs::read_dir(self.root.join(ACCOUNTS))
            .into_iter()
            .flatten()
            .flatten()
            .map(|folder| (folder.path(), folder.file_name().to_string_lossy().parse::<u32>().is_ok()));
        std::iter::once((self.root.clone(), true)).chain(more).collect()
    }

    fn sort(&mut self) -> Result<()> {
        let sealed = |name| fs::read(self.root.join(name)).ok().filter(|body| body.starts_with(MARK));
        let known = PRIVATE.into_iter().find_map(sealed).map(|mut body| {
            body.truncate(HEAD);
            body
        });
        for (folder, _) in self.folders().iter().filter(|(_, numbered)| *numbered) {
            for name in PRIVATE {
                for end in ["", ".broken", ".tmp", ".broken.tmp"] {
                    self.shift(folder, &format!("{name}{end}"), Some(known.as_deref()))?;
                }
            }
        }
        for name in LISTS {
            let _ = self.shift(&self.root.clone(), name, None);
        }
        Ok(())
    }

    fn shift(&mut self, folder: &Path, name: &str, private: Option<Option<&[u8]>>) -> Result<()> {
        let (old, new) = (before(folder, name), folder.join(name));
        if !old.is_file() {
            return Ok(());
        }
        let other = |known| fs::read(&old).is_ok_and(|body| body.starts_with(MARK) && !body.starts_with(known));
        if private.is_some_and(|known| new.symlink_metadata().is_ok() || known.is_some_and(other)) {
            self.stays.push(self.place(&old));
            return Ok(());
        }
        let into = new.parent().unwrap_or(folder);
        fs::create_dir_all(into).and_then(|()| fs::rename(&old, &new)).map_err(|e| {
            Error::User(format!("{} in the data folder cannot be moved to {}: {e}", self.place(&old), self.place(into)))
        })?;
        self.sorted = true;
        Ok(())
    }

    fn unlock(&mut self, key: Option<&str>, owner: bool) -> Result<()> {
        let mut files = vec![];
        for (folder, numbered) in self.folders() {
            for name in PRIVATE {
                files.push((folder.join(name), true));
                if numbered {
                    files.push((before(&folder, name), false));
                }
            }
        }
        let (mut sealed, mut plain, mut aside) = (vec![], Vec::<(PathBuf, Vec<u8>)>::new(), false);
        for (path, kept) in
            files.iter().flat_map(|(path, kept)| [(path.clone(), *kept), (beside(path, ".broken"), false)])
        {
            if path.is_file() {
                let body = fs::read(&path)?;
                match (body.starts_with(MARK), kept) {
                    (true, true) => sealed.push((path, body)),
                    (false, _) => plain.push((path, body)),
                    (true, false) => aside = true,
                }
            }
        }
        let Some(key) = key else {
            return if sealed.is_empty() { Ok(()) } else { Err(Error::User(NO_KEY.into())) };
        };
        if sealed.is_empty()
            && !aside
            && !(key.len() >= 43 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=-_".contains(&b)))
        {
            return Err(Error::User(NOT_A_KEY.into()));
        }
        let mut head = [0; HEAD];
        let heads: Vec<&[u8]> =
            sealed.iter().filter_map(|(_, body)| body.get(..HEAD).filter(|head| head[MARK.len()] == VERSION)).collect();
        match heads.iter().rev().max_by_key(|head| heads.iter().filter(|other| other == head).count()) {
            Some(known) => head.copy_from_slice(known),
            None => {
                head[..MARK.len()].copy_from_slice(MARK);
                head[MARK.len()] = VERSION;
                getrandom::fill(&mut head[MARK.len() + 1..]).expect("the system has random numbers");
            }
        }
        let mut derived = stretch(&head[MARK.len() + 1..], key.as_bytes());
        let key = RandomizedNonceKey::new(&AES_256_GCM, &derived).expect("the key has the right length");
        derived.fill(0);
        self.key = Some((key, head));
        let bad: Vec<&PathBuf> =
            sealed.iter().filter(|(path, body)| self.unseal(path, body).is_err()).map(|f| &f.0).collect();
        match bad.first() {
            Some(_) if bad.len() == sealed.len() => return Err(Error::User(WRONG_KEY.into())),
            Some(path) => return Err(self.damaged(path)),
            None => {}
        }
        let [hash, door] = DOOR.map(|name| self.root.join(name));
        let readable = |path: &Path| plain.iter().any(|(other, _)| other == path);
        let others = sealed.iter().any(|(path, _)| *path != hash && *path != door);
        let guarded = sealed
            .iter()
            .filter(|(path, _)| *path == door)
            .any(|(path, body)| self.unseal(path, body).is_ok_and(|text| text.get(GUARDED) == Some(&1)));
        let put: Vec<&PathBuf> = [(&hash, !sealed.is_empty()), (&door, others)]
            .into_iter()
            .filter_map(|(path, counts)| (counts && readable(path)).then_some(path))
            .collect();
        let gone = [(&door, others), (&hash, guarded)].into_iter().find(|(path, counts)| *counts && !path.is_file());
        let wrong = put.first().map(|path| (*path, "is not encrypted")).or(gone.map(|(path, _)| (path, "is missing")));
        if let Some((path, what)) = wrong.filter(|_| !owner) {
            return Err(Error::User(format!("{} in the data folder {what} {OPENS}", self.place(path))));
        }
        for path in &put {
            fs::remove_file(path)?;
        }
        plain.retain(|(path, _)| !put.contains(&path));
        plain.sort_by_key(|(path, _)| [&hash, &door].iter().position(|first| *first == path).unwrap_or(DOOR.len()));
        for (path, body) in plain {
            self.write(&path, &body)?;
            self.taken.push(self.place(&path));
        }
        for partial in files.iter().flat_map(|(path, _)| [beside(path, ".tmp"), beside(path, ".broken.tmp")]) {
            if partial.is_file() {
                fs::remove_file(partial)?;
            }
        }
        Ok(())
    }

    fn parts<'a>(&self, path: &'a Path) -> Vec<std::borrow::Cow<'a, str>> {
        path.strip_prefix(&self.root).unwrap_or(path).iter().map(|part| part.to_string_lossy()).collect()
    }

    fn place(&self, path: &Path) -> String {
        self.parts(path).join("/")
    }

    fn role(&self, path: &Path) -> String {
        let mut parts = self.parts(path);
        if let Some(folder) = parts.len().checked_sub(2).filter(|at| SORTED.contains(&&*parts[*at])) {
            parts.remove(folder);
        }
        parts.join("/")
    }

    fn damaged(&self, path: &Path) -> Error {
        Error::User(format!("{} in the data folder is damaged", self.place(path)))
    }

    fn seal(&self, key: &RandomizedNonceKey, head: &[u8], path: &Path, body: &[u8]) -> Result<Vec<u8>> {
        let mut text = body.to_vec();
        let role = Aad::from([head, self.role(path).as_bytes()].concat());
        let nonce =
            key.seal_in_place_append_tag(role, &mut text).map_err(|_| Error::Io("this cannot be encrypted".into()))?;
        Ok([head, nonce.as_ref(), &text].concat())
    }

    fn unseal(&self, path: &Path, body: &[u8]) -> Result<Vec<u8>> {
        let parts = body.split_at_checked(HEAD).and_then(|(head, rest)| Some((head, rest.split_at_checked(NONCE)?)));
        let (Some((key, _)), Some((head, (nonce, text)))) = (&self.key, parts) else {
            return Err(self.damaged(path));
        };
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| self.damaged(path))?;
        let role = Aad::from([head, self.role(path).as_bytes()].concat());
        let mut text = text.to_vec();
        let length = key.open_in_place(nonce, role, &mut text).map_err(|_| self.damaged(path))?.len();
        text.truncate(length);
        Ok(text)
    }

    fn usable(&self) -> Result<()> {
        self.closed.as_ref().map_or(Ok(()), |text| Err(Error::User(text.clone())))
    }

    pub fn read(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        self.usable()?;
        let body = match fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            body => body?,
        };
        match &self.key {
            Some(_) => self.unseal(path, &body).map(Some),
            None if body.starts_with(MARK) => Err(Error::User(NO_KEY.into())),
            None => Ok(Some(body)),
        }
    }

    pub fn write(&self, path: &Path, body: &[u8]) -> Result<()> {
        self.usable()?;
        match &self.key {
            Some((key, head)) => write_file(path, &self.seal(key, head, path, body)?),
            None => write_file(path, body),
        }
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        self.usable()?;
        erase(&self.root, name)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::account::tests::temp_dir;

    pub(crate) const KEY: &str = "2VZFEjwukaUUFOfReX2VWKJ/AG14ZMf6qZeGncgdYXg=";
    const OTHER: &str = "e21df8190b75608b67a5dac0561a591f4a5d1dd82bad62eb6d745d911313675d";
    const LONGER: &str = "LoREL5RrMtEv7uA2cidWjotKX2QvM/hFwa11NLUvVJDOJuyS9QI9qPEOCQ1nDAvk";
    const WEAK: [&str; 4] = [
        "short key",
        "a long text with spaces that is no key from openssl",
        "0123456789abcdef0123456789abcdef0123456789",
        "0123456789abcdef0123456789abcdef0123456789!!",
    ];

    fn sealed_with(dir: &Path, text: &str) -> Vault {
        salted(dir, text, 7)
    }

    fn salted(dir: &Path, text: &str, salt: u8) -> Vault {
        let mut head = [salt; HEAD];
        head[..MARK.len()].copy_from_slice(MARK);
        head[MARK.len()] = VERSION;
        let key = RandomizedNonceKey::new(&AES_256_GCM, &stretch(&head[MARK.len() + 1..], text.as_bytes())).unwrap();
        Vault {
            root: dir.to_owned(),
            closed: None,
            taken: vec![],
            sorted: false,
            stays: vec![],
            key: Some((key, head)),
        }
    }

    pub(crate) fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut found = vec![];
        for path in fs::read_dir(dir).unwrap().flatten().map(|entry| entry.path()) {
            if path.is_dir() {
                found.extend(files(&path));
            } else {
                found.push((path.display().to_string().replace('\\', "/"), fs::read(&path).unwrap()));
            }
        }
        found.sort();
        found
    }

    pub(crate) fn put(path: impl AsRef<Path>, body: impl AsRef<[u8]>) -> std::io::Result<()> {
        fs::create_dir_all(path.as_ref().parent().unwrap())?;
        fs::write(path, body)
    }

    pub(crate) fn holds(body: &[u8], text: &str) -> bool {
        body.windows(text.len()).any(|part| part == text.as_bytes())
    }

    #[test]
    fn a_data_folder_that_cannot_be_written_closes_dropster() {
        let dir = temp_dir();
        for (name, key) in [("config", None), ("logs", None), ("logs", Some(KEY))] {
            let root = dir.join(format!("{name}{}", key.is_some()));
            put(root.join(name), b"a file and no folder").unwrap();
            let vault = Vault::open(&root, key);
            assert!(vault.closed.as_ref().is_some_and(|text| text.starts_with("data folder: ")), "{:?}", vault.closed);
            assert!(vault.write(&root.join("cache/x"), b"{}").is_err());
        }
        let vault = Vault::open(&dir.join("fine"), None);
        assert!(vault.closed.is_none() && files(&dir.join("fine")).is_empty());
    }

    #[test]
    fn without_a_key_the_files_stay_as_they_are() {
        let dir = temp_dir();
        let file = dir.join("config/settings.json");
        let vault = Vault::open(&dir, None);
        assert!(vault.closed.is_none() && !vault.encrypted());
        vault.write(&file, b"{}").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"{}");
        assert_eq!(vault.read(&file).unwrap().unwrap(), b"{}");
        assert!(vault.read(&dir.join("logs/stats.json")).unwrap().is_none());
        vault.remove("config/settings.json").unwrap();
        vault.remove("config/settings.json").unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn with_a_key_the_data_is_only_read_with_that_key() {
        let dir = temp_dir();
        let file = dir.join("accounts/2/config/account.json");
        let vault = Vault::open(&dir, Some(KEY));
        assert!(vault.closed.is_none() && vault.encrypted());
        vault.write(&file, b"the login").unwrap();
        let first = fs::read(&file).unwrap();
        vault.write(&file, b"the login").unwrap();
        let saved = files(&dir);
        assert_eq!(saved.len(), 1);
        assert!(saved[0].1.starts_with(MARK) && !holds(&saved[0].1, "the login") && saved[0].1 != first);
        assert_eq!(Vault::open(&dir, Some(KEY)).read(&file).unwrap().unwrap(), b"the login");
        for (key, text) in [(None, "not set"), (Some(OTHER), "does not fit"), (Some("short key"), "does not fit")] {
            let vault = Vault::open(&dir, key);
            let closed = vault.closed.clone().unwrap_or_default();
            assert!(closed.contains(text) && !closed.contains(key.unwrap_or(KEY)), "{closed}");
            assert!(vault.read(&file).is_err() && vault.write(&file, b"new").is_err());
            assert!(vault.write(&dir.join("config/settings.json"), b"new").is_err());
            assert!(vault.remove("accounts/2/config/account.json").is_err());
            assert_eq!(files(&dir), saved);
        }
        assert_eq!(Vault::open(&dir, Some(KEY)).read(&file).unwrap().unwrap(), b"the login");
    }

    #[test]
    fn a_key_from_openssl_is_taken() {
        for key in [KEY, OTHER, LONGER, &KEY[..43]] {
            let dir = temp_dir();
            put(dir.join("config/account.json"), b"SECRET login").unwrap();
            let vault = Vault::open(&dir, Some(key));
            assert!(vault.closed.is_none() && vault.encrypted(), "{key}");
            assert!(!holds(&fs::read(dir.join("config/account.json")).unwrap(), "SECRET"));
        }
    }

    #[test]
    fn a_text_that_is_no_key_is_refused_and_nothing_is_changed() {
        for key in WEAK {
            let empty = temp_dir();
            let vault = Vault::open(&empty, Some(key));
            assert_eq!(vault.closed.as_deref(), Some(NOT_A_KEY));
            assert!(!vault.encrypted() && vault.write(&empty.join("config/settings.json"), b"{}").is_err());
            assert!(files(&empty).is_empty());
            let dir = temp_dir();
            put(dir.join("config/account.json"), b"SECRET login").unwrap();
            put(dir.join("config/settings.json.broken"), b"SECRET games").unwrap();
            put(dir.join("logs/stats.json.tmp"), b"SECRET half").unwrap();
            let saved = files(&dir);
            let vault = Vault::open(&dir, Some(key));
            assert_eq!(
                vault.closed.as_deref(),
                Some("DATA_KEY is not a real key, make one with: openssl rand -base64 32")
            );
            assert!(vault.read(&dir.join("config/account.json")).is_err() && vault.taken.is_empty());
            assert_eq!(files(&dir), saved);
        }
    }

    #[test]
    fn data_that_was_encrypted_with_any_text_still_opens_with_it() {
        for key in WEAK {
            let dir = temp_dir();
            let (account, settings) = (dir.join("config/account.json"), dir.join("config/settings.json"));
            sealed_with(&dir, key).write(&account, b"the login").unwrap();
            put(&settings, b"SECRET games").unwrap();
            let saved = files(&dir);
            for wrong in [KEY, "short one", "another text with spaces that is no key from openssl"] {
                let closed = Vault::open(&dir, Some(wrong)).closed.clone().unwrap_or_default();
                assert!(closed == WRONG_KEY && !closed.contains(wrong), "{closed}");
                assert_eq!(files(&dir), saved);
            }
            let aside = dir.join("config/account.json.broken");
            fs::rename(&account, &aside).unwrap();
            let vault = Vault::open(&dir, Some(key));
            assert!(vault.closed.is_none() && vault.encrypted(), "{:?}", vault.closed);
            assert_eq!(vault.read(&settings).unwrap().unwrap(), b"SECRET games");
            for name in ["config/settings.json", "config/session.key"] {
                let _ = fs::remove_file(dir.join(name));
            }
            put(&settings, b"SECRET games").unwrap();
            fs::rename(&aside, &account).unwrap();
            let vault = Vault::open(&dir, Some(key));
            assert!(vault.closed.is_none() && vault.encrypted(), "{:?}", vault.closed);
            assert_eq!(vault.read(&account).unwrap().unwrap(), b"the login");
            assert_eq!(vault.read(&settings).unwrap().unwrap(), b"SECRET games");
            assert!(!holds(&fs::read(&settings).unwrap(), "SECRET"));
        }
    }

    #[test]
    fn old_files_are_taken_over_and_no_readable_copy_stays() {
        let dir = temp_dir();
        fs::create_dir_all(dir.join("accounts/2")).unwrap();
        let old = [
            "config/account.json",
            "config/settings.json",
            "logs/activity.json",
            "logs/stats.json",
            "config/session.key",
            "config/password.hash",
            "config/settings.json.broken",
            "accounts/2/config/account.json",
            "accounts/2/logs/activity.json.broken",
        ];
        for name in old {
            put(dir.join(name), format!("SECRET {name}")).unwrap();
        }
        put(dir.join("config/account.json.tmp"), b"SECRET half").unwrap();
        put(dir.join("accounts/2/logs/stats.json.tmp"), b"SECRET half").unwrap();
        put(dir.join("cache/campaigns.json"), b"public").unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
        let saved = files(&dir);
        assert_eq!(saved.len(), old.len() + 1);
        for (name, body) in &saved {
            assert_eq!(body.starts_with(MARK), !name.ends_with("cache/campaigns.json"), "{name}");
            assert!(!holds(body, "SECRET"), "{name}");
        }
        assert_eq!(fs::read(dir.join("cache/campaigns.json")).unwrap(), b"public");
        let vault = Vault::open(&dir, Some(KEY));
        for name in old {
            assert_eq!(vault.read(&dir.join(name)).unwrap().unwrap(), format!("SECRET {name}").as_bytes());
        }
        assert_eq!(files(&dir), saved);
    }

    #[test]
    fn a_take_over_that_stopped_in_the_middle_goes_on() {
        let dir = temp_dir();
        let (account, settings) = (dir.join("config/account.json"), dir.join("config/settings.json"));
        put(&account, b"SECRET login").unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
        put(&settings, b"SECRET games").unwrap();
        put(dir.join("config/settings.json.tmp"), b"DROPSTER half a file").unwrap();
        let saved = files(&dir);
        assert!(Vault::open(&dir, Some(OTHER)).closed.is_some());
        assert_eq!(files(&dir), saved);
        let vault = Vault::open(&dir, Some(KEY));
        assert_eq!(vault.closed, None);
        assert_eq!(vault.read(&account).unwrap().unwrap(), b"SECRET login");
        assert_eq!(vault.read(&settings).unwrap().unwrap(), b"SECRET games");
        let saved = files(&dir);
        assert!(saved.len() == 2 && saved.iter().all(|(_, body)| body.starts_with(MARK) && !holds(body, "SECRET")));
    }

    #[test]
    fn a_swapped_or_changed_file_is_not_read_and_not_touched() {
        let dir = temp_dir();
        let (two, three) = (dir.join("accounts/2/config/account.json"), dir.join("accounts/3/config/account.json"));
        let vault = Vault::open(&dir, Some(KEY));
        vault.write(&dir.join("config/settings.json"), b"{}").unwrap();
        vault.write(&two, b"two").unwrap();
        vault.write(&three, b"three").unwrap();
        let (right, other) = (fs::read(&two).unwrap(), fs::read(&three).unwrap());
        let mut changed = right.clone();
        *changed.last_mut().unwrap() ^= 1;
        let mut renamed = right.clone();
        renamed[MARK.len()] = 2;
        for wrong in [&other[..], &changed, &renamed, &right[..right.len() - 1], &right[..30], MARK] {
            put(&two, wrong).unwrap();
            let saved = files(&dir);
            let vault = Vault::open(&dir, Some(KEY));
            let closed = vault.closed.clone().unwrap_or_default();
            assert!(closed.contains("accounts/2/config/account.json") && closed.contains("damaged"), "{closed}");
            assert!(vault.read(&two).is_err() && vault.read(&three).is_err());
            assert_eq!(files(&dir), saved);
        }
        put(&two, &right).unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).read(&two).unwrap().unwrap(), b"two");
    }

    #[test]
    fn one_file_with_another_salt_is_named_and_the_key_still_fits() {
        let dir = temp_dir();
        let (account, settings, stats) =
            (dir.join("config/account.json"), dir.join("config/settings.json"), dir.join("logs/stats.json"));
        let vault = Vault::open(&dir, Some(KEY));
        for path in [&account, &settings, &stats] {
            vault.write(path, b"kept").unwrap();
        }
        let right = fs::read(&account).unwrap();
        let mut flipped = right.clone();
        flipped[MARK.len() + 1] ^= 1;
        let mut forged = right[..HEAD + NONCE + 16].to_vec();
        forged[MARK.len() + 1..HEAD].fill(0);
        let other = temp_dir();
        Vault::open(&other, Some(KEY)).write(&other.join("config/account.json"), b"kept").unwrap();
        for wrong in [flipped, forged, fs::read(other.join("config/account.json")).unwrap()] {
            put(&account, wrong).unwrap();
            let saved = files(&dir);
            assert_eq!(
                Vault::open(&dir, Some(KEY)).closed.as_deref(),
                Some("config/account.json in the data folder is damaged")
            );
            assert_eq!(Vault::open(&dir, Some(OTHER)).closed.as_deref(), Some(WRONG_KEY));
            assert_eq!(files(&dir), saved);
        }
        put(&account, &right).unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
    }

    #[test]
    fn spaces_around_the_key_do_not_count() {
        let dir = temp_dir();
        let file = dir.join("config/settings.json");
        Vault::open(&dir, Some(KEY)).write(&file, b"{}").unwrap();
        let vault = Vault::open(&dir, Some(&format!(" {KEY} \n")));
        assert_eq!(vault.closed, None);
        assert_eq!(vault.read(&file).unwrap().unwrap(), b"{}");
        assert_eq!(Vault::open(&dir, Some("  ")).closed.as_deref(), Some(NO_KEY));
        let empty = Vault::open(&temp_dir(), Some(" "));
        assert!(empty.closed.is_none() && !empty.encrypted());
        assert_eq!(Vault::open(&temp_dir(), Some(&format!("{}  ", &KEY[..42]))).closed.as_deref(), Some(NOT_A_KEY));
    }

    #[test]
    fn a_readable_file_that_is_taken_over_is_named() {
        let dir = temp_dir();
        let vault = Vault::open(&dir, Some(KEY));
        vault.write(&dir.join("config/account.json"), b"mine").unwrap();
        assert!(vault.taken.is_empty());
        fs::create_dir_all(dir.join("accounts/2")).unwrap();
        put(dir.join("config/settings.json"), b"put there").unwrap();
        put(dir.join("accounts/2/config/session.key.broken"), b"put there").unwrap();
        assert_eq!(
            Vault::open(&dir, Some(KEY)).taken,
            ["config/settings.json", "accounts/2/config/session.key.broken"]
        );
        assert!(Vault::open(&dir, Some(KEY)).taken.is_empty());
        put(dir.join("logs/stats.json"), b"put there").unwrap();
        assert!(Vault::open(&dir, Some(OTHER)).taken.is_empty());
        assert!(Vault::open(&dir, None).taken.is_empty());
    }

    fn says(vault: &Vault, name: &str, what: &str) -> bool {
        let text = format!("{name} in the data folder {what} {OPENS}");
        vault.closed.as_deref() == Some(&*text)
    }

    #[test]
    fn a_readable_door_file_next_to_encrypted_ones_keeps_the_vault_closed() {
        for (name, at) in DOOR.into_iter().flat_map(|name| [(name, name), (name, &name["config/".len()..])]) {
            let dir = temp_dir();
            let vault = Vault::open(&dir, Some(KEY));
            for file in ["config/settings.json", DOOR[0], DOOR[1]] {
                vault.write(&dir.join(file), b"mine").unwrap();
            }
            fs::remove_file(dir.join(name)).unwrap();
            put(dir.join(at), b"put there").unwrap();
            let closed = Vault::open_for(&dir, Some(KEY), false);
            assert!(says(&closed, name, "is not encrypted") && closed.taken.is_empty(), "{:?}", closed.closed);
            assert_eq!(fs::read(dir.join(name)).unwrap(), b"put there");
            assert!(Vault::open_for(&dir, Some(KEY), false).closed.is_some());
            let owner = Vault::open_for(&dir, Some(KEY), true);
            assert!(owner.closed.is_none() && owner.taken.is_empty() && !dir.join(name).exists(), "{name}");
            assert_eq!(owner.read(&dir.join("config/settings.json")).unwrap().unwrap(), b"mine");
        }
    }

    #[test]
    fn a_door_file_that_is_gone_keeps_the_vault_closed() {
        let dir = temp_dir();
        let (hash, door, settings) = (dir.join(DOOR[0]), dir.join(DOOR[1]), dir.join("config/settings.json"));
        let mut marked = [7; GUARDED + 1];
        let strict = || Vault::open_for(&dir, Some(KEY), false);
        let vault = Vault::open(&dir, Some(KEY));
        vault.write(&settings, b"mine").unwrap();
        assert!(says(&strict(), DOOR[1], "is missing"));
        for (mark, closed) in [(1, true), (0, false), (2, false)] {
            marked[GUARDED] = mark;
            vault.write(&door, &marked).unwrap();
            assert_eq!(says(&strict(), DOOR[0], "is missing"), closed, "{mark}");
            assert_eq!(strict().closed.is_some(), closed, "{mark}");
        }
        vault.write(&door, &marked[..GUARDED]).unwrap();
        assert_eq!(strict().closed, None);
        marked[GUARDED] = 1;
        vault.write(&door, &marked).unwrap();
        fs::remove_file(&settings).unwrap();
        assert!(says(&strict(), DOOR[0], "is missing"));
        let saved = files(&dir);
        assert_eq!(Vault::open_for(&dir, Some(KEY), true).closed, None);
        assert_eq!(files(&dir), saved);
        vault.write(&hash, b"mine").unwrap();
        assert_eq!(strict().closed, None);
        fs::rename(&hash, dir.join("config/password.hash.old")).unwrap();
        assert!(says(&strict(), DOOR[0], "is missing"));
        let plain = temp_dir();
        put(plain.join(DOOR[1]), marked).unwrap();
        put(plain.join("config/settings.json"), b"mine").unwrap();
        assert_eq!(Vault::open_for(&plain, None, false).closed, None);
        assert_eq!(Vault::open_for(&plain, Some(KEY), false).closed, None);
    }

    #[test]
    fn a_first_encryption_that_stopped_anywhere_still_opens() {
        let order = [DOOR[0], DOOR[1], "config/account.json", "config/settings.json", "logs/stats.json"];
        for done in 0..=order.len() {
            let dir = temp_dir();
            for name in order {
                put(dir.join(name), format!("SECRET {name}")).unwrap();
            }
            let before = sealed_with(&dir, KEY);
            for name in &order[..done] {
                before.write(&dir.join(name), format!("SECRET {name}").as_bytes()).unwrap();
            }
            let vault = Vault::open_for(&dir, Some(KEY), false);
            assert_eq!(vault.closed, None, "{done}");
            assert_eq!(vault.taken, order[done..], "{done}");
            for name in order {
                assert_eq!(vault.read(&dir.join(name)).unwrap().unwrap(), format!("SECRET {name}").as_bytes());
                assert!(fs::read(dir.join(name)).unwrap().starts_with(MARK));
            }
        }
    }

    const OLD: [&str; 12] = [
        "account.json",
        "settings.json",
        "activity.json",
        "stats.json",
        "session.key",
        "password.hash",
        "settings.json.broken",
        "accounts/2/account.json",
        "accounts/2/settings.json",
        "accounts/2/activity.json",
        "accounts/2/stats.json",
        "accounts/2/activity.json.broken",
    ];
    const LISTS_BEFORE: [&str; 6] =
        ["campaigns.json", "campaigns.etag", "rewards.json", "rewards.etag", "badges.json", "badges.etag"];

    fn sealed_as(vault: &Vault, name: &str, body: &[u8]) -> Vec<u8> {
        let (key, head) = vault.key.as_ref().unwrap();
        let mut text = body.to_vec();
        let role = Aad::from([&head[..], name.as_bytes()].concat());
        let nonce = key.seal_in_place_append_tag(role, &mut text).unwrap();
        [&head[..], nonce.as_ref(), &text].concat()
    }

    fn from_before(dir: &Path, key: Option<&str>) {
        fs::create_dir_all(dir.join("accounts/2")).unwrap();
        let vault = key.map(|key| sealed_with(dir, key));
        for name in OLD {
            let body = format!("SECRET {name}").into_bytes();
            put(dir.join(name), vault.as_ref().map_or(body.clone(), |v| sealed_as(v, name, &body))).unwrap();
        }
        for name in LISTS_BEFORE {
            put(dir.join(name), format!("public {name}")).unwrap();
        }
    }

    fn place(name: &str) -> String {
        let (folder, file) = name.rsplit_once('/').map_or(("", name), |(folder, file)| (folder, file));
        let sort = match file.split('.').next().unwrap() {
            "activity" | "stats" => "logs",
            "campaigns" | "rewards" | "badges" => "cache",
            _ => "config",
        };
        if folder.is_empty() { format!("{sort}/{file}") } else { format!("{folder}/{sort}/{file}") }
    }

    fn sorted(mut saved: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
        for (name, _) in &mut saved {
            *name = place(name);
        }
        saved.sort();
        saved
    }

    fn reads_the_same(vault: &Vault, dir: &Path) {
        for name in OLD {
            assert_eq!(vault.read(&dir.join(place(name))).unwrap().unwrap(), format!("SECRET {name}").as_bytes());
        }
    }

    #[test]
    fn the_names_from_before_are_sorted_into_the_folders() {
        assert_eq!(place("settings.json.broken"), "config/settings.json.broken");
        assert_eq!(place("accounts/2/stats.json"), "accounts/2/logs/stats.json");
        assert_eq!(place("C:/data/x/badges.etag"), "C:/data/x/cache/badges.etag");
    }

    #[test]
    fn a_folder_from_before_is_sorted_and_reads_the_same() {
        for key in [None, Some(KEY), Some(WEAK[0])] {
            let dir = temp_dir();
            from_before(&dir, key);
            let wanted = sorted(files(&dir));
            assert_eq!(wanted.len(), OLD.len() + LISTS_BEFORE.len());
            let vault = Vault::open(&dir, key);
            assert_eq!(vault.closed, None);
            assert!(vault.sorted && vault.stays.is_empty() && vault.taken.is_empty());
            assert_eq!(files(&dir), wanted);
            reads_the_same(&vault, &dir);
            let again = Vault::open(&dir, key);
            assert!(again.closed.is_none() && !again.sorted && again.stays.is_empty() && again.taken.is_empty());
            assert_eq!(files(&dir), wanted);
            reads_the_same(&again, &dir);
        }
    }

    #[test]
    fn a_readable_folder_from_before_is_sorted_and_then_encrypted() {
        let dir = temp_dir();
        from_before(&dir, None);
        let wanted = sorted(files(&dir));
        let vault = Vault::open(&dir, Some(KEY));
        assert!(vault.closed.is_none() && vault.sorted && vault.stays.is_empty());
        assert_eq!(vault.taken.len(), OLD.len());
        assert!(vault.taken.contains(&"accounts/2/logs/activity.json.broken".to_owned()), "{:?}", vault.taken);
        let saved = files(&dir);
        assert_eq!(saved.len(), wanted.len());
        for ((name, body), (place, before)) in saved.iter().zip(&wanted) {
            assert_eq!(name, place);
            assert_eq!(body.starts_with(MARK), !name.contains("/cache/"), "{name}");
            assert!(!holds(body, "SECRET") && (body == before) == name.contains("/cache/"), "{name}");
        }
        let again = Vault::open(&dir, Some(KEY));
        assert!(again.closed.is_none() && !again.sorted && again.taken.is_empty());
        reads_the_same(&again, &dir);
        assert_eq!(files(&dir), saved);
    }

    #[test]
    fn a_missing_or_wrong_key_still_sorts_and_changes_no_file() {
        for (key, text) in [(None, NO_KEY), (Some(OTHER), WRONG_KEY), (Some(WEAK[0]), WRONG_KEY)] {
            let dir = temp_dir();
            from_before(&dir, Some(KEY));
            let wanted = sorted(files(&dir));
            let vault = Vault::open(&dir, key);
            assert_eq!(vault.closed.as_deref(), Some(text));
            assert!(vault.sorted && vault.stays.is_empty() && vault.taken.is_empty());
            assert!(vault.read(&dir.join("config/account.json")).is_err());
            assert_eq!(files(&dir), wanted);
            let again = Vault::open(&dir, key);
            assert!(again.closed.as_deref() == Some(text) && !again.sorted);
            assert_eq!(files(&dir), wanted);
            let right = Vault::open(&dir, Some(KEY));
            assert!(right.closed.is_none() && !right.sorted && right.taken.is_empty());
            reads_the_same(&right, &dir);
            assert_eq!(files(&dir), wanted);
        }
    }

    #[test]
    fn sorting_that_stopped_in_the_middle_goes_on() {
        for key in [None, Some(KEY)] {
            let dir = temp_dir();
            from_before(&dir, key);
            let wanted = sorted(files(&dir));
            for name in
                ["settings.json", "stats.json", "accounts/2/account.json", "rewards.etag", "settings.json.broken"]
            {
                let new = dir.join(place(name));
                fs::create_dir_all(new.parent().unwrap()).unwrap();
                fs::rename(dir.join(name), new).unwrap();
            }
            let vault = Vault::open(&dir, key);
            assert!(vault.closed.is_none() && vault.sorted && vault.stays.is_empty());
            assert_eq!(files(&dir), wanted);
            reads_the_same(&vault, &dir);
        }
    }

    #[test]
    fn a_file_that_is_in_both_places_stays_and_is_named() {
        let dir = temp_dir();
        for name in ["settings.json", "accounts/2/stats.json", "accounts/2/account.json.broken"] {
            for (path, body) in [(dir.join(name), "before"), (dir.join(place(name)), "now")] {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                put(path, body).unwrap();
            }
        }
        let saved = files(&dir);
        for _ in 0..2 {
            let vault = Vault::open(&dir, None);
            assert!(vault.closed.is_none() && !vault.sorted);
            assert_eq!(vault.stays, ["settings.json", "accounts/2/account.json.broken", "accounts/2/stats.json"]);
            assert_eq!(vault.read(&dir.join("config/settings.json")).unwrap().unwrap(), b"now");
            assert_eq!(files(&dir), saved);
        }
        put(dir.join("account.json"), b"SECRET login").unwrap();
        let vault = Vault::open(&dir, Some(KEY));
        assert!(vault.closed.is_none() && vault.sorted && vault.stays.len() == 3);
        assert_eq!(vault.read(&dir.join("config/account.json")).unwrap().unwrap(), b"SECRET login");
        assert_eq!(vault.read(&dir.join("config/settings.json")).unwrap().unwrap(), b"now");
        assert_eq!(vault.read(&dir.join("settings.json")).unwrap().unwrap(), b"before");
        assert!(vault.taken.contains(&"settings.json".to_owned()) && files(&dir).iter().all(|f| f.1.starts_with(MARK)));
    }

    fn visit(dir: &Path, key: Option<&str>, added: u32) -> Vec<(PathBuf, Vec<u8>)> {
        let vault = key.map(|key| salted(dir, key, 9));
        let mut names: Vec<String> = OLD.map(str::to_owned).into();
        for id in 3..3 + added {
            names.extend(["account.json", "settings.json", "stats.json"].map(|file| format!("accounts/{id}/{file}")));
        }
        let mut written = vec![];
        for name in names {
            let body = format!("SECRET visit {name}").into_bytes();
            let body = vault.as_ref().map_or(body.clone(), |v| sealed_as(v, &name, &body));
            put(dir.join(&name), &body).unwrap();
            written.push((dir.join(&name), body));
        }
        for name in LISTS_BEFORE {
            put(dir.join(name), format!("visit {name}")).unwrap();
        }
        written
    }

    fn lists_are_from_the_visit(dir: &Path) {
        for name in LISTS_BEFORE {
            assert_eq!(fs::read(dir.join("cache").join(name)).unwrap(), format!("visit {name}").as_bytes());
            assert!(!dir.join(name).exists(), "{name}");
        }
    }

    #[test]
    fn a_visit_to_an_older_version_with_a_key_leaves_the_vault_as_it_was() {
        for added in [0, 1, 3] {
            let dir = temp_dir();
            from_before(&dir, Some(KEY));
            assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
            let visited = visit(&dir, Some(KEY), added);
            let vault = Vault::open(&dir, Some(KEY));
            assert_eq!(vault.closed, None, "{added}");
            assert!(vault.taken.is_empty() && vault.stays.len() == visited.len(), "{:?}", vault.stays);
            assert!(vault.stays.contains(&format!("accounts/{}/account.json", 2 + added)), "{:?}", vault.stays);
            reads_the_same(&vault, &dir);
            lists_are_from_the_visit(&dir);
            let saved = files(&dir);
            for (path, body) in &visited {
                assert_eq!(&fs::read(path).unwrap(), body, "{}", path.display());
            }
            assert_eq!(Vault::open(&dir, Some(OTHER)).closed.as_deref(), Some(WRONG_KEY));
            let again = Vault::open(&dir, Some(KEY));
            assert!(again.closed.is_none() && !again.sorted && again.taken.is_empty());
            assert_eq!(again.stays.len(), visited.len());
            reads_the_same(&again, &dir);
            assert_eq!(files(&dir), saved);
        }
    }

    #[test]
    fn a_visit_without_a_key_leaves_the_files_from_before_in_use() {
        let dir = temp_dir();
        from_before(&dir, None);
        assert_eq!(Vault::open(&dir, None).closed, None);
        let visited = visit(&dir, None, 1);
        let vault = Vault::open(&dir, None);
        assert!(vault.closed.is_none() && vault.taken.is_empty());
        assert_eq!(vault.stays.len(), OLD.len());
        assert!(vault.stays.contains(&"accounts/2/stats.json".to_owned()), "{:?}", vault.stays);
        reads_the_same(&vault, &dir);
        lists_are_from_the_visit(&dir);
        for (path, body) in visited.iter().filter(|(path, _)| path.exists()) {
            assert_eq!(&fs::read(path).unwrap(), body);
        }
        assert_eq!(
            vault.read(&dir.join("accounts/3/config/account.json")).unwrap().unwrap(),
            b"SECRET visit accounts/3/account.json"
        );
        let saved = files(&dir);
        let again = Vault::open(&dir, None);
        assert!(again.closed.is_none() && !again.sorted && again.stays.len() == OLD.len());
        assert_eq!(files(&dir), saved);
    }

    #[test]
    fn after_a_visit_without_a_key_a_key_leaves_nothing_readable() {
        let dir = temp_dir();
        from_before(&dir, None);
        assert_eq!(Vault::open(&dir, None).closed, None);
        visit(&dir, None, 1);
        for name in ["settings.json.tmp", "accounts/2/account.json.broken.tmp"] {
            put(dir.join(name), b"SECRET half").unwrap();
            put(dir.join(place(name)), b"SECRET half").unwrap();
        }
        let vault = Vault::open(&dir, Some(KEY));
        assert_eq!(vault.closed, None);
        for name in ["settings.json", "settings.json.broken", "accounts/2/activity.json.broken", "config/settings.json"]
        {
            assert!(vault.taken.contains(&name.to_owned()), "{name} {:?}", vault.taken);
        }
        reads_the_same(&vault, &dir);
        let saved = files(&dir);
        assert_eq!(saved.len(), 2 * OLD.len() + 3 + LISTS_BEFORE.len());
        for (name, body) in &saved {
            assert_eq!(body.starts_with(MARK), !name.contains("/cache/"), "{name}");
            assert!(!holds(body, "SECRET") && !name.ends_with(".tmp"), "{name}");
        }
        let again = Vault::open(&dir, Some(KEY));
        assert!(again.closed.is_none() && !again.sorted && again.taken.is_empty());
        assert_eq!(files(&dir), saved);
        for name in ["settings.json", "accounts/2/stats.json", "accounts/2/activity.json.broken"] {
            fs::rename(dir.join(name), dir.join(place(name))).unwrap();
        }
        let moved = Vault::open(&dir, Some(KEY));
        assert!(moved.closed.is_none() && moved.taken.is_empty());
        for name in ["settings.json", "accounts/2/stats.json", "accounts/2/activity.json.broken"] {
            assert_eq!(moved.read(&dir.join(place(name))).unwrap().unwrap(), format!("SECRET visit {name}").as_bytes());
        }
    }

    #[test]
    fn a_first_sorting_moves_a_file_with_another_salt_too_and_names_it() {
        let dir = temp_dir();
        from_before(&dir, Some(KEY));
        put(dir.join("settings.json"), sealed_as(&salted(&dir, KEY, 9), "settings.json", b"other")).unwrap();
        let wanted = sorted(files(&dir));
        let vault = Vault::open(&dir, Some(KEY));
        assert_eq!(vault.closed.as_deref(), Some("config/settings.json in the data folder is damaged"));
        assert!(vault.sorted && vault.stays.is_empty());
        assert_eq!(files(&dir), wanted);
    }

    #[test]
    fn a_file_that_cannot_be_moved_closes_and_nothing_starts_empty() {
        for (key, sort, name) in [
            (None, "config", "account.json"),
            (Some(KEY), "config", "account.json"),
            (None, "logs", "stats.json"),
            (None, "accounts/2/config", "accounts/2/settings.json.broken"),
        ] {
            let dir = temp_dir();
            fs::create_dir_all(dir.join("accounts/2")).unwrap();
            put(dir.join(sort), b"in the way").unwrap();
            put(dir.join(name), b"SECRET login").unwrap();
            let saved = files(&dir);
            let vault = Vault::open(&dir, key);
            let closed = vault.closed.clone().unwrap_or_default();
            assert!(closed.starts_with(&format!("{name} in the data folder cannot be moved to {sort}")), "{closed}");
            assert!(!vault.sorted && !vault.encrypted() && vault.taken.is_empty());
            assert!(vault.read(&dir.join(place(name))).is_err() && vault.write(&dir.join(place(name)), b"{}").is_err());
            assert_eq!(files(&dir), saved);
            fs::remove_file(dir.join(sort)).unwrap();
            let vault = Vault::open(&dir, key);
            assert!(vault.closed.is_none() && vault.sorted);
            assert_eq!(vault.read(&dir.join(place(name))).unwrap().unwrap(), b"SECRET login");
        }
        let dir = temp_dir();
        put(dir.join("cache"), b"in the way").unwrap();
        put(dir.join("campaigns.json"), b"public").unwrap();
        put(dir.join("account.json"), b"the login").unwrap();
        let saved = files(&dir).len();
        let vault = Vault::open(&dir, None);
        assert!(vault.closed.is_none() && vault.sorted);
        assert_eq!(vault.read(&dir.join("config/account.json")).unwrap().unwrap(), b"the login");
        assert!(dir.join("campaigns.json").is_file() && dir.join("cache").is_file() && files(&dir).len() == saved);
    }

    #[test]
    fn half_written_files_from_before_are_sorted_and_gone_with_the_key() {
        let dir = temp_dir();
        fs::create_dir_all(dir.join("accounts/2")).unwrap();
        put(dir.join("account.json"), sealed_as(&sealed_with(&dir, KEY), "account.json", b"the login")).unwrap();
        for name in ["settings.json.tmp", "account.json.broken.tmp", "accounts/2/stats.json.tmp"] {
            put(dir.join(name), b"SECRET half").unwrap();
        }
        let wanted = sorted(files(&dir));
        for key in [None, Some(OTHER)] {
            assert!(Vault::open(&dir, key).closed.is_some());
            assert_eq!(files(&dir), wanted);
        }
        let vault = Vault::open(&dir, Some(KEY));
        assert_eq!(vault.closed, None);
        assert_eq!(vault.read(&dir.join("config/account.json")).unwrap().unwrap(), b"the login");
        let saved = files(&dir);
        assert!(saved.len() == 1 && !holds(&saved[0].1, "SECRET"), "{}", saved.len());
    }

    #[test]
    fn swapped_files_are_refused_before_and_after_sorting() {
        let swap = |one: &Path, two: &Path| {
            let (first, second) = (fs::read(one).unwrap(), fs::read(two).unwrap());
            put(one, second).unwrap();
            put(two, first).unwrap();
        };
        for (one, two, named) in [
            ("account.json", "settings.json", "config/account.json"),
            ("stats.json", "accounts/2/stats.json", "logs/stats.json"),
            ("accounts/2/account.json", "accounts/2/activity.json", "accounts/2/config/account.json"),
        ] {
            let text = format!("{named} in the data folder is damaged");
            let dir = temp_dir();
            from_before(&dir, Some(KEY));
            swap(&dir.join(one), &dir.join(two));
            let wanted = sorted(files(&dir));
            let vault = Vault::open(&dir, Some(KEY));
            assert_eq!(vault.closed.as_deref(), Some(&*text));
            assert!(vault.sorted && vault.read(&dir.join(place(one))).is_err());
            assert_eq!(files(&dir), wanted);
            swap(&dir.join(place(one)), &dir.join(place(two)));
            assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
            swap(&dir.join(place(one)), &dir.join(place(two)));
            assert_eq!(Vault::open(&dir, Some(KEY)).closed.as_deref(), Some(&*text));
            assert_eq!(files(&dir), wanted);
        }
        let dir = temp_dir();
        from_before(&dir, Some(KEY));
        assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
        fs::copy(dir.join("config/settings.json"), dir.join("accounts/2/config/settings.json")).unwrap();
        assert_eq!(
            Vault::open(&dir, Some(KEY)).closed.as_deref(),
            Some("accounts/2/config/settings.json in the data folder is damaged")
        );
    }

    #[test]
    fn files_and_folders_that_are_not_known_are_not_touched() {
        let dir = temp_dir();
        let unknown = [
            "notes.txt",
            "account.json.bak",
            "campaigns.json.tmp",
            "other/settings.json",
            "accounts/settings.json",
            "accounts/old/settings.json",
            "accounts/2/notes.txt",
            "accounts/2/campaigns.json",
            "accounts/2/session.key.old",
            "accounts/2/more/account.json",
            "settings.json/inside",
        ];
        for name in unknown {
            fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
            put(dir.join(name), b"mine").unwrap();
        }
        let saved = files(&dir);
        for key in [None, Some(KEY)] {
            let vault = Vault::open(&dir, key);
            assert!(vault.closed.is_none() && !vault.sorted && vault.stays.is_empty() && vault.taken.is_empty());
            assert_eq!(files(&dir), saved);
        }
    }
}

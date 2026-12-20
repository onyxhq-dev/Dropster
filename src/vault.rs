use std::fs;
use std::io::Write;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::pbkdf2;

use crate::error::{Error, Result};

pub const ACCOUNTS: &str = "accounts";
const PRIVATE: [&str; 6] =
    ["account.json", "settings.json", "activity.json", "stats.json", "session.key", "password.hash"];
const MARK: &[u8] = b"DROPSTER";
const VERSION: u8 = 1;
pub const SALT: usize = 16;
const HEAD: usize = MARK.len() + 1 + SALT;
const NONCE: usize = 12;
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const NO_KEY: &str = "DATA_KEY is not set, but the saved data is encrypted";
const WRONG_KEY: &str = "DATA_KEY does not fit the saved data";
const NOT_A_KEY: &str = "DATA_KEY is not a real key, make one with: openssl rand -base64 32";

pub struct Vault {
    pub root: PathBuf,
    pub closed: Option<String>,
    pub taken: Vec<String>,
    key: Option<(RandomizedNonceKey, [u8; HEAD])>,
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut other = path.as_os_str().to_owned();
    other.push(end);
    other.into()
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
        let mut vault = Vault { root: root.to_owned(), closed: None, taken: vec![], key: None };
        vault.closed = vault.unlock(key.map(str::trim).filter(|k| !k.is_empty())).err().map(|e| e.to_string());
        Arc::new(vault)
    }

    pub fn encrypted(&self) -> bool {
        self.key.is_some()
    }

    fn unlock(&mut self, key: Option<&str>) -> Result<()> {
        let more = fs::read_dir(self.root.join(ACCOUNTS)).into_iter().flatten().flatten().map(|folder| folder.path());
        let folders: Vec<PathBuf> = std::iter::once(self.root.clone()).chain(more).collect();
        let files: Vec<PathBuf> = folders.iter().flat_map(|folder| PRIVATE.map(|name| folder.join(name))).collect();
        let (mut sealed, mut plain, mut aside) = (vec![], vec![], false);
        for (path, kept) in files.iter().flat_map(|path| [(path.clone(), true), (beside(path, ".broken"), false)]) {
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
        for (path, body) in plain {
            self.write(&path, &body)?;
            self.taken.push(self.role(&path));
        }
        for partial in files.iter().flat_map(|path| [beside(path, ".tmp"), beside(path, ".broken.tmp")]) {
            if partial.is_file() {
                fs::remove_file(partial)?;
            }
        }
        Ok(())
    }

    fn role(&self, path: &Path) -> String {
        let inside = path.strip_prefix(&self.root).unwrap_or(path);
        inside.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/")
    }

    fn damaged(&self, path: &Path) -> Error {
        Error::User(format!("{} in the data folder is damaged", self.role(path)))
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

    pub fn remove(&self, path: &Path) -> Result<()> {
        self.usable()?;
        match fs::remove_file(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            done => Ok(done?),
        }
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
        let mut head = [7; HEAD];
        head[..MARK.len()].copy_from_slice(MARK);
        head[MARK.len()] = VERSION;
        let key = RandomizedNonceKey::new(&AES_256_GCM, &stretch(&head[MARK.len() + 1..], text.as_bytes())).unwrap();
        Vault { root: dir.to_owned(), closed: None, taken: vec![], key: Some((key, head)) }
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

    pub(crate) fn holds(body: &[u8], text: &str) -> bool {
        body.windows(text.len()).any(|part| part == text.as_bytes())
    }

    #[test]
    fn without_a_key_the_files_stay_as_they_are() {
        let dir = temp_dir();
        let file = dir.join("settings.json");
        let vault = Vault::open(&dir, None);
        assert!(vault.closed.is_none() && !vault.encrypted());
        vault.write(&file, b"{}").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"{}");
        assert_eq!(vault.read(&file).unwrap().unwrap(), b"{}");
        assert!(vault.read(&dir.join("stats.json")).unwrap().is_none());
        vault.remove(&file).unwrap();
        vault.remove(&file).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn with_a_key_the_data_is_only_read_with_that_key() {
        let dir = temp_dir();
        let file = dir.join("accounts/2/account.json");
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
            assert!(vault.write(&dir.join("settings.json"), b"new").is_err());
            assert!(vault.remove(&file).is_err());
            assert_eq!(files(&dir), saved);
        }
        assert_eq!(Vault::open(&dir, Some(KEY)).read(&file).unwrap().unwrap(), b"the login");
    }

    #[test]
    fn a_key_from_openssl_is_taken() {
        for key in [KEY, OTHER, LONGER, &KEY[..43]] {
            let dir = temp_dir();
            fs::write(dir.join("account.json"), b"SECRET login").unwrap();
            let vault = Vault::open(&dir, Some(key));
            assert!(vault.closed.is_none() && vault.encrypted(), "{key}");
            assert!(!holds(&fs::read(dir.join("account.json")).unwrap(), "SECRET"));
        }
    }

    #[test]
    fn a_text_that_is_no_key_is_refused_and_nothing_is_changed() {
        for key in WEAK {
            let empty = temp_dir();
            let vault = Vault::open(&empty, Some(key));
            assert_eq!(vault.closed.as_deref(), Some(NOT_A_KEY));
            assert!(!vault.encrypted() && vault.write(&empty.join("settings.json"), b"{}").is_err());
            assert!(files(&empty).is_empty());
            let dir = temp_dir();
            fs::write(dir.join("account.json"), b"SECRET login").unwrap();
            fs::write(dir.join("settings.json.broken"), b"SECRET games").unwrap();
            fs::write(dir.join("stats.json.tmp"), b"SECRET half").unwrap();
            let saved = files(&dir);
            let vault = Vault::open(&dir, Some(key));
            assert_eq!(
                vault.closed.as_deref(),
                Some("DATA_KEY is not a real key, make one with: openssl rand -base64 32")
            );
            assert!(vault.read(&dir.join("account.json")).is_err() && vault.taken.is_empty());
            assert_eq!(files(&dir), saved);
        }
    }

    #[test]
    fn data_that_was_encrypted_with_any_text_still_opens_with_it() {
        for key in WEAK {
            let dir = temp_dir();
            let (account, settings) = (dir.join("account.json"), dir.join("settings.json"));
            sealed_with(&dir, key).write(&account, b"the login").unwrap();
            fs::write(&settings, b"SECRET games").unwrap();
            let saved = files(&dir);
            for wrong in [KEY, "short one", "another text with spaces that is no key from openssl"] {
                let closed = Vault::open(&dir, Some(wrong)).closed.clone().unwrap_or_default();
                assert!(closed == WRONG_KEY && !closed.contains(wrong), "{closed}");
                assert_eq!(files(&dir), saved);
            }
            let aside = dir.join("account.json.broken");
            fs::rename(&account, &aside).unwrap();
            let vault = Vault::open(&dir, Some(key));
            assert!(vault.closed.is_none() && vault.encrypted(), "{:?}", vault.closed);
            assert_eq!(vault.read(&settings).unwrap().unwrap(), b"SECRET games");
            for name in ["settings.json", "session.key"] {
                let _ = fs::remove_file(dir.join(name));
            }
            fs::write(&settings, b"SECRET games").unwrap();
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
            "account.json",
            "settings.json",
            "activity.json",
            "stats.json",
            "session.key",
            "password.hash",
            "settings.json.broken",
            "accounts/2/account.json",
            "accounts/2/activity.json.broken",
        ];
        for name in old {
            fs::write(dir.join(name), format!("SECRET {name}")).unwrap();
        }
        fs::write(dir.join("account.json.tmp"), b"SECRET half").unwrap();
        fs::write(dir.join("accounts/2/stats.json.tmp"), b"SECRET half").unwrap();
        fs::write(dir.join("campaigns.json"), b"public").unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
        let saved = files(&dir);
        assert_eq!(saved.len(), old.len() + 1);
        for (name, body) in &saved {
            assert_eq!(body.starts_with(MARK), !name.ends_with("campaigns.json"), "{name}");
            assert!(!holds(body, "SECRET"), "{name}");
        }
        assert_eq!(fs::read(dir.join("campaigns.json")).unwrap(), b"public");
        let vault = Vault::open(&dir, Some(KEY));
        for name in old {
            assert_eq!(vault.read(&dir.join(name)).unwrap().unwrap(), format!("SECRET {name}").as_bytes());
        }
        assert_eq!(files(&dir), saved);
    }

    #[test]
    fn a_take_over_that_stopped_in_the_middle_goes_on() {
        let dir = temp_dir();
        let (account, settings) = (dir.join("account.json"), dir.join("settings.json"));
        fs::write(&account, b"SECRET login").unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
        fs::write(&settings, b"SECRET games").unwrap();
        fs::write(dir.join("settings.json.tmp"), b"DROPSTER half a file").unwrap();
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
        let (two, three) = (dir.join("accounts/2/account.json"), dir.join("accounts/3/account.json"));
        let vault = Vault::open(&dir, Some(KEY));
        vault.write(&dir.join("settings.json"), b"{}").unwrap();
        vault.write(&two, b"two").unwrap();
        vault.write(&three, b"three").unwrap();
        let (right, other) = (fs::read(&two).unwrap(), fs::read(&three).unwrap());
        let mut changed = right.clone();
        *changed.last_mut().unwrap() ^= 1;
        let mut renamed = right.clone();
        renamed[MARK.len()] = 2;
        for wrong in [&other[..], &changed, &renamed, &right[..right.len() - 1], &right[..30], MARK] {
            fs::write(&two, wrong).unwrap();
            let saved = files(&dir);
            let vault = Vault::open(&dir, Some(KEY));
            let closed = vault.closed.clone().unwrap_or_default();
            assert!(closed.contains("accounts/2/account.json") && closed.contains("damaged"), "{closed}");
            assert!(vault.read(&two).is_err() && vault.read(&three).is_err());
            assert_eq!(files(&dir), saved);
        }
        fs::write(&two, &right).unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).read(&two).unwrap().unwrap(), b"two");
    }

    #[test]
    fn one_file_with_another_salt_is_named_and_the_key_still_fits() {
        let dir = temp_dir();
        let (account, settings, stats) = (dir.join("account.json"), dir.join("settings.json"), dir.join("stats.json"));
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
        Vault::open(&other, Some(KEY)).write(&other.join("account.json"), b"kept").unwrap();
        for wrong in [flipped, forged, fs::read(other.join("account.json")).unwrap()] {
            fs::write(&account, wrong).unwrap();
            let saved = files(&dir);
            assert_eq!(
                Vault::open(&dir, Some(KEY)).closed.as_deref(),
                Some("account.json in the data folder is damaged")
            );
            assert_eq!(Vault::open(&dir, Some(OTHER)).closed.as_deref(), Some(WRONG_KEY));
            assert_eq!(files(&dir), saved);
        }
        fs::write(&account, &right).unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).closed, None);
    }

    #[test]
    fn spaces_around_the_key_do_not_count() {
        let dir = temp_dir();
        let file = dir.join("settings.json");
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
        vault.write(&dir.join("account.json"), b"mine").unwrap();
        assert!(vault.taken.is_empty());
        fs::create_dir_all(dir.join("accounts/2")).unwrap();
        fs::write(dir.join("settings.json"), b"put there").unwrap();
        fs::write(dir.join("accounts/2/session.key.broken"), b"put there").unwrap();
        assert_eq!(Vault::open(&dir, Some(KEY)).taken, ["settings.json", "accounts/2/session.key.broken"]);
        assert!(Vault::open(&dir, Some(KEY)).taken.is_empty());
        fs::write(dir.join("stats.json"), b"put there").unwrap();
        assert!(Vault::open(&dir, Some(OTHER)).taken.is_empty());
        assert!(Vault::open(&dir, None).taken.is_empty());
    }
}

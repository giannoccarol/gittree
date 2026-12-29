//! Accounts and review drafts, encrypted with a key that the keyring of the
//! operating system keeps. Without a keyring they only live in memory.

use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use gittree_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::storage::write_atomically;

const NONCE_BYTES: usize = 24;
const UNREADABLE: &str = "The saved accounts could not be decrypted";

/// Where the encryption key is kept.
pub trait KeyStore: Send + Sync {
    /// None when no key was stored yet, an error when the store is not usable.
    fn load(&self) -> Result<Option<Vec<u8>>>;
    fn store(&self, key: &[u8]) -> Result<()>;
}

/// Secret Service on Linux, Keychain on macOS, Credential Manager on Windows.
#[derive(Debug, Default)]
pub struct SystemKeyring;

impl SystemKeyring {
    fn entry() -> Result<keyring::Entry> {
        keyring::Entry::new("GitTree", "vault-key").map_err(keyring_error)
    }
}

impl KeyStore for SystemKeyring {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        match Self::entry()?.get_secret() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn store(&self, key: &[u8]) -> Result<()> {
        Self::entry()?.set_secret(key).map_err(keyring_error)
    }
}

fn keyring_error(error: keyring::Error) -> Error {
    Error::Io(format!("The system keyring is not available: {error}"))
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Secrets {
    accounts: BTreeMap<String, Value>,
    review_drafts: BTreeMap<String, Value>,
}

enum Protection {
    Encrypted(Box<XChaCha20Poly1305>),
    /// Why nothing is written to disk.
    MemoryOnly(String),
}

struct State {
    protection: Protection,
    secrets: Secrets,
}

pub struct Vault {
    file: PathBuf,
    keys: Box<dyn KeyStore>,
    /// Opened at first use, because a locked keyring asks the user.
    state: Mutex<Option<State>>,
}

impl Vault {
    pub fn new(file: impl Into<PathBuf>, keys: impl KeyStore + 'static) -> Self {
        Self {
            file: file.into(),
            keys: Box::new(keys),
            state: Mutex::new(None),
        }
    }

    /// Set when accounts are forgotten at exit, with the reason.
    pub fn memory_only(&self) -> Result<Option<String>> {
        self.with(|state| match &state.protection {
            Protection::Encrypted(_) => None,
            Protection::MemoryOnly(reason) => Some(reason.clone()),
        })
    }

    pub fn account<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        self.with(|state| read(&state.secrets.accounts, name))
    }

    pub fn set_account(&self, name: &str, account: &impl Serialize) -> Result<()> {
        let account = to_value(account)?;
        self.change(|secrets| drop(secrets.accounts.insert(name.to_owned(), account)))
    }

    pub fn remove_account(&self, name: &str) -> Result<()> {
        self.change(|secrets| drop(secrets.accounts.remove(name)))
    }

    /// Draft keys start with the provider: `github:owner/repository#1`.
    pub fn draft<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.with(|state| read(&state.secrets.review_drafts, key))
    }

    pub fn save_draft(&self, key: &str, draft: &impl Serialize) -> Result<()> {
        let draft = to_value(draft)?;
        self.change(|secrets| drop(secrets.review_drafts.insert(key.to_owned(), draft)))
    }

    pub fn remove_draft(&self, key: &str) -> Result<()> {
        self.change(|secrets| drop(secrets.review_drafts.remove(key)))
    }

    pub fn remove_provider_drafts(&self, provider: &str) -> Result<()> {
        let prefix = format!("{provider}:");
        self.change(|secrets| {
            secrets
                .review_drafts
                .retain(|key, _| !key.starts_with(&prefix))
        })
    }

    /// Forgets everything. The way out when the file cannot be decrypted.
    pub fn reset(&self) -> Result<()> {
        let mut state = self.lock();
        match std::fs::remove_file(&self.file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => *state = None,
        }
        Ok(())
    }

    fn with<T>(&self, read: impl FnOnce(&State) -> T) -> Result<T> {
        let mut guard = self.lock();
        if guard.is_none() {
            *guard = Some(self.open()?);
        }
        match guard.as_ref() {
            Some(state) => Ok(read(state)),
            None => Err(Error::rejected(UNREADABLE)),
        }
    }

    fn change(&self, change: impl FnOnce(&mut Secrets)) -> Result<()> {
        let mut guard = self.lock();
        if guard.is_none() {
            *guard = Some(self.open()?);
        }
        let Some(state) = guard.as_mut() else {
            return Err(Error::rejected(UNREADABLE));
        };
        change(&mut state.secrets);
        let Protection::Encrypted(cipher) = &state.protection else {
            return Ok(());
        };
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let plain =
            serde_json::to_vec(&state.secrets).map_err(|error| Error::Io(error.to_string()))?;
        let encrypted = cipher
            .encrypt(&nonce, plain.as_slice())
            .map_err(|_| Error::Io("The accounts could not be encrypted".to_owned()))?;
        write_atomically(&self.file, &[nonce.as_slice(), &encrypted].concat())
    }

    fn open(&self) -> Result<State> {
        let stored = std::fs::read(&self.file).ok();
        let key = match (self.keys.load(), &stored) {
            (Ok(Some(key)), _) if key.len() == 32 => key,
            // A new key would make the existing file unreadable for good.
            (Ok(_), Some(_)) => return Err(Error::rejected(UNREADABLE)),
            (Ok(_), None) => {
                let key = XChaCha20Poly1305::generate_key(&mut OsRng).to_vec();
                match self.keys.store(&key) {
                    Ok(()) => key,
                    Err(error) => return Ok(State::in_memory(&error)),
                }
            }
            (Err(error), _) => return Ok(State::in_memory(&error)),
        };
        let cipher = XChaCha20Poly1305::new(Key::from_slice(&key));
        let secrets = match stored {
            None => Secrets::default(),
            Some(bytes) => bytes
                .split_at_checked(NONCE_BYTES)
                .and_then(|(nonce, data)| cipher.decrypt(XNonce::from_slice(nonce), data).ok())
                .and_then(|plain| serde_json::from_slice(&plain).ok())
                .ok_or_else(|| Error::rejected(UNREADABLE))?,
        };
        Ok(State {
            protection: Protection::Encrypted(Box::new(cipher)),
            secrets,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Option<State>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn in_memory(reason: &Error) -> Self {
        log::warn!("Accounts are kept in memory only: {reason}");
        Self {
            protection: Protection::MemoryOnly(reason.to_string()),
            secrets: Secrets::default(),
        }
    }
}

/// An entry written by another version counts as missing.
fn read<T: DeserializeOwned>(entries: &BTreeMap<String, Value>, name: &str) -> Option<T> {
    serde_json::from_value(entries.get(name)?.clone()).ok()
}

fn to_value(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| Error::Io(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// `None` stands for a computer without a keyring.
    #[derive(Clone)]
    struct Keys(Option<Arc<Mutex<Option<Vec<u8>>>>>);

    impl Keys {
        fn new() -> Self {
            Self(Some(Arc::default()))
        }
    }

    impl KeyStore for Keys {
        fn load(&self) -> Result<Option<Vec<u8>>> {
            let keys = self
                .0
                .as_ref()
                .ok_or_else(|| Error::Io("no keyring".into()))?;
            Ok(keys.lock().unwrap().clone())
        }

        fn store(&self, key: &[u8]) -> Result<()> {
            let keys = self
                .0
                .as_ref()
                .ok_or_else(|| Error::Io("no keyring".into()))?;
            *keys.lock().unwrap() = Some(key.to_vec());
            Ok(())
        }
    }

    #[test]
    fn accounts_are_encrypted_and_survive_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let (file, keys) = (directory.path().join("vault"), Keys::new());
        let vault = Vault::new(&file, keys.clone());
        vault.set_account("github", &"very-secret").unwrap();
        let bytes = std::fs::read(&file).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("very-secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        let reopened = Vault::new(&file, keys);
        assert_eq!(
            reopened.account::<String>("github").unwrap().as_deref(),
            Some("very-secret")
        );
        assert_eq!(reopened.memory_only().unwrap(), None);
        reopened.remove_account("github").unwrap();
        assert_eq!(reopened.account::<String>("github").unwrap(), None);
    }

    #[test]
    fn without_a_keyring_nothing_reaches_the_disk() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("vault");
        let vault = Vault::new(&file, Keys(None));
        vault.set_account("github", &"very-secret").unwrap();
        assert_eq!(
            vault.account::<String>("github").unwrap().as_deref(),
            Some("very-secret")
        );
        assert_eq!(vault.memory_only().unwrap().as_deref(), Some("no keyring"));
        assert!(!file.exists());
    }

    #[test]
    fn a_lost_key_is_reported_until_the_user_resets() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("vault");
        Vault::new(&file, Keys::new())
            .set_account("github", &"secret")
            .unwrap();
        let before = std::fs::read(&file).unwrap();
        let vault = Vault::new(&file, Keys::new());
        assert!(vault.account::<String>("github").is_err());
        assert!(vault.set_account("gitlab", &"other").is_err());
        assert_eq!(
            std::fs::read(&file).unwrap(),
            before,
            "the file is left alone"
        );
        vault.reset().unwrap();
        vault.set_account("gitlab", &"other").unwrap();
        assert_eq!(vault.account::<String>("github").unwrap(), None);
    }

    #[test]
    fn drafts_are_removed_by_provider() {
        let directory = tempfile::tempdir().unwrap();
        let vault = Vault::new(directory.path().join("vault"), Keys::new());
        vault.save_draft("github:me/app#1", &"a").unwrap();
        vault.save_draft("gitlab:me/app#1", &"b").unwrap();
        vault.remove_provider_drafts("github").unwrap();
        assert_eq!(vault.draft::<String>("github:me/app#1").unwrap(), None);
        assert_eq!(
            vault.draft::<String>("gitlab:me/app#1").unwrap().as_deref(),
            Some("b")
        );
    }
}

//! The key of the vault in the keyring of the operating system.
//!
//! It is not text, and the keyring of KDE refuses it when it is declared so.

use gittree_core::{Error, Result};

use crate::vault::KeyStore;

const SERVICE: &str = "GitTree";
const NAME: &str = "vault-key";

/// Secret Service on Linux, Keychain on macOS, Credential Manager on Windows.
#[derive(Debug, Default)]
pub struct SystemKeyring;

impl KeyStore for SystemKeyring {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        system::load(NAME).map_err(unavailable)
    }

    fn store(&self, key: &[u8]) -> Result<()> {
        system::store(NAME, key).map_err(unavailable)
    }
}

fn unavailable(error: impl std::fmt::Display) -> Error {
    Error::Io(format!("The system keyring is not available: {error}"))
}

/// Through the library that GPUI brings along for the same purpose.
#[cfg(target_os = "linux")]
mod system {
    use super::SERVICE;
    use async_io::block_on;
    use oo7::Secret;
    use oo7::dbus::{Error, Item, Service};
    use std::collections::HashMap;

    pub fn load(name: &str) -> Result<Option<Vec<u8>>, Error> {
        block_on(async {
            let service = Service::new().await?;
            let Some(item) = find(&service, name).await? else {
                return Ok(None);
            };
            Ok(Some(item.secret().await?.as_bytes().to_vec()))
        })
    }

    pub fn store(name: &str, key: &[u8]) -> Result<(), Error> {
        block_on(async {
            let service = Service::new().await?;
            if let Some(item) = find(&service, name).await? {
                return item.set_secret(Secret::blob(key)).await;
            }
            let collection = service.default_collection().await?;
            if collection.is_locked().await? {
                collection.unlock(None).await?;
            }
            // GitTree 2.0.2 and earlier look for the first two and write all.
            let attributes = HashMap::from([
                ("service", SERVICE),
                ("username", name),
                ("target", "default"),
                ("application", "rust-keyring"),
            ]);
            let label = format!("{SERVICE} ({name})");
            collection
                .create_item(&label, &attributes, Secret::blob(key), true, None)
                .await
                .map(drop)
        })
    }

    /// The secret, unlocked. The user may be asked for the password.
    async fn find(service: &Service, name: &str) -> Result<Option<Item>, Error> {
        let attributes = HashMap::from([("service", SERVICE), ("username", name)]);
        let default = service.with_alias(Service::DEFAULT_COLLECTION).await?;
        let others = service.collections().await?;
        for collection in default.iter().chain(&others) {
            let found = collection.search_items(&attributes).await?;
            if let Some(item) = found.into_iter().next() {
                if item.is_locked().await? {
                    item.unlock(None).await?;
                }
                return Ok(Some(item));
            }
        }
        Ok(None)
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    use super::SERVICE;
    use keyring::{Entry, Error};

    pub fn load(name: &str) -> Result<Option<Vec<u8>>, Error> {
        match Entry::new(SERVICE, name)?.get_secret() {
            Err(Error::NoEntry) => Ok(None),
            read => read.map(Some),
        }
    }

    pub fn store(name: &str, key: &[u8]) -> Result<(), Error> {
        Entry::new(SERVICE, name)?.set_secret(key)
    }
}

#[cfg(test)]
mod tests {
    use super::system;

    /// With another name than the real key, which stays as it is.
    #[test]
    #[ignore = "writes into the keyring of the system"]
    fn a_key_comes_back_as_it_was() {
        const NAME: &str = "vault-key-of-a-test";
        for first in [0_u8, 200] {
            let key: Vec<u8> = (first..first + 32).collect();
            system::store(NAME, &key).unwrap();
            assert_eq!(system::load(NAME).unwrap(), Some(key));
        }
        assert_eq!(system::load("a-key-that-nobody-wrote").unwrap(), None);
    }
}

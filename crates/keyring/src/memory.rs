//! A keyring kept in memory: secrets live as long as the process. Tests
//! use it in place of the system keyring, and apps keep a secret for the
//! session in it when there is no system keyring.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{Attributes, Entry, SecretBackend, SecretFuture};

#[derive(Debug, Default)]
pub struct MemoryKeyring {
    items: Mutex<HashMap<Attributes, Vec<u8>>>,
}

impl MemoryKeyring {
    /// The secret stored for `entry`.
    #[must_use]
    pub fn get(&self, entry: &Entry) -> Option<Vec<u8>> {
        self.items().get(&entry.attributes()).cloned()
    }

    fn items(&self) -> MutexGuard<'_, HashMap<Attributes, Vec<u8>>> {
        // A map of byte strings has no invariant a panic could break.
        self.items.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SecretBackend for MemoryKeyring {
    fn load<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, Option<Vec<u8>>> {
        let value = self.get(entry);
        Box::pin(async move { Ok(value) })
    }

    fn store<'a>(&'a self, entry: &'a Entry, secret: &'a [u8]) -> SecretFuture<'a, ()> {
        self.items().insert(entry.attributes(), secret.to_vec());
        Box::pin(async { Ok(()) })
    }

    fn delete<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, ()> {
        self.items().remove(&entry.attributes());
        Box::pin(async { Ok(()) })
    }
}

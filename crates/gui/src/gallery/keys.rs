//! API keys of online gallery sources, kept in the system keyring (never
//! in the settings store or the logs). Without a keyring a key is held in
//! memory for the session and the user is told it won't be remembered.

use std::sync::{Arc, LazyLock};

use ferricast_keyring::{Entry, MemoryKeyring, SecretBackend, SecretError, Service};
use uuid::Uuid;

const GALLERY: Service = Service {
    id: "gallery",
    name: "Gallery",
};

/// Where a saved key ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// In the system keyring.
    Keyring,
    /// In memory only: there is no keyring, it is gone when ferricast quits.
    Session,
}

/// The keys of every gallery source.
#[derive(Debug)]
pub struct Keys {
    keyring: Arc<dyn SecretBackend>,
    session: MemoryKeyring,
}

static KEYS: LazyLock<Keys> = LazyLock::new(|| Keys {
    keyring: ferricast_keyring::system_keyring(),
    session: MemoryKeyring::default(),
});

impl Keys {
    /// The process's keys.
    #[must_use]
    pub fn get() -> &'static Self {
        &KEYS
    }

    fn entry(source: Uuid) -> Entry {
        Entry::new(
            GALLERY,
            "api-key",
            "source-id",
            source.to_string(),
            "ferricast gallery source key",
        )
    }

    /// The key of `source`, `None` when none was saved.
    pub async fn load(&self, source: Uuid) -> Option<String> {
        let entry = Self::entry(source);
        if let Some(key) = self.session.get(&entry) {
            return String::from_utf8(key).ok();
        }
        match self.keyring.load(&entry).await {
            Ok(key) => key.and_then(|k| String::from_utf8(k).ok()),
            Err(e) => {
                tracing::debug!(%source, "no gallery key from the keyring: {e}");
                None
            }
        }
    }

    /// Save `key` for `source`, replacing the one before.
    pub async fn save(&self, source: Uuid, key: &str) -> Kept {
        let entry = Self::entry(source);
        match self.keyring.store(&entry, key.as_bytes()).await {
            Ok(()) => {
                // A key held for the session before must not shadow it.
                let _ = self.session.delete(&entry).await;
                Kept::Keyring
            }
            Err(e) => {
                let why = match &e {
                    SecretError::Unavailable(_) => "no system keyring",
                    SecretError::Request(_) => "the keyring refused it",
                };
                tracing::warn!(%source, "gallery key kept for this session only: {why}");
                let _ = self.session.store(&entry, key.as_bytes()).await;
                Kept::Session
            }
        }
    }

    /// Forget the key of `source` (the source was removed).
    pub async fn delete(&self, source: Uuid) {
        let entry = Self::entry(source);
        let _ = self.session.delete(&entry).await;
        // The backend logs what it could not remove.
        let _ = self.keyring.delete(&entry).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_a_keyring_keys_last_the_session() {
        let keys = Keys {
            keyring: Arc::new(ferricast_keyring::NoKeyring),
            session: MemoryKeyring::default(),
        };
        let id = Uuid::new_v4();
        assert_eq!(keys.load(id).await, None);
        assert_eq!(keys.save(id, "abc").await, Kept::Session);
        assert_eq!(keys.load(id).await.as_deref(), Some("abc"));
        keys.delete(id).await;
        assert_eq!(keys.load(id).await, None);
    }

    #[tokio::test]
    async fn keyring_keys_are_found_again() {
        let keys = Keys {
            keyring: Arc::new(MemoryKeyring::default()),
            session: MemoryKeyring::default(),
        };
        let id = Uuid::new_v4();
        assert_eq!(keys.save(id, "abc").await, Kept::Keyring);
        assert_eq!(keys.load(id).await.as_deref(), Some("abc"));
    }
}

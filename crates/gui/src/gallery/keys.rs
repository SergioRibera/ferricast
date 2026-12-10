//! API keys of online gallery sources, kept in the system keyring (never
//! in the settings store or the logs). Without a keyring a key is held in
//! memory for the session and the user is told it won't be remembered.
//!
//! A key belongs to what it unlocks, not to a source: every Unsplash
//! source shares the Unsplash key, every album of one Immich server that
//! server's key ([`scope`]).

use std::sync::{Arc, LazyLock};

use ferricast_keyring::{Entry, MemoryKeyring, SecretBackend, SecretError, Service};
use uuid::Uuid;

use super::{Source, SourceKind};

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

    fn entry(scope: &str) -> Entry {
        Entry::new(
            GALLERY,
            "api-key",
            "scope",
            scope.to_owned(),
            "ferricast gallery key",
        )
    }

    /// Where keys were kept per source before they were shared.
    fn legacy_entry(source: Uuid) -> Entry {
        Entry::new(
            GALLERY,
            "api-key",
            "source-id",
            source.to_string(),
            "ferricast gallery source key",
        )
    }

    /// The key `source` uses, moving one saved for that source alone
    /// to its shared place.
    pub async fn load_for(&self, source: &Source) -> Option<String> {
        let scope = scope(&source.kind)?;
        if let Some(key) = self.load(&scope).await {
            return Some(key);
        }
        let legacy = Self::legacy_entry(source.id);
        let key = self.read(&legacy).await?;
        self.save(&scope, &key).await;
        self.forget(&legacy).await;
        Some(key)
    }

    /// The key saved for `scope`, `None` when there is none.
    pub async fn load(&self, scope: &str) -> Option<String> {
        self.read(&Self::entry(scope)).await
    }

    async fn read(&self, entry: &Entry) -> Option<String> {
        if let Some(key) = self.session.get(entry) {
            return String::from_utf8(key).ok();
        }
        match self.keyring.load(entry).await {
            Ok(key) => key.and_then(|k| String::from_utf8(k).ok()),
            Err(e) => {
                tracing::debug!("no gallery key from the keyring: {e}");
                None
            }
        }
    }

    /// Save `key` for `scope`, replacing the one before.
    pub async fn save(&self, scope: &str, key: &str) -> Kept {
        let entry = Self::entry(scope);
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
                tracing::warn!(scope, "gallery key kept for this session only: {why}");
                let _ = self.session.store(&entry, key.as_bytes()).await;
                Kept::Session
            }
        }
    }

    /// `removed` is gone: forget its key unless one of `remaining` still
    /// uses it.
    pub async fn release(&self, removed: &Source, remaining: &[Source]) {
        self.forget(&Self::legacy_entry(removed.id)).await;
        let Some(scope) = scope(&removed.kind) else {
            return;
        };
        if remaining
            .iter()
            .any(|s| self::scope(&s.kind).as_ref() == Some(&scope))
        {
            return;
        }
        self.forget(&Self::entry(&scope)).await;
    }

    async fn forget(&self, entry: &Entry) {
        let _ = self.session.delete(entry).await;
        // The backend logs what it could not remove.
        let _ = self.keyring.delete(entry).await;
    }
}

/// What a source's key unlocks: the provider's account, or for a server
/// of the user's own, that server. `None` for kinds without a key.
#[must_use]
pub fn scope(kind: &SourceKind) -> Option<String> {
    match kind {
        SourceKind::Unsplash { .. } => Some("unsplash".to_owned()),
        SourceKind::Pexels { .. } => Some("pexels".to_owned()),
        SourceKind::Immich { server, .. } => Some(format!("immich:{}", server_key(server))),
        _ => None,
    }
}

/// `HTTPS://Photos.Example/` and `photos.example` are one server.
fn server_key(server: &str) -> String {
    let lower = server.trim().to_ascii_lowercase();
    let bare = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    bare.trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unsplash(collection: &str) -> Source {
        Source::new(
            collection,
            SourceKind::Unsplash {
                collection: collection.to_owned(),
            },
        )
    }

    fn immich(server: &str) -> Source {
        Source::new(
            "album",
            SourceKind::Immich {
                server: server.to_owned(),
                album: "a".to_owned(),
            },
        )
    }

    fn keys(keyring: Arc<dyn SecretBackend>) -> Keys {
        Keys {
            keyring,
            session: MemoryKeyring::default(),
        }
    }

    #[tokio::test]
    async fn without_a_keyring_keys_last_the_session() {
        let keys = keys(Arc::new(ferricast_keyring::NoKeyring));
        let source = unsplash("1");
        assert_eq!(keys.load_for(&source).await, None);
        assert_eq!(keys.save("unsplash", "abc").await, Kept::Session);
        assert_eq!(keys.load_for(&source).await.as_deref(), Some("abc"));
        keys.release(&source, &[]).await;
        assert_eq!(keys.load_for(&source).await, None);
    }

    #[tokio::test]
    async fn sources_of_one_provider_share_its_key() {
        let keys = keys(Arc::new(MemoryKeyring::default()));
        let (first, second) = (unsplash("1"), unsplash("2"));
        assert_eq!(keys.save("unsplash", "abc").await, Kept::Keyring);
        assert_eq!(keys.load_for(&second).await.as_deref(), Some("abc"));
        // Removing one keeps the key for the other; removing the last
        // forgets it.
        keys.release(&first, std::slice::from_ref(&second)).await;
        assert_eq!(keys.load_for(&second).await.as_deref(), Some("abc"));
        keys.release(&second, &[]).await;
        assert_eq!(keys.load("unsplash").await, None);
    }

    #[tokio::test]
    async fn each_immich_server_has_its_own_key() {
        let keys = keys(Arc::new(MemoryKeyring::default()));
        keys.save(
            &scope(&immich("https://Photos.Example/").kind).unwrap(),
            "one",
        )
        .await;
        assert_eq!(
            keys.load_for(&immich("photos.example")).await.as_deref(),
            Some("one")
        );
        assert_eq!(keys.load_for(&immich("https://other.example")).await, None);
    }

    #[tokio::test]
    async fn a_key_saved_for_one_source_moves_to_its_provider() {
        let keys = keys(Arc::new(MemoryKeyring::default()));
        let old = unsplash("1");
        let legacy = Keys::legacy_entry(old.id);
        keys.keyring.store(&legacy, b"abc").await.unwrap();
        assert_eq!(keys.load_for(&unsplash("2")).await, None);
        assert_eq!(keys.load_for(&old).await.as_deref(), Some("abc"));
        assert_eq!(keys.load("unsplash").await.as_deref(), Some("abc"));
        assert_eq!(keys.keyring.load(&legacy).await.unwrap(), None);
    }
}

//! The AirPlay secrets the credential store keeps in the system keyring
//! (`ferricast-keyring`), behind a trait so the store can be tested
//! without a real keyring. Items keep the names earlier versions used:
//! Secret Service kind `airplay-<kind>`, Credential Manager target
//! `ferricast/airplay/<kind>/<id>`, Keychain service `ferricast AirPlay`.

use std::fmt;
use std::sync::Arc;

use ferricast_keyring::{Entry, SecretBackend as _, Service};
pub(crate) use ferricast_keyring::{SecretError, SecretFuture};

const AIRPLAY: Service = Service {
    id: "airplay",
    name: "AirPlay",
};

/// A secret the credential store keeps in the keyring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecretEntry<'a> {
    /// Seed of this sender's long-term Ed25519 pairing key, for the identity
    /// with this pairing id (one per data directory).
    IdentitySeed { pairing_id: &'a str },
    /// Access password of the receiver with this device id.
    Password { device_id: &'a str },
}

impl From<SecretEntry<'_>> for Entry {
    fn from(entry: SecretEntry<'_>) -> Self {
        match entry {
            SecretEntry::IdentitySeed { pairing_id } => Self::new(
                AIRPLAY,
                "identity-seed",
                "pairing-id",
                pairing_id,
                "ferricast AirPlay pairing key",
            ),
            SecretEntry::Password { device_id } => Self::new(
                AIRPLAY,
                "password",
                "device-id",
                device_id,
                format!("ferricast AirPlay password for {device_id}"),
            ),
        }
    }
}

/// Where secrets are kept.
pub(crate) trait SecretBackend: Send + Sync + fmt::Debug {
    /// The secret stored for `entry`, `None` when there is none.
    fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>>;
    /// Store `secret` for `entry`, replacing any previous one.
    fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()>;
    /// Remove the secret stored for `entry`, if any.
    fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()>;
}

/// A keyring of `ferricast-keyring` holding the AirPlay secrets.
#[derive(Debug)]
struct Keyring(Arc<dyn ferricast_keyring::SecretBackend>);

impl SecretBackend for Keyring {
    fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
        let entry = Entry::from(entry);
        Box::pin(async move { self.0.load(&entry).await })
    }

    fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()> {
        let entry = Entry::from(entry);
        Box::pin(async move { self.0.store(&entry, secret).await })
    }

    fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
        let entry = Entry::from(entry);
        Box::pin(async move { self.0.delete(&entry).await })
    }
}

/// The platform's keyring client (none off Linux, Windows and macOS).
pub(crate) fn system_keyring() -> Arc<dyn SecretBackend> {
    Arc::new(Keyring(ferricast_keyring::system_keyring()))
}

/// No keyring at all: every request fails as unavailable, so nothing is
/// kept. Backs stores that must not outlive the session.
#[derive(Debug, Default)]
pub(crate) struct NoKeyring;

impl SecretBackend for NoKeyring {
    fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
        let entry = Entry::from(entry);
        Box::pin(async move { ferricast_keyring::NoKeyring.load(&entry).await })
    }

    fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()> {
        let entry = Entry::from(entry);
        Box::pin(async move { ferricast_keyring::NoKeyring.store(&entry, secret).await })
    }

    fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
        let entry = Entry::from(entry);
        Box::pin(async move { ferricast_keyring::NoKeyring.delete(&entry).await })
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! In-memory backends for tests.

    use ferricast_keyring::SecretBackend as _;

    use super::{Entry, SecretBackend, SecretEntry, SecretFuture};

    /// A keyring kept in memory.
    #[derive(Debug, Default)]
    pub(crate) struct MemoryKeyring(ferricast_keyring::MemoryKeyring);

    impl MemoryKeyring {
        pub(crate) fn get(&self, entry: SecretEntry<'_>) -> Option<Vec<u8>> {
            self.0.get(&Entry::from(entry))
        }
    }

    impl SecretBackend for MemoryKeyring {
        fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
            let entry = Entry::from(entry);
            Box::pin(async move { self.0.load(&entry).await })
        }

        fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()> {
            let entry = Entry::from(entry);
            Box::pin(async move { self.0.store(&entry, secret).await })
        }

        fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
            let entry = Entry::from(entry);
            Box::pin(async move { self.0.delete(&entry).await })
        }
    }
}

#[cfg(test)]
mod tests {
    use ferricast_keyring::Entry;

    use super::SecretEntry;

    #[test]
    fn items_keep_the_names_earlier_versions_used() {
        let seed = Entry::from(SecretEntry::IdentitySeed { pairing_id: "ABC" });
        let password = Entry::from(SecretEntry::Password { device_id: "ABC" });
        assert_eq!(seed.key(), "identity-seed/ABC");
        assert_eq!(password.key(), "password/ABC");
        assert!(
            seed.attributes()
                .contains(&("kind", "airplay-identity-seed".to_owned()))
        );
        assert!(
            password
                .attributes()
                .contains(&("device-id", "ABC".to_owned()))
        );
    }
}

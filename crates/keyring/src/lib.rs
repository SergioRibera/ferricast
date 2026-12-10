//! Secrets kept in the system keyring, behind a trait so their users can
//! be tested without a real keyring:
//!
//! - Linux: the freedesktop Secret Service (or the Secret portal inside a
//!   sandbox).
//! - Windows: generic credentials of the Credential Manager, per user
//!   (`CredWriteW`; target `ferricast/<service>/<kind>/<id>`).
//! - macOS: generic passwords in the login Keychain (service
//!   `ferricast <Service name>`, account `<kind>/<id>`).

#[cfg(target_os = "windows")]
mod credential_manager;
#[cfg(target_os = "linux")]
mod freedesktop;
#[cfg(target_os = "macos")]
mod keychain;
mod memory;

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub use memory::MemoryKeyring;

/// The part of ferricast a secret belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Service {
    /// Lower-case identifier in item names and attributes (`airplay`).
    pub id: &'static str,
    /// Display name in the Keychain service (`AirPlay`).
    pub name: &'static str,
}

/// Attributes identifying a keyring item.
pub type Attributes = Vec<(&'static str, String)>;

/// One secret in the keyring: what it is (`service`, `kind`) and whose it
/// is (`id`, filed under the attribute `id_attribute`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    service: Service,
    kind: &'static str,
    id_attribute: &'static str,
    id: String,
    label: String,
}

impl Entry {
    /// A secret of `kind` for `id`; `label` names it in keyring managers.
    #[must_use]
    pub fn new(
        service: Service,
        kind: &'static str,
        id_attribute: &'static str,
        id: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            service,
            kind,
            id_attribute,
            id: id.into(),
            label: label.into(),
        }
    }

    /// A human-readable name for the item (Secret Service label,
    /// Credential Manager comment).
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Attributes that identify the item in the Secret Service:
    /// `application=ferricast`, `kind=<service>-<kind>`, `<id attribute>=<id>`.
    #[must_use]
    pub fn attributes(&self) -> Attributes {
        vec![
            ("application", "ferricast".to_owned()),
            ("kind", format!("{}-{}", self.service.id, self.kind)),
            (self.id_attribute, self.id.clone()),
        ]
    }

    /// The item's name in a keyring that names items by one string
    /// (Credential Manager targets, Keychain accounts): `<kind>/<id>`.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}/{}", self.kind, self.id)
    }

    /// The service the secret belongs to.
    #[must_use]
    pub const fn service(&self) -> Service {
        self.service
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum SecretError {
    /// No keyring to talk to (headless session, no Secret Service).
    #[error("no system keyring available: {0}")]
    Unavailable(String),
    /// The keyring is there but refused or failed the request.
    #[error("keyring request failed: {0}")]
    Request(String),
}

pub type SecretFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, SecretError>> + Send + 'a>>;

/// Where secrets are kept.
pub trait SecretBackend: Send + Sync + fmt::Debug {
    /// The secret stored for `entry`, `None` when there is none.
    fn load<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, Option<Vec<u8>>>;
    /// Store `secret` for `entry`, replacing any previous one.
    fn store<'a>(&'a self, entry: &'a Entry, secret: &'a [u8]) -> SecretFuture<'a, ()>;
    /// Remove the secret stored for `entry`, if any.
    fn delete<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, ()>;
}

/// The platform's keyring client. Elsewhere there is none: secrets are
/// not kept, as without a Secret Service.
#[must_use]
pub fn system_keyring() -> Arc<dyn SecretBackend> {
    #[cfg(target_os = "linux")]
    let keyring = freedesktop::SystemKeyring::default();
    #[cfg(target_os = "windows")]
    let keyring = credential_manager::SystemKeyring;
    #[cfg(target_os = "macos")]
    let keyring = keychain::SystemKeyring;
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let keyring = NoKeyring;
    Arc::new(keyring)
}

/// No keyring at all: every request fails as unavailable, so nothing is
/// kept. Backs stores that must not outlive the session.
#[derive(Debug, Default)]
pub struct NoKeyring;

impl SecretBackend for NoKeyring {
    fn load<'a>(&'a self, _entry: &'a Entry) -> SecretFuture<'a, Option<Vec<u8>>> {
        Box::pin(async { Err(SecretError::Unavailable("no keyring in use".into())) })
    }

    fn store<'a>(&'a self, _entry: &'a Entry, _secret: &'a [u8]) -> SecretFuture<'a, ()> {
        Box::pin(async { Err(SecretError::Unavailable("no keyring in use".into())) })
    }

    fn delete<'a>(&'a self, _entry: &'a Entry) -> SecretFuture<'a, ()> {
        Box::pin(async { Err(SecretError::Unavailable("no keyring in use".into())) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AIRPLAY: Service = Service {
        id: "airplay",
        name: "AirPlay",
    };

    #[test]
    fn items_are_named_by_service_kind_and_id() {
        let entry = Entry::new(AIRPLAY, "password", "device-id", "ABC", "label");
        assert_eq!(entry.key(), "password/ABC");
        assert_eq!(
            entry.attributes(),
            vec![
                ("application", "ferricast".to_owned()),
                ("kind", "airplay-password".to_owned()),
                ("device-id", "ABC".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn no_keyring_keeps_nothing() {
        let entry = Entry::new(AIRPLAY, "password", "device-id", "ABC", "label");
        assert!(matches!(
            NoKeyring.load(&entry).await,
            Err(SecretError::Unavailable(_))
        ));
    }

    /// Writes, reads and removes one item of the real keyring:
    /// `cargo test -p ferricast-keyring -- --ignored system_keyring`.
    #[tokio::test]
    #[ignore = "writes to the user's keyring"]
    async fn the_system_keyring_round_trips() {
        let keyring = system_keyring();
        let entry = Entry::new(
            AIRPLAY,
            "password",
            "device-id",
            "ferricast-keyring-self-test",
            "ferricast keyring self-test",
        );
        keyring.store(&entry, b"first").await.unwrap();
        keyring.store(&entry, b"second").await.unwrap();
        assert_eq!(
            keyring.load(&entry).await.unwrap(),
            Some(b"second".to_vec())
        );
        keyring.delete(&entry).await.unwrap();
        assert_eq!(keyring.load(&entry).await.unwrap(), None);
        keyring.delete(&entry).await.unwrap();
    }
}

//! Secrets kept in the system keyring, behind a trait so the credential
//! store can be tested without a real keyring:
//!
//! - Linux: the freedesktop Secret Service (or the Secret portal inside a
//!   sandbox).
//! - Windows: generic credentials of the Credential Manager, per user
//!   (`CredWriteW`; target `ferricast/airplay/<kind>/<id>`).
//! - macOS: generic passwords in the login Keychain (service
//!   `ferricast AirPlay`, account `<kind>/<id>`).

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Attributes identifying a keyring item.
#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "only the Secret Service client (Linux) and the tests read them"
    )
)]
type Attributes = Vec<(&'static str, String)>;

/// A secret the credential store keeps in the keyring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecretEntry<'a> {
    /// Seed of this sender's long-term Ed25519 pairing key, for the identity
    /// with this pairing id (one per data directory).
    IdentitySeed { pairing_id: &'a str },
    /// Access password of the receiver with this device id.
    Password { device_id: &'a str },
}

impl SecretEntry<'_> {
    /// A human-readable name for the item (Secret Service label,
    /// Credential Manager comment).
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows")),
        allow(
            dead_code,
            reason = "only the Secret Service and Credential Manager clients name items"
        )
    )]
    fn label(self) -> String {
        match self {
            Self::IdentitySeed { .. } => "ferricast AirPlay pairing key".to_owned(),
            Self::Password { device_id } => format!("ferricast AirPlay password for {device_id}"),
        }
    }

    /// Attributes that identify the keyring item.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            dead_code,
            reason = "only the Secret Service client (Linux) and the tests read them"
        )
    )]
    fn attributes(self) -> Attributes {
        let mut attributes = vec![("application", "ferricast".to_owned())];
        match self {
            Self::IdentitySeed { pairing_id } => {
                attributes.push(("kind", "airplay-identity-seed".to_owned()));
                attributes.push(("pairing-id", pairing_id.to_owned()));
            }
            Self::Password { device_id } => {
                attributes.push(("kind", "airplay-password".to_owned()));
                attributes.push(("device-id", device_id.to_owned()));
            }
        }
        attributes
    }

    /// The item's name in a keyring that names items by one string
    /// (Credential Manager targets, Keychain accounts):
    /// `identity-seed/<pairing id>`, `password/<device id>`.
    #[cfg_attr(
        not(any(target_os = "windows", target_os = "macos", test)),
        allow(
            dead_code,
            reason = "only the Credential Manager and Keychain clients name items by one string"
        )
    )]
    fn key(self) -> String {
        match self {
            Self::IdentitySeed { pairing_id } => format!("identity-seed/{pairing_id}"),
            Self::Password { device_id } => format!("password/{device_id}"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SecretError {
    /// No keyring to talk to (headless session, no Secret Service).
    #[error("no system keyring available: {0}")]
    Unavailable(String),
    /// The keyring is there but refused or failed the request.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows", target_os = "macos")),
        allow(
            dead_code,
            reason = "only the keyring clients (Linux, Windows, macOS) fail requests"
        )
    )]
    #[error("keyring request failed: {0}")]
    Request(String),
}

pub(crate) type SecretFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, SecretError>> + Send + 'a>>;

/// Where secrets are kept.
pub(crate) trait SecretBackend: Send + Sync + fmt::Debug {
    /// The secret stored for `entry`, `None` when there is none.
    fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>>;
    /// Store `secret` for `entry`, replacing any previous one.
    fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()>;
    /// Remove the secret stored for `entry`, if any.
    fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()>;
}

/// The platform's keyring client. Elsewhere there is none: secrets are
/// not kept, as without a Secret Service.
pub(crate) fn system_keyring() -> Arc<dyn SecretBackend> {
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

/// The Windows Credential Manager: one generic credential per secret, in
/// the user's vault (DPAPI-encrypted, roams with the profile only when
/// the domain allows it).
#[cfg(target_os = "windows")]
mod credential_manager {
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{
        CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
        CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    use super::{SecretBackend, SecretEntry, SecretError, SecretFuture};

    /// The Credential Manager of the signed-in user. Its calls are local
    /// and do not prompt, so they run on the calling task.
    #[derive(Debug)]
    pub(crate) struct SystemKeyring;

    /// `ferricast/airplay/identity-seed/<pairing id>`.
    fn target(entry: SecretEntry<'_>) -> HSTRING {
        HSTRING::from(format!("ferricast/airplay/{}", entry.key()))
    }

    fn failed(what: &str, error: &windows::core::Error) -> SecretError {
        SecretError::Request(format!("{what}: {error}"))
    }

    fn not_found(error: &windows::core::Error) -> bool {
        error.code() == ERROR_NOT_FOUND.to_hresult()
    }

    fn load(entry: SecretEntry<'_>) -> Result<Option<Vec<u8>>, SecretError> {
        let target = target(entry);
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is a NUL-terminated wide string that outlives
        // the call; `credential` is a valid out-pointer.
        let read = unsafe { CredReadW(&target, CRED_TYPE_GENERIC, None, &raw mut credential) };
        match read {
            Ok(()) => {}
            Err(error) if not_found(&error) => return Ok(None),
            Err(error) => return Err(failed("CredReadW", &error)),
        }
        if credential.is_null() {
            return Ok(None);
        }
        // SAFETY: CredReadW succeeded: `credential` points at a
        // CREDENTIALW whose blob holds `CredentialBlobSize` bytes; both
        // stay valid until the CredFree below, after the copy.
        let secret = unsafe {
            let found = &*credential;
            let secret = if found.CredentialBlob.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(found.CredentialBlob, found.CredentialBlobSize as usize)
                    .to_vec()
            };
            CredFree(credential.cast_const().cast());
            secret
        };
        Ok(Some(secret))
    }

    fn store(entry: SecretEntry<'_>, secret: &[u8]) -> Result<(), SecretError> {
        let target = target(entry);
        let comment = HSTRING::from(entry.label());
        let size = u32::try_from(secret.len())
            .map_err(|_| SecretError::Request("the secret is too large".into()))?;
        let mut blob = secret.to_vec();
        let credential = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_ptr().cast_mut()),
            Comment: PWSTR(comment.as_ptr().cast_mut()),
            CredentialBlobSize: size,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..CREDENTIALW::default()
        };
        // SAFETY: every pointer in `credential` (target, comment, blob)
        // points into a value alive for the whole call; CredWriteW only
        // reads them and replaces any credential of that target.
        unsafe { CredWriteW(&raw const credential, 0) }.map_err(|e| failed("CredWriteW", &e))
    }

    fn delete(entry: SecretEntry<'_>) -> Result<(), SecretError> {
        let target = target(entry);
        // SAFETY: `target` is a NUL-terminated wide string that outlives
        // the call.
        match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) } {
            Err(error) if !not_found(&error) => Err(failed("CredDeleteW", &error)),
            Ok(()) | Err(_) => Ok(()),
        }
    }

    impl SecretBackend for SystemKeyring {
        fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
            let result = load(entry);
            Box::pin(async move { result })
        }

        fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()> {
            let result = store(entry, secret);
            Box::pin(async move { result })
        }

        fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
            let result = delete(entry);
            if let Err(error) = &result {
                tracing::warn!(%error, ?entry, "cannot remove a secret from the Credential Manager");
            }
            Box::pin(async move { result })
        }
    }
}

/// The macOS login Keychain: one generic password per secret.
#[cfg(target_os = "macos")]
mod keychain {
    use security_framework::base::Error;
    use security_framework::passwords;

    use super::{SecretBackend, SecretEntry, SecretError, SecretFuture};

    /// The Keychain item service every ferricast secret is filed under.
    const SERVICE: &str = "ferricast AirPlay";
    /// `errSecItemNotFound`.
    const ITEM_NOT_FOUND: i32 = -25300;

    /// The signed-in user's default (login) Keychain. A locked Keychain
    /// or an access prompt blocks, so requests run on the blocking pool.
    #[derive(Debug)]
    pub(crate) struct SystemKeyring;

    fn failed(what: &str, error: Error) -> SecretError {
        SecretError::Request(format!("{what}: {error}"))
    }

    async fn blocking<T: Send + 'static>(
        job: impl FnOnce() -> Result<T, SecretError> + Send + 'static,
    ) -> Result<T, SecretError> {
        tokio::task::spawn_blocking(job)
            .await
            .map_err(|error| SecretError::Request(format!("Keychain request: {error}")))?
    }

    impl SecretBackend for SystemKeyring {
        fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
            let account = entry.key();
            Box::pin(blocking(move || {
                match passwords::get_generic_password(SERVICE, &account) {
                    Ok(secret) => Ok(Some(secret)),
                    Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                    Err(error) => Err(failed("SecItemCopyMatching", error)),
                }
            }))
        }

        fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()> {
            let account = entry.key();
            let secret = secret.to_vec();
            Box::pin(blocking(move || {
                passwords::set_generic_password(SERVICE, &account, &secret)
                    .map_err(|error| failed("SecItemAdd", error))
            }))
        }

        fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
            let account = entry.key();
            Box::pin(async move {
                let result =
                    blocking(
                        move || match passwords::delete_generic_password(SERVICE, &account) {
                            Err(error) if error.code() != ITEM_NOT_FOUND => {
                                Err(failed("SecItemDelete", error))
                            }
                            Ok(()) | Err(_) => Ok(()),
                        },
                    )
                    .await;
                if let Err(error) = &result {
                    tracing::warn!(%error, ?entry, "cannot remove a secret from the Keychain");
                }
                result
            })
        }
    }
}

/// The freedesktop Secret Service (or Secret portal) client.
#[cfg(target_os = "linux")]
mod freedesktop {
    use std::fmt;
    use std::future::Future;
    use std::time::Duration;

    use tokio::sync::OnceCell;
    use tracing::{debug, warn};

    use super::{SecretBackend, SecretEntry, SecretError, SecretFuture};

    /// Upper bound for reaching the Secret Service. D-Bus activation of a
    /// missing service can otherwise stall a connection attempt for ~25 s.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
    /// Upper bound for one keyring request. Generous because unlocking a
    /// locked collection waits for the user to answer the unlock prompt.
    const REQUEST_TIMEOUT: Duration = Duration::from_mins(1);

    /// The system keyring, connected on first use. A failed connection is
    /// remembered so a keyring-less session pays the timeout once.
    #[derive(Default)]
    pub(crate) struct SystemKeyring {
        keyring: OnceCell<Option<oo7::Keyring>>,
    }

    impl fmt::Debug for SystemKeyring {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("SystemKeyring")
                .field("connected", &self.keyring.get().map(Option::is_some))
                .finish()
        }
    }

    impl SystemKeyring {
        async fn keyring(&self) -> Result<&oo7::Keyring, SecretError> {
            self.keyring
                .get_or_init(|| async {
                    match tokio::time::timeout(CONNECT_TIMEOUT, oo7::Keyring::new()).await {
                        Ok(Ok(keyring)) => Some(keyring),
                        Ok(Err(e)) => {
                            debug!(error = %e, "cannot open the system keyring");
                            None
                        }
                        Err(_) => {
                            debug!("timed out opening the system keyring");
                            None
                        }
                    }
                })
                .await
                .as_ref()
                .ok_or_else(|| {
                    SecretError::Unavailable("no Secret Service on the session bus".into())
                })
        }

        async fn request<T>(
            &self,
            what: &str,
            op: impl Future<Output = oo7::Result<T>>,
        ) -> Result<T, SecretError> {
            match tokio::time::timeout(REQUEST_TIMEOUT, op).await {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(e)) => Err(SecretError::Request(format!("{what}: {e}"))),
                Err(_) => Err(SecretError::Request(format!("{what}: timed out"))),
            }
        }
    }

    impl SecretBackend for SystemKeyring {
        fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
            Box::pin(async move {
                let keyring = self.keyring().await?;
                let items = self
                    .request("search", keyring.search_items(&entry.attributes()))
                    .await?;
                let Some(item) = items.first() else {
                    return Ok(None);
                };
                if self.request("lock state", item.is_locked()).await? {
                    self.request("unlock", item.unlock()).await?;
                }
                let secret = self.request("read secret", item.secret()).await?;
                Ok(Some(secret.as_bytes().to_vec()))
            })
        }

        fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()> {
            Box::pin(async move {
                let keyring = self.keyring().await?;
                self.request("unlock", keyring.unlock()).await?;
                self.request(
                    "store secret",
                    keyring.create_item(&entry.label(), &entry.attributes(), secret, true),
                )
                .await
            })
        }

        fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
            Box::pin(async move {
                let keyring = self.keyring().await?;
                let result = self
                    .request("delete secret", keyring.delete(&entry.attributes()))
                    .await;
                if let Err(e) = &result {
                    warn!(error = %e, ?entry, "cannot remove a secret from the keyring");
                }
                result
            })
        }
    }
}

/// No keyring at all: every request fails as unavailable, so nothing is
/// kept. Backs stores that must not outlive the session.
#[derive(Debug, Default)]
pub(crate) struct NoKeyring;

impl SecretBackend for NoKeyring {
    fn load<'a>(&'a self, _entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
        Box::pin(async { Err(SecretError::Unavailable("no keyring in use".into())) })
    }

    fn store<'a>(&'a self, _entry: SecretEntry<'a>, _secret: &'a [u8]) -> SecretFuture<'a, ()> {
        Box::pin(async { Err(SecretError::Unavailable("no keyring in use".into())) })
    }

    fn delete<'a>(&'a self, _entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
        Box::pin(async { Err(SecretError::Unavailable("no keyring in use".into())) })
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! In-memory backends for tests.

    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::{Attributes, SecretBackend, SecretEntry, SecretFuture};

    /// A keyring kept in memory.
    #[derive(Debug, Default)]
    pub(crate) struct MemoryKeyring {
        items: Mutex<HashMap<Attributes, Vec<u8>>>,
    }

    impl MemoryKeyring {
        pub(crate) fn get(&self, entry: SecretEntry<'_>) -> Option<Vec<u8>> {
            self.items
                .lock()
                .expect("invariant: no test panics while holding the lock")
                .get(&entry.attributes())
                .cloned()
        }
    }

    impl SecretBackend for MemoryKeyring {
        fn load<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, Option<Vec<u8>>> {
            let value = self.get(entry);
            Box::pin(async move { Ok(value) })
        }

        fn store<'a>(&'a self, entry: SecretEntry<'a>, secret: &'a [u8]) -> SecretFuture<'a, ()> {
            self.items
                .lock()
                .expect("invariant: no test panics while holding the lock")
                .insert(entry.attributes(), secret.to_vec());
            Box::pin(async { Ok(()) })
        }

        fn delete<'a>(&'a self, entry: SecretEntry<'a>) -> SecretFuture<'a, ()> {
            self.items
                .lock()
                .expect("invariant: no test panics while holding the lock")
                .remove(&entry.attributes());
            Box::pin(async { Ok(()) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SecretEntry;

    #[test]
    fn single_string_keyrings_name_each_secret_apart() {
        let seed = SecretEntry::IdentitySeed { pairing_id: "ABC" };
        let password = SecretEntry::Password { device_id: "ABC" };
        assert_eq!(seed.key(), "identity-seed/ABC");
        assert_eq!(password.key(), "password/ABC");
    }

    /// Writes, reads and removes one item of the real keyring:
    /// `cargo test -p ferricast-airplay -- --ignored system_keyring`.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test]
    #[ignore = "writes to the user's keyring"]
    async fn the_system_keyring_round_trips() {
        let keyring = super::system_keyring();
        let entry = SecretEntry::Password {
            device_id: "ferricast-keyring-self-test",
        };
        keyring.store(entry, b"first").await.unwrap();
        keyring.store(entry, b"second").await.unwrap();
        assert_eq!(keyring.load(entry).await.unwrap(), Some(b"second".to_vec()));
        keyring.delete(entry).await.unwrap();
        assert_eq!(keyring.load(entry).await.unwrap(), None);
        keyring.delete(entry).await.unwrap();
    }
}

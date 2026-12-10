//! The freedesktop Secret Service (or Secret portal) client.

use std::fmt;
use std::future::Future;
use std::time::Duration;

use tokio::sync::OnceCell;
use tracing::{debug, warn};

use super::{Entry, SecretBackend, SecretError, SecretFuture};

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
    fn load<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, Option<Vec<u8>>> {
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

    fn store<'a>(&'a self, entry: &'a Entry, secret: &'a [u8]) -> SecretFuture<'a, ()> {
        Box::pin(async move {
            let keyring = self.keyring().await?;
            self.request("unlock", keyring.unlock()).await?;
            self.request(
                "store secret",
                keyring.create_item(entry.label(), &entry.attributes(), secret, true),
            )
            .await
        })
    }

    fn delete<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, ()> {
        Box::pin(async move {
            let keyring = self.keyring().await?;
            let result = self
                .request("delete secret", keyring.delete(&entry.attributes()))
                .await;
            if let Err(e) = &result {
                warn!(error = %e, key = %entry.key(), "cannot remove a secret from the keyring");
            }
            result
        })
    }
}

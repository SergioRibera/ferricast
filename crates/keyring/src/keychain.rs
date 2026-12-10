//! The macOS login Keychain: one generic password per secret.

use security_framework::base::Error;
use security_framework::passwords;

use super::{Entry, SecretBackend, SecretError, SecretFuture};

/// `errSecItemNotFound`.
const ITEM_NOT_FOUND: i32 = -25300;

/// The signed-in user's default (login) Keychain. A locked Keychain
/// or an access prompt blocks, so requests run on the blocking pool.
#[derive(Debug)]
pub(crate) struct SystemKeyring;

/// The Keychain item service a secret is filed under: `ferricast AirPlay`.
fn service(entry: &Entry) -> String {
    format!("ferricast {}", entry.service().name)
}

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
    fn load<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, Option<Vec<u8>>> {
        let (service, account) = (service(entry), entry.key());
        Box::pin(blocking(move || {
            match passwords::get_generic_password(&service, &account) {
                Ok(secret) => Ok(Some(secret)),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                Err(error) => Err(failed("SecItemCopyMatching", error)),
            }
        }))
    }

    fn store<'a>(&'a self, entry: &'a Entry, secret: &'a [u8]) -> SecretFuture<'a, ()> {
        let (service, account) = (service(entry), entry.key());
        let secret = secret.to_vec();
        Box::pin(blocking(move || {
            passwords::set_generic_password(&service, &account, &secret)
                .map_err(|error| failed("SecItemAdd", error))
        }))
    }

    fn delete<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, ()> {
        let (service, account) = (service(entry), entry.key());
        Box::pin(async move {
            let result =
                blocking(
                    move || match passwords::delete_generic_password(&service, &account) {
                        Err(error) if error.code() != ITEM_NOT_FOUND => {
                            Err(failed("SecItemDelete", error))
                        }
                        Ok(()) | Err(_) => Ok(()),
                    },
                )
                .await;
            if let Err(error) = &result {
                tracing::warn!(%error, key = %entry.key(), "cannot remove a secret from the Keychain");
            }
            result
        })
    }
}

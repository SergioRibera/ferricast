//! The Windows Credential Manager: one generic credential per secret, in
//! the user's vault (DPAPI-encrypted, roams with the profile only when
//! the domain allows it).

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
    CredReadW, CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

use super::{Entry, SecretBackend, SecretError, SecretFuture};

/// The Credential Manager of the signed-in user. Its calls are local
/// and do not prompt, so they run on the calling task.
#[derive(Debug)]
pub(crate) struct SystemKeyring;

/// `ferricast/<service>/<kind>/<id>`.
fn target(entry: &Entry) -> HSTRING {
    HSTRING::from(format!("ferricast/{}/{}", entry.service().id, entry.key()))
}

fn failed(what: &str, error: &windows::core::Error) -> SecretError {
    SecretError::Request(format!("{what}: {error}"))
}

fn not_found(error: &windows::core::Error) -> bool {
    error.code() == ERROR_NOT_FOUND.to_hresult()
}

fn load(entry: &Entry) -> Result<Option<Vec<u8>>, SecretError> {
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

fn store(entry: &Entry, secret: &[u8]) -> Result<(), SecretError> {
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

fn delete(entry: &Entry) -> Result<(), SecretError> {
    let target = target(entry);
    // SAFETY: `target` is a NUL-terminated wide string that outlives
    // the call.
    match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) } {
        Err(error) if !not_found(&error) => Err(failed("CredDeleteW", &error)),
        Ok(()) | Err(_) => Ok(()),
    }
}

impl SecretBackend for SystemKeyring {
    fn load<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, Option<Vec<u8>>> {
        let result = load(entry);
        Box::pin(async move { result })
    }

    fn store<'a>(&'a self, entry: &'a Entry, secret: &'a [u8]) -> SecretFuture<'a, ()> {
        let result = store(entry, secret);
        Box::pin(async move { result })
    }

    fn delete<'a>(&'a self, entry: &'a Entry) -> SecretFuture<'a, ()> {
        let result = delete(entry);
        if let Err(error) = &result {
            tracing::warn!(%error, key = %entry.key(), "cannot remove a secret from the Credential Manager");
        }
        Box::pin(async move { result })
    }
}

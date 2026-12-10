//! Cast device authentication (`urn:x-cast:com.google.cast.tp.deviceauth`)
//! with a device certificate the user owns.
//!
//! Chrome and the Android Cast SDK challenge every receiver right after
//! the TLS handshake and only go on when the answer is signed by a
//! device certificate chaining to Google's Cast root. Ferricast ships no
//! such certificate; [`DeviceAuth`] loads one the user points it at
//! (for instance, the one of a Cast device they own).
//!
//! The exchange follows openscreen
//! `cast/receiver/channel/device_auth_namespace_handler.cc` (receiver)
//! and `cast/sender/channel/cast_auth_util.cc` (sender), and Chromium
//! `components/media_router/common/providers/cast/channel/cast_auth_util.cc`:
//!
//! - The signed bytes are `sender_nonce || DER(receiver TLS certificate)`,
//!   nonce first, an absent nonce counting as empty. The sender rebuilds
//!   them from the nonce echoed in the response and the certificate it
//!   saw in the handshake.
//! - The signature is RSASSA-PKCS1-v1_5 over the challenge's hash
//!   (`SHA256` from Chrome); a PSS request gets
//!   `SIGNATURE_ALGORITHM_UNAVAILABLE`. `ring` only signs PKCS#1 v1.5
//!   with SHA-2, so a SHA-1 request (the proto default, which Chrome
//!   overrides) gets the same error.
//! - The response carries the device certificate, then the
//!   intermediates up to (not including) the Cast root, the echoed
//!   nonce and the CRL bundle if any; senders treat a missing CRL as
//!   optional.
//! - A message that is not a lone challenge is ignored.

mod proto;
#[cfg(test)]
mod tests;
mod x509;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use prost::Message as _;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use rustls::pki_types::pem::{self, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

pub use x509::X509Error;

use proto::{AuthErrorType, AuthResponse, DeviceAuthMessage, HashAlgorithm, SignatureAlgorithm};

/// The files device authentication is loaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceAuthFiles {
    /// The device certificate and its intermediates, PEM (any order), or
    /// the device certificate alone as DER.
    pub certificates: PathBuf,
    /// The device certificate's RSA private key, PEM or DER, PKCS#8 or
    /// PKCS#1.
    pub key: PathBuf,
    /// A serialized `CrlBundle` to hand to senders, if any.
    pub crl: Option<PathBuf>,
}

/// Which of the files an error is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Certificate,
    Key,
    Crl,
}

impl fmt::Display for FileKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Certificate => "certificate",
            Self::Key => "key",
            Self::Crl => "revocation list",
        })
    }
}

/// Why device authentication could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum DeviceAuthError {
    #[error("cannot read the {kind} file {}: {source}", path.display())]
    Read {
        kind: FileKind,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the {kind} file is not valid PEM: {source}")]
    Pem {
        kind: FileKind,
        #[source]
        source: pem::Error,
    },
    #[error("the certificate file holds no certificate")]
    NoCertificate,
    #[error("certificate {index} of the file cannot be read: {source}")]
    Certificate {
        index: usize,
        #[source]
        source: X509Error,
    },
    #[error("the key file holds no private key")]
    NoKey,
    #[error("the key is not an RSA key")]
    NotRsa,
    #[error("the RSA key cannot be used: {source}")]
    Key {
        #[source]
        source: ring::error::KeyRejected,
    },
    #[error("the key does not belong to any certificate in the file")]
    KeyMismatch,
}

/// A device certificate chain and its key, ready to answer challenges.
/// Cheap to clone.
#[derive(Clone)]
pub struct DeviceAuth {
    inner: Arc<Inner>,
}

struct Inner {
    /// Device certificate first, then intermediates toward the root.
    chain: Vec<Vec<u8>>,
    key: RsaKeyPair,
    crl: Option<Vec<u8>>,
    common_name: Option<String>,
    not_after: SystemTime,
}

impl fmt::Debug for DeviceAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceAuth")
            .field("common_name", &self.inner.common_name)
            .field("chain_len", &self.inner.chain.len())
            .field("crl", &self.inner.crl.is_some())
            .finish_non_exhaustive()
    }
}

impl DeviceAuth {
    /// Load the chain, the key and the optional CRL from `files`.
    ///
    /// An expired device certificate loads (senders decide), with a
    /// warning in the log; see [`Self::is_expired`].
    ///
    /// # Errors
    ///
    /// [`DeviceAuthError`] when a file cannot be read or parsed, the key
    /// is not RSA or matches no certificate in the file.
    pub fn load(files: &DeviceAuthFiles) -> Result<Self, DeviceAuthError> {
        let certificates = read(FileKind::Certificate, &files.certificates)?;
        let key = read(FileKind::Key, &files.key)?;
        let crl = files
            .crl
            .as_deref()
            .map(|path| read(FileKind::Crl, path))
            .transpose()?;
        Self::from_bytes(&certificates, &key, crl)
    }

    /// Like [`Self::load`], from file contents.
    ///
    /// # Errors
    ///
    /// As [`Self::load`], except for reading.
    pub fn from_bytes(
        certificates: &[u8],
        key: &[u8],
        crl: Option<Vec<u8>>,
    ) -> Result<Self, DeviceAuthError> {
        let ders = certificate_ders(certificates)?;
        let parsed = ders
            .iter()
            .enumerate()
            .map(|(index, der)| {
                x509::Certificate::parse(der)
                    .map_err(|source| DeviceAuthError::Certificate { index, source })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let key = rsa_key(key)?;
        let (leaf_index, leaf) = parsed
            .iter()
            .enumerate()
            .find(|(_, c)| c.is_rsa() && c.public_key == key.public().as_ref())
            .ok_or(DeviceAuthError::KeyMismatch)?;
        let chain = order_chain(&parsed, leaf_index);
        let auth = Self {
            inner: Arc::new(Inner {
                chain: chain.iter().map(|c| c.der.to_vec()).collect(),
                common_name: leaf.common_name(),
                not_after: leaf.not_after,
                key,
                crl: crl.filter(|crl| !crl.is_empty()),
            }),
        };
        if auth.is_expired() {
            tracing::warn!(
                device = auth.common_name().unwrap_or("?"),
                "Chromecast receiver: the device certificate has expired; senders may refuse it"
            );
        }
        Ok(auth)
    }

    /// The device certificate's common name.
    #[must_use]
    pub fn common_name(&self) -> Option<&str> {
        self.inner.common_name.as_deref()
    }

    /// When the device certificate expires.
    #[must_use]
    pub fn not_after(&self) -> SystemTime {
        self.inner.not_after
    }

    /// Whether the device certificate has expired.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        SystemTime::now() > self.inner.not_after
    }

    /// Whether a CRL bundle is sent along.
    #[must_use]
    pub fn has_crl(&self) -> bool {
        self.inner.crl.is_some()
    }

    /// The certificates sent to senders: device first.
    #[must_use]
    pub fn chain(&self) -> &[Vec<u8>] {
        &self.inner.chain
    }

    /// The encoded reply to a `deviceauth` payload, or `None` when the
    /// payload is not a lone challenge (openscreen ignores those too).
    pub(crate) fn answer(&self, payload: &[u8], tls_cert_der: &[u8]) -> Option<Vec<u8>> {
        let DeviceAuthMessage {
            challenge: Some(challenge),
            response: None,
            error: None,
        } = DeviceAuthMessage::decode(payload).ok()?
        else {
            return None;
        };
        let signature_algorithm = challenge.signature_algorithm.map_or(
            Ok(SignatureAlgorithm::RsassaPkcs1v15),
            SignatureAlgorithm::try_from,
        );
        let hash_algorithm = challenge
            .hash_algorithm
            .map_or(Ok(HashAlgorithm::Sha1), HashAlgorithm::try_from);
        let reply = match (signature_algorithm, hash_algorithm) {
            (
                Ok(SignatureAlgorithm::Unspecified | SignatureAlgorithm::RsassaPkcs1v15),
                Ok(HashAlgorithm::Sha256),
            ) => self.respond(challenge.sender_nonce, tls_cert_der),
            (sig, hash) => {
                tracing::info!(
                    ?sig,
                    ?hash,
                    "Chromecast receiver: device-auth challenge asks for an algorithm we cannot sign with"
                );
                DeviceAuthMessage::error(AuthErrorType::SignatureAlgorithmUnavailable)
            }
        };
        Some(reply.encode_to_vec())
    }

    fn respond(&self, sender_nonce: Option<Vec<u8>>, tls_cert_der: &[u8]) -> DeviceAuthMessage {
        let nonce = sender_nonce.as_deref().unwrap_or_default();
        let mut signed = Vec::with_capacity(nonce.len() + tls_cert_der.len());
        signed.extend_from_slice(nonce);
        signed.extend_from_slice(tls_cert_der);
        let key = &self.inner.key;
        let mut signature = vec![0; key.public().modulus_len()];
        if let Err(e) = key.sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            &signed,
            &mut signature,
        ) {
            tracing::warn!(%e, "Chromecast receiver: signing the device-auth challenge failed");
            return DeviceAuthMessage::error(AuthErrorType::InternalError);
        }
        let (device, intermediates) = self
            .inner
            .chain
            .split_first()
            .map(|(device, rest)| (device.clone(), rest.to_vec()))
            .unwrap_or_default();
        DeviceAuthMessage {
            response: Some(AuthResponse {
                signature,
                client_auth_certificate: device,
                intermediate_certificate: intermediates,
                signature_algorithm: Some(SignatureAlgorithm::RsassaPkcs1v15 as i32),
                sender_nonce,
                hash_algorithm: Some(HashAlgorithm::Sha256 as i32),
                crl: self.inner.crl.clone(),
            }),
            ..DeviceAuthMessage::default()
        }
    }
}

/// The reply for a receiver without device authentication:
/// `AuthError { INTERNAL_ERROR }`, whatever the sender sent.
pub(crate) fn unsigned_reply() -> Vec<u8> {
    DeviceAuthMessage::error(AuthErrorType::InternalError).encode_to_vec()
}

/// The device certificate, then each issuer found among `certs`, up to
/// but not including a self-issued root (senders hold the roots). Any
/// other certificate is left out.
fn order_chain<'c, 'a>(
    certs: &'c [x509::Certificate<'a>],
    leaf: usize,
) -> Vec<&'c x509::Certificate<'a>> {
    let mut chain = Vec::with_capacity(certs.len());
    let mut current = certs.get(leaf);
    while let Some(cert) = current {
        chain.push(cert);
        if cert.is_self_issued() {
            break;
        }
        current = certs.iter().find(|c| {
            c.subject == cert.issuer
                && !c.is_self_issued()
                && !chain.iter().any(|seen| std::ptr::eq(*seen, *c))
        });
    }
    if chain.len() < certs.len() {
        tracing::debug!(
            ignored = certs.len() - chain.len(),
            "Chromecast receiver: certificates outside the device's chain left out"
        );
    }
    chain
}

fn read(kind: FileKind, path: &Path) -> Result<Vec<u8>, DeviceAuthError> {
    std::fs::read(path).map_err(|source| DeviceAuthError::Read {
        kind,
        path: path.to_owned(),
        source,
    })
}

fn is_pem(bytes: &[u8]) -> bool {
    bytes.windows(11).any(|w| w == b"-----BEGIN ")
}

/// Every certificate of a PEM file, or the one DER certificate.
fn certificate_ders(bytes: &[u8]) -> Result<Vec<Vec<u8>>, DeviceAuthError> {
    let ders = if is_pem(bytes) {
        CertificateDer::pem_slice_iter(bytes)
            .map(|cert| cert.map(|c| c.to_vec()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| DeviceAuthError::Pem {
                kind: FileKind::Certificate,
                source,
            })?
    } else {
        vec![bytes.to_vec()]
    };
    if ders.is_empty() {
        return Err(DeviceAuthError::NoCertificate);
    }
    Ok(ders)
}

/// The RSA key of a PEM or DER file, PKCS#8 or PKCS#1.
fn rsa_key(bytes: &[u8]) -> Result<RsaKeyPair, DeviceAuthError> {
    let key = if is_pem(bytes) {
        PrivateKeyDer::from_pem_slice(bytes).map_err(|e| match e {
            pem::Error::NoItemsFound => DeviceAuthError::NoKey,
            source => DeviceAuthError::Pem {
                kind: FileKind::Key,
                source,
            },
        })?
    } else {
        PrivateKeyDer::try_from(bytes).map_err(|_| DeviceAuthError::NoKey)?
    };
    let parsed = match &key {
        PrivateKeyDer::Pkcs1(der) => RsaKeyPair::from_der(der.secret_pkcs1_der()),
        PrivateKeyDer::Pkcs8(der) if x509::is_rsa_pkcs8(der.secret_pkcs8_der()) => {
            RsaKeyPair::from_pkcs8(der.secret_pkcs8_der())
        }
        PrivateKeyDer::Pkcs8(_) | PrivateKeyDer::Sec1(_) => return Err(DeviceAuthError::NotRsa),
        // `PrivateKeyDer` is non-exhaustive; nothing else is a key we know.
        _ => return Err(DeviceAuthError::NoKey),
    };
    parsed.map_err(|source| DeviceAuthError::Key { source })
}

//! Self-signed TLS material for the receiver-side server.
//!
//! Generated in memory, never written to disk. Without device
//! authentication the certificate is long-lived and made once per
//! receiver, which interoperates with senders that skip device
//! authentication (VLC, `Stream2Chromecast`, `BubbleUPnP`, the Cast
//! SDK in dev mode, …).
//!
//! With device authentication the certificate doubles as the
//! signature's expiry, so it must pass the sender's peer-certificate
//! checks: valid now, and `notAfter` at most four days ahead
//! (`kMaxSelfSignedCertLifetimeInDays = 4` in openscreen
//! `cast/sender/channel/cast_auth_util.cc` and Chromium
//! `components/media_router/common/providers/cast/channel/cast_auth_util.cc`).
//! openscreen's own receiver (`cast/receiver/channel/static_credentials.cc`)
//! issues a three-day certificate; this one spans three days as well,
//! starting a day back to tolerate senders whose clock runs late, and
//! is replaced once it has a day left.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, KeyUsagePurpose};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::ServerConfig;

use ferricast_core::{FerricastError, Result};

const DAY: Duration = Duration::from_hours(24);
/// How far back a short-lived certificate starts.
const BACKDATE: Duration = DAY;
/// How far ahead a short-lived certificate ends.
const LIFETIME_AHEAD: Duration = Duration::from_hours(48);
/// A short-lived certificate is replaced once it has this long left.
const RENEW_BEFORE_EXPIRY: Duration = DAY;

/// Which kind of certificate the receiver presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lifetime {
    /// Valid for decades; senders do not look at it.
    LongLived,
    /// Valid for three days around now, as device authentication needs.
    ShortLived,
}

/// The TLS server configuration and the certificate it presents.
pub(crate) struct TlsIdentity {
    pub(crate) config: Arc<ServerConfig>,
    /// DER of the presented certificate: device authentication signs it.
    pub(crate) cert_der: Vec<u8>,
    /// When to replace this identity; `None` for a long-lived one.
    renew_at: Option<SystemTime>,
}

impl TlsIdentity {
    /// A fresh identity. Subject Alternative Names cover the loopback
    /// and every IP we might advertise on; senders don't validate them
    /// but strict TLS stacks (VLC mobile's `GnuTLS`) want a well-formed
    /// list.
    pub(crate) fn generate(
        advertised_ips: &[std::net::IpAddr],
        lifetime: Lifetime,
    ) -> Result<Self> {
        let mut params = CertificateParams::new(
            std::iter::once("localhost".to_string())
                .chain(advertised_ips.iter().map(std::string::ToString::to_string))
                .collect::<Vec<_>>(),
        )
        .map_err(|e| FerricastError::Receiver(format!("rcgen params: {e}")))?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "ferricast-receiver");
        params.distinguished_name = dn;

        let renew_at = match lifetime {
            Lifetime::LongLived => None,
            Lifetime::ShortLived => {
                let now = SystemTime::now();
                let not_before = now.checked_sub(BACKDATE).unwrap_or(now);
                let not_after = now + LIFETIME_AHEAD;
                params.not_before = offset_date_time(not_before)?;
                params.not_after = offset_date_time(not_after)?;
                params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
                Some(not_after.checked_sub(RENEW_BEFORE_EXPIRY).unwrap_or(now))
            }
        };

        let key_pair = KeyPair::generate()
            .map_err(|e| FerricastError::Receiver(format!("rcgen keypair: {e}")))?;
        let cert = params
            .self_signed(&key_pair)
            .map_err(|e| FerricastError::Receiver(format!("rcgen self-sign: {e}")))?;
        let cert_der = cert.der().to_vec();
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der()));

        // The process-wide provider when the app installed one, `ring`
        // otherwise (rustls cannot pick one itself with both built in).
        let provider = CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| FerricastError::Receiver(format!("rustls protocol versions: {e}")))?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert_der.clone())], key_der)
            .map_err(|e| FerricastError::Receiver(format!("rustls server config: {e}")))?;
        Ok(Self {
            config: Arc::new(config),
            cert_der,
            renew_at,
        })
    }

    /// Whether this identity is due for replacement at `now`.
    pub(crate) fn is_due(&self, now: SystemTime) -> bool {
        self.renew_at.is_some_and(|at| now >= at)
    }
}

fn offset_date_time(at: SystemTime) -> Result<time::OffsetDateTime> {
    let secs = at
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .ok_or_else(|| FerricastError::Receiver("system clock before 1970".into()))?;
    time::OffsetDateTime::from_unix_timestamp(secs)
        .map_err(|e| FerricastError::Receiver(format!("certificate validity: {e}")))
}

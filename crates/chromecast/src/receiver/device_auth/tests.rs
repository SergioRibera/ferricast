use std::time::Duration;

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, IsCa, KeyPair, KeyUsagePurpose,
    PKCS_ECDSA_P256_SHA256, PKCS_RSA_SHA256,
};
use ring::signature::{ECDSA_P256_SHA256_ASN1, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

use super::proto::{AuthChallenge, AuthErrorType};
use super::*;
use crate::receiver::tls::{Lifetime, TlsIdentity};

const DEVICE_KEY: &[u8] = include_bytes!("testdata/device-key.pk8.pem");
const OTHER_KEY: &[u8] = include_bytes!("testdata/other-key.pk1.pem");
/// `kMaxSelfSignedCertLifetimeInDays` in the senders.
const SENDER_MAX_LIFETIME: Duration = Duration::from_hours(96);

struct TestChain {
    root: Certificate,
    intermediate: Certificate,
    device: Certificate,
}

impl TestChain {
    /// Throwaway root → intermediate → device chain; the device key is
    /// the RSA fixture, as Cast device keys are RSA.
    fn new(device_not_after: Option<time::OffsetDateTime>) -> Self {
        let root_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let root = ca_params("Test Cast Root CA")
            .self_signed(&root_key)
            .unwrap();
        let intermediate_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let intermediate = ca_params("Test Cast Intermediate")
            .signed_by(&intermediate_key, &root, &root_key)
            .unwrap();
        let device_key = KeyPair::from_pkcs8_pem_and_sign_algo(
            std::str::from_utf8(DEVICE_KEY).unwrap(),
            &PKCS_RSA_SHA256,
        )
        .unwrap();
        let mut device_params = CertificateParams::default();
        device_params
            .distinguished_name
            .push(DnType::CommonName, "Living Room TV");
        device_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        if let Some(not_after) = device_not_after {
            device_params.not_after = not_after;
        }
        let device = device_params
            .signed_by(&device_key, &intermediate, &intermediate_key)
            .unwrap();
        Self {
            root,
            intermediate,
            device,
        }
    }

    /// The PEM a user might have: out of order, root included.
    fn pem(&self) -> String {
        [&self.intermediate, &self.root, &self.device]
            .iter()
            .map(|c| c.pem())
            .collect()
    }

    fn auth(&self) -> DeviceAuth {
        DeviceAuth::from_bytes(self.pem().as_bytes(), DEVICE_KEY, None).unwrap()
    }
}

fn ca_params(name: &str) -> CertificateParams {
    let mut params = CertificateParams::default();
    params.distinguished_name.push(DnType::CommonName, name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    params
}

fn challenge(nonce: &[u8], hash: Option<HashAlgorithm>) -> Vec<u8> {
    DeviceAuthMessage {
        challenge: Some(AuthChallenge {
            signature_algorithm: None,
            sender_nonce: Some(nonce.to_vec()),
            hash_algorithm: hash.map(|h| h as i32),
        }),
        ..DeviceAuthMessage::default()
    }
    .encode_to_vec()
}

fn response(reply: &[u8]) -> AuthResponse {
    DeviceAuthMessage::decode(reply)
        .unwrap()
        .response
        .expect("a response, not an error")
}

fn verify_issued_by(cert: &[u8], issuer: &[u8]) {
    let cert = x509::Certificate::parse(cert).unwrap();
    let issuer = x509::Certificate::parse(issuer).unwrap();
    assert_eq!(cert.issuer, issuer.subject);
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, issuer.public_key)
        .verify(cert.tbs, cert.signature)
        .expect("certificate signed by its issuer");
}

#[test]
fn a_challenge_is_signed_the_way_senders_verify_it() {
    let chain = TestChain::new(None);
    let auth = chain.auth();
    assert_eq!(auth.common_name(), Some("Living Room TV"));
    assert!(!auth.is_expired());

    let tls = TlsIdentity::generate(&[], Lifetime::ShortLived).unwrap();
    let nonce = b"0123456789abcdef";
    let reply = auth
        .answer(
            &challenge(nonce, Some(HashAlgorithm::Sha256)),
            &tls.cert_der,
        )
        .unwrap();
    let response = response(&reply);

    // Device first, then the intermediate; the root stays with the sender.
    assert_eq!(
        response.client_auth_certificate,
        chain.device.der().as_ref()
    );
    assert_eq!(
        response.intermediate_certificate,
        vec![chain.intermediate.der().to_vec()]
    );
    verify_issued_by(&response.client_auth_certificate, chain.intermediate.der());
    verify_issued_by(&response.intermediate_certificate[0], chain.root.der());

    assert_eq!(response.sender_nonce.as_deref(), Some(&nonce[..]));
    assert_eq!(response.hash_algorithm, Some(HashAlgorithm::Sha256 as i32));
    assert_eq!(
        response.signature_algorithm,
        Some(SignatureAlgorithm::RsassaPkcs1v15 as i32)
    );
    assert_eq!(response.crl, None);

    // The sender rebuilds `nonce || peer certificate` from the echoed nonce.
    let mut signed = response.sender_nonce.clone().unwrap();
    signed.extend_from_slice(&tls.cert_der);
    let device = x509::Certificate::parse(&response.client_auth_certificate).unwrap();
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, device.public_key)
        .verify(&signed, &response.signature)
        .expect("signature over nonce || TLS certificate");
}

#[test]
fn a_challenge_without_nonce_signs_the_certificate_alone() {
    let chain = TestChain::new(None);
    let message = DeviceAuthMessage {
        challenge: Some(AuthChallenge {
            hash_algorithm: Some(HashAlgorithm::Sha256 as i32),
            ..AuthChallenge::default()
        }),
        ..DeviceAuthMessage::default()
    }
    .encode_to_vec();
    let response = response(&chain.auth().answer(&message, b"tls").unwrap());
    assert_eq!(response.sender_nonce, None);
    let device = x509::Certificate::parse(chain.device.der()).unwrap();
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, device.public_key)
        .verify(b"tls", &response.signature)
        .expect("signature over the TLS certificate");
}

#[test]
fn the_tls_certificate_passes_the_senders_validity_checks() {
    let tls = TlsIdentity::generate(&[], Lifetime::ShortLived).unwrap();
    let cert = x509::Certificate::parse(&tls.cert_der).unwrap();
    let now = SystemTime::now();
    assert!(cert.not_before <= now);
    assert!(cert.not_after >= now + Duration::from_hours(24));
    assert!(cert.not_after <= now + SENDER_MAX_LIFETIME);
    assert!(!tls.is_due(now));
    assert!(tls.is_due(now + Duration::from_hours(36)));

    let long = TlsIdentity::generate(&[], Lifetime::LongLived).unwrap();
    assert!(!long.is_due(now + SENDER_MAX_LIFETIME * 1000));
}

#[test]
fn the_crl_rides_along_when_given() {
    let chain = TestChain::new(None);
    let auth =
        DeviceAuth::from_bytes(chain.pem().as_bytes(), DEVICE_KEY, Some(b"crl".to_vec())).unwrap();
    assert!(auth.has_crl());
    let reply = auth
        .answer(&challenge(b"n", Some(HashAlgorithm::Sha256)), b"tls")
        .unwrap();
    assert_eq!(response(&reply).crl.as_deref(), Some(&b"crl"[..]));
}

#[test]
fn algorithms_we_cannot_sign_with_get_an_error() {
    let auth = TestChain::new(None).auth();
    let unavailable =
        DeviceAuthMessage::error(AuthErrorType::SignatureAlgorithmUnavailable).encode_to_vec();
    // No hash field means SHA-1, the proto default.
    assert_eq!(
        auth.answer(&challenge(b"n", None), b"tls"),
        Some(unavailable.clone())
    );
    let pss = DeviceAuthMessage {
        challenge: Some(AuthChallenge {
            signature_algorithm: Some(SignatureAlgorithm::RsassaPss as i32),
            sender_nonce: None,
            hash_algorithm: Some(HashAlgorithm::Sha256 as i32),
        }),
        ..DeviceAuthMessage::default()
    }
    .encode_to_vec();
    assert_eq!(auth.answer(&pss, b"tls"), Some(unavailable));
}

#[test]
fn anything_but_a_challenge_is_ignored() {
    let auth = TestChain::new(None).auth();
    assert_eq!(auth.answer(&[], b"tls"), None);
    let error = DeviceAuthMessage::error(AuthErrorType::InternalError).encode_to_vec();
    assert_eq!(auth.answer(&error, b"tls"), None);
}

#[test]
fn without_material_every_challenge_gets_an_auth_error() {
    // DeviceAuthMessage { error: AuthError { INTERNAL_ERROR } }.
    assert_eq!(unsigned_reply(), [0x1a, 0x02, 0x08, 0x00]);
}

#[test]
fn a_key_of_another_device_is_refused() {
    let chain = TestChain::new(None);
    let err = DeviceAuth::from_bytes(chain.pem().as_bytes(), OTHER_KEY, None).unwrap_err();
    assert!(matches!(err, DeviceAuthError::KeyMismatch), "{err}");
}

#[test]
fn pkcs1_keys_load_and_ec_keys_are_refused() {
    assert!(rsa_key(OTHER_KEY).is_ok());
    let ec = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .unwrap()
        .serialize_pem();
    assert!(matches!(
        rsa_key(ec.as_bytes()),
        Err(DeviceAuthError::NotRsa)
    ));
    assert!(matches!(
        rsa_key(b"-----BEGIN NOTHING-----\nAAAA\n-----END NOTHING-----\n"),
        Err(DeviceAuthError::NoKey)
    ));
}

#[test]
fn a_der_device_certificate_loads_alone() {
    let chain = TestChain::new(None);
    let auth = DeviceAuth::from_bytes(chain.device.der(), DEVICE_KEY, None).unwrap();
    assert_eq!(auth.chain(), [chain.device.der().to_vec()]);
}

#[test]
fn an_expired_certificate_still_loads() {
    let not_after = time::OffsetDateTime::from_unix_timestamp(1_000_000_000).unwrap();
    let auth = TestChain::new(Some(not_after)).auth();
    assert!(auth.is_expired());
}

#[test]
fn a_missing_file_names_itself() {
    let files = DeviceAuthFiles {
        certificates: PathBuf::from("/nonexistent/cast-device.pem"),
        key: PathBuf::from("/nonexistent/cast-device.key"),
        crl: None,
    };
    let err = DeviceAuth::load(&files).unwrap_err();
    assert!(
        matches!(
            err,
            DeviceAuthError::Read {
                kind: FileKind::Certificate,
                ..
            }
        ),
        "{err}"
    );
}

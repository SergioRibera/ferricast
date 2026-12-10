//! `DeviceAuthMessage` and its parts, as declared in openscreen
//! `cast/common/channel/proto/cast_channel.proto` (proto2). Optional
//! fields are `Option` so absent and default stay apart, as proto2
//! readers expect.

/// `SignatureAlgorithm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub(crate) enum SignatureAlgorithm {
    Unspecified = 0,
    RsassaPkcs1v15 = 1,
    RsassaPss = 2,
}

/// `HashAlgorithm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub(crate) enum HashAlgorithm {
    Sha1 = 0,
    Sha256 = 1,
}

/// `AuthError.ErrorType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub(crate) enum AuthErrorType {
    InternalError = 0,
    NoTls = 1,
    SignatureAlgorithmUnavailable = 2,
}

/// `AuthChallenge`: defaults are `RSASSA_PKCS1v15` and `SHA1`.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct AuthChallenge {
    #[prost(enumeration = "SignatureAlgorithm", optional, tag = "1")]
    pub(crate) signature_algorithm: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub(crate) sender_nonce: Option<Vec<u8>>,
    #[prost(enumeration = "HashAlgorithm", optional, tag = "3")]
    pub(crate) hash_algorithm: Option<i32>,
}

/// `AuthResponse`.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct AuthResponse {
    #[prost(bytes = "vec", required, tag = "1")]
    pub(crate) signature: Vec<u8>,
    #[prost(bytes = "vec", required, tag = "2")]
    pub(crate) client_auth_certificate: Vec<u8>,
    #[prost(bytes = "vec", repeated, tag = "3")]
    pub(crate) intermediate_certificate: Vec<Vec<u8>>,
    #[prost(enumeration = "SignatureAlgorithm", optional, tag = "4")]
    pub(crate) signature_algorithm: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "5")]
    pub(crate) sender_nonce: Option<Vec<u8>>,
    #[prost(enumeration = "HashAlgorithm", optional, tag = "6")]
    pub(crate) hash_algorithm: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "7")]
    pub(crate) crl: Option<Vec<u8>>,
}

/// `AuthError`.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct AuthError {
    #[prost(enumeration = "AuthErrorType", required, tag = "1")]
    pub(crate) error_type: i32,
}

/// `DeviceAuthMessage`: a challenge from the sender, a response or an
/// error from the receiver.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct DeviceAuthMessage {
    #[prost(message, optional, tag = "1")]
    pub(crate) challenge: Option<AuthChallenge>,
    #[prost(message, optional, tag = "2")]
    pub(crate) response: Option<AuthResponse>,
    #[prost(message, optional, tag = "3")]
    pub(crate) error: Option<AuthError>,
}

impl DeviceAuthMessage {
    pub(crate) fn error(error_type: AuthErrorType) -> Self {
        Self {
            error: Some(AuthError {
                error_type: error_type as i32,
            }),
            ..Self::default()
        }
    }
}

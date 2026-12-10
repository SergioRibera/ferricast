//! The few X.509 fields device authentication needs, read straight
//! from DER: names to order the chain, the validity window, the
//! public key to match the private key, and the common name to show.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// `rsaEncryption`, 1.2.840.113549.1.1.1.
const OID_RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
/// `id-at-commonName`, 2.5.4.3.
const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];

const TAG_INTEGER: u8 = 0x02;
const TAG_BIT_STRING: u8 = 0x03;
const TAG_OID: u8 = 0x06;
const TAG_UTF8_STRING: u8 = 0x0c;
const TAG_PRINTABLE_STRING: u8 = 0x13;
const TAG_IA5_STRING: u8 = 0x16;
const TAG_UTC_TIME: u8 = 0x17;
const TAG_GENERALIZED_TIME: u8 = 0x18;
const TAG_SEQUENCE: u8 = 0x30;
const TAG_SET: u8 = 0x31;
/// `[0] EXPLICIT Version`.
const TAG_VERSION: u8 = 0xa0;

/// Why a certificate could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum X509Error {
    #[error("truncated DER")]
    Truncated,
    #[error("unexpected DER tag {found:#04x}, wanted {wanted:#04x}")]
    UnexpectedTag { wanted: u8, found: u8 },
    #[error("unsupported DER length")]
    Length,
    #[error("malformed validity time")]
    Time,
    #[error("trailing bytes after the certificate")]
    Trailing,
}

/// One parsed certificate, borrowing its DER.
#[derive(Debug, Clone)]
pub(crate) struct Certificate<'a> {
    pub(crate) der: &'a [u8],
    /// The signed `TBSCertificate`, tag and length included.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by the chain checks in tests")
    )]
    pub(crate) tbs: &'a [u8],
    pub(crate) issuer: &'a [u8],
    pub(crate) subject: &'a [u8],
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by the validity checks in tests")
    )]
    pub(crate) not_before: SystemTime,
    pub(crate) not_after: SystemTime,
    spki_algorithm: &'a [u8],
    /// `subjectPublicKey` without the unused-bits octet; an
    /// `RSAPublicKey` for RSA keys.
    pub(crate) public_key: &'a [u8],
    /// `signatureValue` without the unused-bits octet.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by the chain checks in tests")
    )]
    pub(crate) signature: &'a [u8],
}

impl<'a> Certificate<'a> {
    /// Parse one DER certificate.
    pub(crate) fn parse(der: &'a [u8]) -> Result<Self, X509Error> {
        let mut outer = Reader::new(der);
        let cert = outer.expect(TAG_SEQUENCE)?;
        if !outer.is_empty() {
            return Err(X509Error::Trailing);
        }
        let mut cert = Reader::new(cert);
        let tbs = cert.raw(TAG_SEQUENCE)?;
        let _signature_algorithm = cert.expect(TAG_SEQUENCE)?;
        let signature = bit_string(cert.expect(TAG_BIT_STRING)?)?;

        let mut fields = Reader::new(Reader::new(tbs).expect(TAG_SEQUENCE)?);
        if fields.peek() == Some(TAG_VERSION) {
            fields.expect(TAG_VERSION)?;
        }
        fields.expect(TAG_INTEGER)?;
        fields.expect(TAG_SEQUENCE)?;
        let issuer = fields.expect(TAG_SEQUENCE)?;
        let mut validity = Reader::new(fields.expect(TAG_SEQUENCE)?);
        let not_before = validity.time()?;
        let not_after = validity.time()?;
        let subject = fields.expect(TAG_SEQUENCE)?;
        let mut spki = Reader::new(fields.expect(TAG_SEQUENCE)?);
        let mut algorithm = Reader::new(spki.expect(TAG_SEQUENCE)?);
        let spki_algorithm = algorithm.expect(TAG_OID)?;
        let public_key = bit_string(spki.expect(TAG_BIT_STRING)?)?;

        Ok(Self {
            der,
            tbs,
            issuer,
            subject,
            not_before,
            not_after,
            spki_algorithm,
            public_key,
            signature,
        })
    }

    pub(crate) fn is_rsa(&self) -> bool {
        self.spki_algorithm == OID_RSA_ENCRYPTION
    }

    pub(crate) fn is_self_issued(&self) -> bool {
        self.issuer == self.subject
    }

    /// The subject's first common name, when it is a text string.
    pub(crate) fn common_name(&self) -> Option<String> {
        let mut rdns = Reader::new(self.subject);
        while let Ok(rdn) = rdns.expect(TAG_SET) {
            let mut attributes = Reader::new(rdn);
            while let Ok(attribute) = attributes.expect(TAG_SEQUENCE) {
                let mut attribute = Reader::new(attribute);
                if attribute.expect(TAG_OID).ok() != Some(OID_COMMON_NAME) {
                    continue;
                }
                let (tag, value) = attribute.any().ok()?;
                return matches!(tag, TAG_UTF8_STRING | TAG_PRINTABLE_STRING | TAG_IA5_STRING)
                    .then(|| String::from_utf8_lossy(value).into_owned());
            }
        }
        None
    }
}

/// Whether a PKCS#8 `PrivateKeyInfo` holds an RSA key.
pub(crate) fn is_rsa_pkcs8(der: &[u8]) -> bool {
    let algorithm = || -> Result<&[u8], X509Error> {
        let mut info = Reader::new(Reader::new(der).expect(TAG_SEQUENCE)?);
        info.expect(TAG_INTEGER)?;
        Reader::new(info.expect(TAG_SEQUENCE)?).expect(TAG_OID)
    };
    algorithm().is_ok_and(|oid| oid == OID_RSA_ENCRYPTION)
}

/// A BIT STRING's bytes, which must not leave unused bits.
fn bit_string(value: &[u8]) -> Result<&[u8], X509Error> {
    match value.split_first() {
        Some((0, bits)) => Ok(bits),
        Some(_) => Err(X509Error::Length),
        None => Err(X509Error::Truncated),
    }
}

/// A cursor over DER TLVs.
struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    fn peek(&self) -> Option<u8> {
        self.data.first().copied()
    }

    /// The next TLV as (tag, value, whole encoding).
    fn next_tlv(&mut self) -> Result<(u8, &'a [u8], &'a [u8]), X509Error> {
        let start = self.data;
        let (&tag, rest) = self.data.split_first().ok_or(X509Error::Truncated)?;
        let (&first, mut rest) = rest.split_first().ok_or(X509Error::Truncated)?;
        let len = if first < 0x80 {
            usize::from(first)
        } else {
            let count = usize::from(first & 0x7f);
            if count == 0 || count > 4 {
                return Err(X509Error::Length);
            }
            let (bytes, after) = rest.split_at_checked(count).ok_or(X509Error::Truncated)?;
            rest = after;
            bytes
                .iter()
                .fold(0_usize, |len, &b| (len << 8) | usize::from(b))
        };
        let (value, after) = rest.split_at_checked(len).ok_or(X509Error::Truncated)?;
        let header = start.len() - rest.len();
        let whole = start.get(..header + len).ok_or(X509Error::Truncated)?;
        self.data = after;
        Ok((tag, value, whole))
    }

    fn any(&mut self) -> Result<(u8, &'a [u8]), X509Error> {
        self.next_tlv().map(|(tag, value, _)| (tag, value))
    }

    fn expect(&mut self, wanted: u8) -> Result<&'a [u8], X509Error> {
        self.raw_and_value(wanted).map(|(value, _)| value)
    }

    fn raw(&mut self, wanted: u8) -> Result<&'a [u8], X509Error> {
        self.raw_and_value(wanted).map(|(_, whole)| whole)
    }

    fn raw_and_value(&mut self, wanted: u8) -> Result<(&'a [u8], &'a [u8]), X509Error> {
        let found = self.peek().ok_or(X509Error::Truncated)?;
        if found != wanted {
            return Err(X509Error::UnexpectedTag { wanted, found });
        }
        self.next_tlv().map(|(_, value, whole)| (value, whole))
    }

    fn time(&mut self) -> Result<SystemTime, X509Error> {
        let (tag, value) = self.any()?;
        let text = std::str::from_utf8(value).map_err(|_| X509Error::Time)?;
        let text = text.strip_suffix('Z').ok_or(X509Error::Time)?;
        let (year, rest) = match tag {
            TAG_UTC_TIME => {
                let yy = digits(text.get(..2))?;
                // RFC 5280 §4.1.2.5.1: YY >= 50 is 19YY.
                (if yy >= 50 { 1900 + yy } else { 2000 + yy }, text.get(2..))
            }
            TAG_GENERALIZED_TIME => (digits(text.get(..4))?, text.get(4..)),
            found => {
                return Err(X509Error::UnexpectedTag {
                    wanted: TAG_UTC_TIME,
                    found,
                });
            }
        };
        let rest = rest.ok_or(X509Error::Time)?;
        if rest.len() != 10 {
            return Err(X509Error::Time);
        }
        let field = |at: usize| digits(rest.get(at..at + 2));
        let (month, day) = (field(0)?, field(2)?);
        let (hour, minute, second) = (field(4)?, field(6)?, field(8)?);
        if !(1..=12).contains(&month)
            || !(1..=31).contains(&day)
            || hour > 23
            || minute > 59
            || second > 60
        {
            return Err(X509Error::Time);
        }
        let days = days_from_civil(year, month, day);
        let secs = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
        match u64::try_from(secs) {
            Ok(secs) => Ok(UNIX_EPOCH + Duration::from_secs(secs)),
            Err(_) => UNIX_EPOCH
                .checked_sub(Duration::from_secs(secs.unsigned_abs()))
                .ok_or(X509Error::Time),
        }
    }
}

/// Two or four ASCII digits as a number.
fn digits(text: Option<&str>) -> Result<u32, X509Error> {
    let text = text.ok_or(X509Error::Time)?;
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(X509Error::Time);
    }
    text.parse().map_err(|_| X509Error::Time)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard
/// Hinnant's `days_from_civil`).
fn days_from_civil(year: u32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_count_from_the_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
    }
}

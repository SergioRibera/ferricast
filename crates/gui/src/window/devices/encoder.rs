//! Whether this build can encode H.264 here at all, asked once per
//! process from the encoder registry.

use std::sync::OnceLock;

use ferricast::codec::{Availability, BackendReport};
use ferricast::encoder::h264::H264Encoder;

/// The H.264 encode backends and whether any can run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderSupport {
    pub available: bool,
    /// One line per backend that cannot run, for the `Why?` box.
    pub reasons: Vec<String>,
}

impl EncoderSupport {
    #[must_use]
    pub fn from_reports(reports: &[BackendReport]) -> Self {
        let available = reports.iter().any(|r| {
            matches!(
                r.availability,
                Availability::Available | Availability::Unprobed
            )
        });
        let reasons = reports
            .iter()
            .filter_map(|r| match &r.availability {
                Availability::Available | Availability::Unprobed => None,
                Availability::Unavailable { reason } => Some(format!("{}: {reason}", r.backend)),
                Availability::NotCompiled {
                    feature,
                    platform: Some(platform),
                } => Some(format!("{}: {platform} ({feature})", r.backend)),
                Availability::NotCompiled {
                    feature,
                    platform: None,
                } => Some(format!("{}: not in this build ({feature})", r.backend)),
            })
            .collect();
        Self { available, reasons }
    }

    /// Probe once; later calls return the first answer. Blocking: the
    /// hardware probes open drivers.
    #[must_use]
    pub fn probe() -> Self {
        static SUPPORT: OnceLock<EncoderSupport> = OnceLock::new();
        SUPPORT
            .get_or_init(|| Self::from_reports(&H264Encoder::backends()))
            .clone()
    }
}

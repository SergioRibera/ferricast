//! What can go wrong while a source and a sink set a session up.

use std::future::Future;
use std::time::Duration;

use ferricast_core::FerricastError;
use thiserror::Error;

use crate::parameters::ParamError;
use crate::rtsp::{Response, RtspError};
use crate::transport::mice::MiceError;

/// A failed step of the Wi-Fi Display session setup. `step` names the
/// exchange (`M3 GET_PARAMETER`, …) so a log line says where a peer
/// diverged.
#[derive(Debug, Error)]
pub enum WfdError {
    #[error("{step}: {source}")]
    Rtsp {
        step: &'static str,
        #[source]
        source: RtspError,
    },
    #[error("{step}: no answer within {after:?}")]
    Timeout { step: &'static str, after: Duration },
    #[error("{step}: peer answered {status} {reason}")]
    Rejected {
        step: &'static str,
        status: u16,
        reason: String,
    },
    #[error("{step}: {source}")]
    Io {
        step: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Param(#[from] ParamError),
    #[error("peer did not send {0}")]
    MissingParam(&'static str),
    #[error("sink lists no video mode usable for {width}x{height} at {fps} fps")]
    NoVideoMode { width: u32, height: u32, fps: u32 },
    #[error(transparent)]
    Mice(#[from] MiceError),
    #[error("the session is not in a state for {0}")]
    WrongState(&'static str),
}

impl WfdError {
    /// Runs one exchange of `step` under a time limit.
    pub(crate) async fn within<T>(
        step: &'static str,
        limit: Duration,
        exchange: impl Future<Output = Result<T, RtspError>>,
    ) -> Result<T, Self> {
        match tokio::time::timeout(limit, exchange).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(source)) => Err(Self::Rtsp { step, source }),
            Err(_) => Err(Self::Timeout { step, after: limit }),
        }
    }

    /// Passes a `200 OK` through and turns any other status into
    /// [`WfdError::Rejected`].
    pub(crate) fn accepted(step: &'static str, response: Response) -> Result<Response, Self> {
        if response.status == 200 {
            Ok(response)
        } else {
            Err(Self::Rejected {
                step,
                status: response.status,
                reason: response.reason,
            })
        }
    }
}

impl From<WfdError> for FerricastError {
    fn from(error: WfdError) -> Self {
        match error {
            WfdError::Timeout { .. } => Self::Timeout(error.to_string()),
            WfdError::Io { .. } | WfdError::Mice(_) => Self::Connection(error.to_string()),
            WfdError::Rtsp { .. }
            | WfdError::Rejected { .. }
            | WfdError::Param(_)
            | WfdError::MissingParam(_)
            | WfdError::NoVideoMode { .. }
            | WfdError::WrongState(_) => Self::Rtsp(error.to_string()),
        }
    }
}

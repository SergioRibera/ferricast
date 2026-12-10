//! What this session can capture, for permission and diagnostics
//! surfaces. Every query here only reads: nothing prompts.

use istmo_screen_capture::CapabilityQuery;
pub use istmo_screen_capture::{AccessScope, AccessStatus, Availability, BackendId, BackendStatus};

use crate::plugin::Plugin;

/// Every compiled capture backend and whether it can run here; empty
/// when the plugin does not start.
pub async fn backend_statuses() -> Vec<BackendStatus> {
    let Ok(plugin) = Plugin::get() else {
        return Vec::new();
    };
    plugin.client().backends().await.unwrap_or_default()
}

/// Whether system audio can be captured here (PipeWire, WASAPI loopback,
/// `ScreenCaptureKit`); `None` when no audio backend is compiled or the
/// plugin does not answer.
pub async fn audio_availability() -> Option<Availability> {
    let plugin = Plugin::get().ok()?;
    plugin
        .client()
        .capabilities(CapabilityQuery::default())
        .await
        .ok()?
        .audio
        .map(|report| report.availability)
}

/// The standing grant for `scope` (macOS Screen Recording), without
/// prompting; `None` when the plugin cannot tell.
pub async fn access(scope: AccessScope) -> Option<AccessStatus> {
    let plugin = Plugin::get().ok()?;
    plugin
        .client()
        .access(scope)
        .await
        .ok()
        .map(|state| state.status)
}

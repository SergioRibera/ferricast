//! The codecs as the istmo plugin `ferricast.codec` on the app's runtime,
//! answering only while Settings · Codecs has it published.
//!
//! An istmo runtime cannot drop a host once registered, so the host is
//! registered at start behind a switch: while it is off the runtime
//! refuses every call to the plugin, as for a plugin that is not there.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use ferricast::codec::plugin::CodecsHost;
use istmo_core::dispatch::{CallOrigin, CancelToken, Dispatch, DispatchFuture, DispatchMode};
use istmo_core::{InstanceId, Runtime};

/// Whether the plugin answers.
static PUBLISHED: AtomicBool = AtomicBool::new(false);

/// Register the plugin on `runtime`, answering when `published`.
pub fn install(runtime: &Arc<Runtime>, published: bool) {
    set_published(published);
    let host = CodecsHost::new(ferricast::codec_service());
    runtime.register_host(Gated(Arc::new(host)));
}

/// Publish or withdraw the plugin.
pub fn set_published(published: bool) {
    PUBLISHED.store(published, Ordering::Relaxed);
}

/// A host the runtime reaches only while [`PUBLISHED`] is set.
struct Gated<D>(Arc<D>);

impl<D: Dispatch> Dispatch for Gated<D> {
    fn plugin_id(&self) -> &'static str {
        self.0.plugin_id()
    }

    fn mode(&self) -> DispatchMode {
        self.0.mode()
    }

    fn method_mode(&self, method: &str) -> DispatchMode {
        self.0.method_mode(method)
    }

    fn runtime_attached(&self, runtime: Weak<Runtime>) {
        self.0.runtime_attached(runtime);
    }

    fn admits(&self, origin: CallOrigin) -> bool {
        PUBLISHED.load(Ordering::Relaxed) && self.0.admits(origin)
    }

    fn dispatch<'a>(
        &'a self,
        instance_id: Option<InstanceId>,
        method: &'a str,
        payload: &'a [u8],
        cancel: CancelToken,
    ) -> DispatchFuture<'a> {
        self.0.dispatch(instance_id, method, payload, cancel)
    }

    fn dispatch_from<'a>(
        &'a self,
        origin: CallOrigin,
        instance_id: Option<InstanceId>,
        method: &'a str,
        payload: &'a [u8],
        cancel: CancelToken,
    ) -> DispatchFuture<'a> {
        self.0
            .dispatch_from(origin, instance_id, method, payload, cancel)
    }

    // No typed shortcut: in-process callers take the wire path, where the
    // runtime asks `admits` first.

    fn create_instance<'a>(
        &'a self,
        config_payload: &'a [u8],
        cancel: CancelToken,
    ) -> DispatchFuture<'a> {
        self.0.create_instance(config_payload, cancel)
    }

    fn destroy_instance(&self, instance_id: InstanceId) {
        self.0.destroy_instance(instance_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Open;

    impl Dispatch for Open {
        fn plugin_id(&self) -> &'static str {
            "test.open"
        }

        fn dispatch<'a>(
            &'a self,
            _instance_id: Option<InstanceId>,
            _method: &'a str,
            _payload: &'a [u8],
            _cancel: CancelToken,
        ) -> DispatchFuture<'a> {
            Box::pin(async { Ok(istmo_core::dispatch::Outcome::Ok(Vec::new())) })
        }
    }

    #[test]
    fn the_runtime_reaches_the_plugin_only_while_published() {
        let gated = Gated(Arc::new(Open));
        set_published(false);
        assert!(!gated.admits(CallOrigin::Local));
        set_published(true);
        assert!(gated.admits(CallOrigin::Local));
        assert!(gated.admits(CallOrigin::Remote));
        set_published(false);
        assert_eq!(gated.plugin_id(), "test.open");
    }
}

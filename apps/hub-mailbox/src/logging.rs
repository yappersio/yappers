//! Only mailbox-owned warnings reach operator logs; transport identities remain off.
use tracing::{Level, Metadata};
use tracing_subscriber::{filter::filter_fn, prelude::*};

use hub_mailbox::PUSH_DISPATCH_TARGET;

fn allowed(metadata: &Metadata<'_>) -> bool {
    if metadata.target() == PUSH_DISPATCH_TARGET {
        return *metadata.level() <= Level::INFO;
    }
    *metadata.level() <= Level::WARN
        && ["hub_mailbox", "hub_mailbox_store"].iter().any(|target| {
            metadata.target() == *target
                || metadata
                    .target()
                    .strip_prefix(*target)
                    .is_some_and(|tail| tail.starts_with("::"))
        })
}
pub(super) fn install() -> Result<(), tracing_subscriber::util::TryInitError> {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(std::io::stderr)
                .with_filter(filter_fn(allowed)),
        )
        .try_init()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        sync::{Arc, Mutex},
    };
    #[derive(Clone)]
    struct Output(Arc<Mutex<Vec<u8>>>);
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn owned_warnings_are_visible_and_network_identifiers_are_never_logged() {
        let output = Output(Arc::default());
        let captured = output.clone();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .without_time()
                .with_ansi(false)
                .with_writer(move || captured.clone())
                .with_filter(filter_fn(allowed)),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(target: "hub_mailbox::mailbox", "custody warning");
            tracing::warn!(target: "hub_mailbox_store::clock", "clock warning");
            tracing::info!(target: "hub_mailbox", "private detail");
            tracing::info!(target: PUSH_DISPATCH_TARGET, "dispatch counts");
            tracing::debug!(target: PUSH_DISPATCH_TARGET, "dispatch debug");
            tracing::warn!(target: "iroh::endpoint", "endpoint-id address");
            tracing::error!(target: "hub_net::endpoint", "endpoint-id address");
            tracing::warn!(target: "hub_mailbox_other", "unrelated target");
        });
        let bytes = output.0.lock().unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("custody warning") && text.contains("clock warning"));
        assert!(text.contains("dispatch counts"));
        for private in [
            "dispatch debug",
            "private detail",
            "endpoint-id",
            "address",
            "unrelated target",
        ] {
            assert!(!text.contains(private));
        }
    }
}

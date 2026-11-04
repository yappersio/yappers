//! Durable friend mutations wake publication; a usable invitation can use the live route.
//! The shared publisher retains its original account admission and finite network deadline.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use crate::HubApp;
use hub_crypto::DeviceKeyBundle;
use hub_store::LocalIdentity;
use std::sync::Arc;

/// Wakes the existing owners and reports whether a usable invitation is ready.
pub(super) fn schedule(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
) -> bool {
    app.signal_mailbox_work(identity.account_id());
    app.notify_account_state_changed(identity.account_id());
    app.current_friend_invite(device, "").is_ok()
}

#[cfg(all(test, windows))]
mod tests;

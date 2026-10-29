//! Own-history author exclusion and live sibling possession feed the current durable carrier.
//! The worker uses configured slot transport, immutable sealed packets and finite backoff.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use crate::{CurrentManifestAuthority, HubApp};
use hub_core::{
    dm_history::DmHistoryLogId,
    ids::{AccountId, DeviceId},
    manifest::{ActiveDeviceEntry, DeviceManifest},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
#[cfg(test)]
mod test_support;
pub(super) mod turn;
mod worker;
#[cfg(test)]
pub(super) use test_support::{
    CarrierTestConfig, SubmitHook, SubmitOutcome, SubmittedCopy, configure_for_test,
};
pub(super) use worker::spawn;

/// Original live grace before ordinary own-history placement.
pub(super) const CARRIER_GRACE_MS: u64 = 5000;
/// Maximum own-history puts within the rolling minute.
pub(super) const PACE_SUBMITS: usize = 30;
/// Rolling author-side placement allowance.
pub(super) const PACE_WINDOW: Duration = Duration::from_secs(60);
/// Existing graceful carrier shutdown allowance.
pub(super) const SHUTDOWN_FLUSH: Duration = Duration::from_secs(3);
const MAX_CONFIRMED_SIBLINGS: usize = 32;

type SiblingKey = (DeviceId, u32);

/// Per sibling (device, generation), the highest seq of this device's history log it holds, under
/// that log's id. The DM history session writes it while serving (each Want names the sibling's
/// durable cursor; a converged session proves it holds everything through this side's Hello head);
/// the carrier worker reads it to slot only the siblings that still lack a row. In memory only:
/// after a restart nothing is confirmed until a session runs, so a copy may go out that live sync
/// would have made unnecessary, never the reverse.
#[derive(Debug, Default)]
pub(crate) struct SiblingConfirmations(Mutex<Confirmations>);

#[derive(Debug, Default)]
struct Confirmations {
    log_id: Option<DmHistoryLogId>,
    held: BTreeMap<SiblingKey, u64>,
}

impl SiblingConfirmations {
    /// `sibling` holds this device's log `log_id` through `seq`. A record under another log id
    /// than the last one starts the map over: positions in an older log say nothing of this one.
    pub(crate) fn record(&self, log_id: DmHistoryLogId, sibling: SiblingKey, seq: u64) {
        let Ok(mut state) = self.0.lock() else {
            return;
        };
        if state.log_id != Some(log_id) {
            state.log_id = Some(log_id);
            state.held.clear();
        }
        if !state.held.contains_key(&sibling) && state.held.len() >= MAX_CONFIRMED_SIBLINGS {
            let lowest = state
                .held
                .iter()
                .min_by_key(|(_, held)| **held)
                .map(|(key, _)| *key);
            if let Some(lowest) = lowest {
                state.held.remove(&lowest);
            }
        }
        let held = state.held.entry(sibling).or_insert(0);
        *held = (*held).max(seq);
    }

    /// The highest seq of log `log_id` `sibling` is known to hold, 0 for none.
    pub(crate) fn confirmed(&self, log_id: DmHistoryLogId, sibling: SiblingKey) -> u64 {
        self.0
            .lock()
            .ok()
            .filter(|state| state.log_id == Some(log_id))
            .and_then(|state| state.held.get(&sibling).copied())
            .unwrap_or(0)
    }
}

/// Whether `manifest` lists `device_id` at `generation` and at least one other active device: a
/// local DM change then notes a carrier intent (`carry_to_siblings`).
pub(crate) fn has_other_active_device(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    generation: u32,
) -> bool {
    let devices = manifest.id_body.active_devices.as_slice();
    let own = |entry: &ActiveDeviceEntry| {
        entry.device_id == device_id && entry.device_generation == generation
    };
    devices.iter().any(own) && devices.iter().any(|entry| !own(entry))
}

/// [`has_other_active_device`] for this device of `account` by its current own manifest; false
/// when either cannot be read.
pub(crate) fn carries_to_siblings(app: &HubApp, account: AccountId) -> bool {
    let Ok(Some(identity)) = app.store().local_identity() else {
        return false;
    };
    identity.account_id() == account
        && own_authority(app, account).is_some_and(|authority| {
            has_other_active_device(
                authority.manifest(),
                identity.device_id(),
                identity.device_generation(),
            )
        })
}

/// The account's current authority, from the sync cache when it is current.
fn own_authority(app: &HubApp, account: AccountId) -> Option<Arc<CurrentManifestAuthority>> {
    match app.cached_current_authority(account) {
        Ok(Some(authority)) => Some(authority),
        _ => app.current_manifest_authority(account).ok().map(Arc::new),
    }
}

/// How the worker reads the wall clock that intents are stamped with.
#[derive(Clone, Copy, Debug)]
pub(super) enum CarrierClock {
    System,
    /// Tests: `wall_ms` at `at`, then following tokio's (paused) time.
    #[cfg(test)]
    Tokio {
        /// Corrected milliseconds at the reference instant.
        wall_ms: u64,
        /// Reference instant in the test's tokio clock.
        at: Instant,
    },
}

impl CarrierClock {
    pub(super) fn now_ms(self) -> Option<u64> {
        match self {
            Self::System => u64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_millis(),
            )
            .ok(),
            #[cfg(test)]
            Self::Tokio { wall_ms, at } => wall_ms.checked_add(
                u64::try_from(Instant::now().saturating_duration_since(at).as_millis()).ok()?,
            ),
        }
    }
}

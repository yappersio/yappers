//! #181: a known friend reached this device from one of its devices this device does not
//! hold -- a device the friend added, or the one a restore made -- so the friend's packets
//! and authority refreshes are refused until this device holds its new manifest. The inbound
//! handler that met it leaves a hint here; the manifest refresh runtime pulls the friend's
//! manifest from that very device at once ([`super::scheduler`]), instead of waiting for its
//! interval. Acceptance rules are unchanged: the pulled manifest is verified from the friend's
//! account root as every refresh is.
//!
//! Bounded: one hint per friend account per [`HINT_WINDOW`], and at most [`MAX_HINTS`] waiting.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::ids::{AccountId, DeviceId, IrohEndpointId};

/// The least time between two hints for one friend account.
pub(crate) const HINT_WINDOW: Duration = Duration::from_secs(30);
/// Hints waiting for the runtime, and accounts remembered for the window, at most.
const MAX_HINTS: usize = 256;

/// A friend's device that reached this one, by its authenticated endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContactDeviceHint {
    pub(crate) local: AccountId,
    pub(crate) peer: AccountId,
    pub(crate) device_id: DeviceId,
    pub(crate) device_generation: u32,
    pub(crate) endpoint: IrohEndpointId,
}

#[derive(Default)]
struct State {
    pending: BTreeMap<(AccountId, AccountId), ContactDeviceHint>,
    admitted: BTreeMap<AccountId, Instant>,
}

/// The hints inbound handlers leave for the manifest refresh runtime.
#[derive(Default)]
pub(crate) struct ContactDeviceHints {
    state: Mutex<State>,
    pub(crate) wake: tokio::sync::Notify,
}

impl ContactDeviceHints {
    /// Leaves `hint` unless its friend account had one within [`HINT_WINDOW`] or the queue is
    /// full; whether it was left.
    pub(crate) fn offer(&self, hint: ContactDeviceHint, now: Instant) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .admitted
            .retain(|_, at| now.saturating_duration_since(*at) < HINT_WINDOW);
        if state.admitted.contains_key(&hint.peer)
            || state.admitted.len() >= MAX_HINTS
            || state.pending.len() >= MAX_HINTS
        {
            return false;
        }
        state.admitted.insert(hint.peer, now);
        state.pending.insert((hint.local, hint.peer), hint);
        drop(state);
        self.wake.notify_one();
        true
    }

    /// The hints left since the last take.
    pub(crate) fn take(&self) -> Vec<ContactDeviceHint> {
        std::mem::take(
            &mut self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pending,
        )
        .into_values()
        .collect()
    }
}

impl crate::HubApp {
    /// Leaves `hint` for the manifest refresh runtime (see the module doc).
    pub(crate) fn hint_contact_device(&self, hint: ContactDeviceHint) {
        // Only an accepted friend by the last published view: a stranger's refusals take no
        // slot. A view that has not been published yet takes none either.
        let accepted = self
            .network_route_changes
            .published(hint.local)
            .is_some_and(|(view, _)| {
                let contacts = view.checkpoint().snapshot.id_body.contacts.as_slice();
                contacts
                    .binary_search_by_key(&hint.peer, |contact| contact.peer_account)
                    .is_ok_and(|index| {
                        contacts[index].state == hub_core::wire::ContactState::ACCEPTED
                    })
            });
        if accepted && self.contact_device_hints.offer(hint, Instant::now()) {
            tracing::info!(
                peer = %crate::latency_trace::Short(hint.peer.as_bytes()),
                device = %crate::latency_trace::Short(hint.device_id.as_bytes()),
                "friend authority: a device this one does not hold reached it; pulling the friend's manifest from it"
            );
        }
    }

    pub(super) fn contact_device_hints(&self) -> std::sync::Arc<ContactDeviceHints> {
        std::sync::Arc::clone(&self.contact_device_hints)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(peer: u8, device: u8) -> ContactDeviceHint {
        ContactDeviceHint {
            local: AccountId::from_bytes([1; 32]),
            peer: AccountId::from_bytes([peer; 32]),
            device_id: DeviceId::from_bytes([device; 32]),
            device_generation: 1,
            endpoint: IrohEndpointId::from_bytes([device; 32]),
        }
    }

    #[test]
    fn one_hint_per_friend_per_window_and_a_bounded_queue() {
        let hints = ContactDeviceHints::default();
        let start = Instant::now();
        assert!(hints.offer(hint(2, 3), start));
        assert!(
            !hints.offer(hint(2, 4), start + Duration::from_secs(1)),
            "a second device of the same friend within the window waits"
        );
        assert!(hints.offer(hint(5, 6), start));
        assert_eq!(hints.take(), vec![hint(2, 3), hint(5, 6)]);
        assert!(hints.take().is_empty());
        assert!(hints.offer(hint(2, 4), start + HINT_WINDOW));

        let full = ContactDeviceHints::default();
        for peer in 0..(MAX_HINTS as u16 + 44) {
            let mut bytes = [9; 32];
            bytes[..2].copy_from_slice(&peer.to_be_bytes());
            full.offer(
                ContactDeviceHint {
                    peer: AccountId::from_bytes(bytes),
                    ..hint(0, 1)
                },
                start,
            );
        }
        assert_eq!(full.take().len(), MAX_HINTS);
    }
}

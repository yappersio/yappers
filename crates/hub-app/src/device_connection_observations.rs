//! Device-local RAM facts, never authority, presence sharing, or a stored carrier.
use hub_core::ids::{AccountId, DeviceId};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

const MAX_OBSERVED_DEVICES: usize = 64;
const MAX_JS_TIMESTAMP_MS: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ObservationOwner {
    pub account_id: AccountId,
    pub local_device_id: DeviceId,
    pub local_device_generation: u32,
}

#[derive(Default)]
struct State {
    owner: Option<ObservationOwner>,
    activation: Option<Arc<()>>,
    seen: BTreeMap<(DeviceId, u32), u64>,
}

#[derive(Default)]
pub(crate) struct DeviceConnectionObservations {
    state: Mutex<State>,
}

pub(crate) struct ObservationActor {
    book: Arc<DeviceConnectionObservations>,
    owner: ObservationOwner,
    token: Arc<()>,
}

impl DeviceConnectionObservations {
    pub(crate) fn activate(self: &Arc<Self>, owner: ObservationOwner) -> ObservationActor {
        let token = Arc::new(());
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.owner != Some(owner) {
            state.seen.clear();
        }
        state.owner = Some(owner);
        state.activation = Some(Arc::clone(&token));
        ObservationActor {
            book: Arc::clone(self),
            owner,
            token,
        }
    }

    pub(crate) fn last_seen(
        &self,
        owner: ObservationOwner,
        device_id: DeviceId,
        generation: u32,
    ) -> Option<u64> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (state.owner == Some(owner))
            .then(|| state.seen.get(&(device_id, generation)).copied())
            .flatten()
    }

    /// Called only for actual current physical observations, after native reader-context revalidation.
    pub(crate) fn note_live(
        &self,
        owner: ObservationOwner,
        device_id: DeviceId,
        generation: u32,
        observed_at_ms: u64,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.owner != Some(owner) || state.activation.is_none() {
            return false;
        }
        record(&mut state, owner, device_id, generation, observed_at_ms)
    }
}

impl ObservationActor {
    /// Scheduler supplies only a current, uncancelled, cryptographically converged sibling route.
    pub(crate) fn sync_succeeded(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        generation: u32,
        observed_at_ms: u64,
    ) -> bool {
        let mut state = self
            .book
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if account_id != self.owner.account_id
            || state.owner != Some(self.owner)
            || !state
                .activation
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &self.token))
        {
            return false;
        }
        record(
            &mut state,
            self.owner,
            device_id,
            generation,
            observed_at_ms,
        )
    }
}

fn record(
    state: &mut State,
    owner: ObservationOwner,
    device_id: DeviceId,
    generation: u32,
    observed_at_ms: u64,
) -> bool {
    if generation == 0
        || (device_id == owner.local_device_id && generation == owner.local_device_generation)
        || observed_at_ms > MAX_JS_TIMESTAMP_MS
    {
        return false;
    }
    state
        .seen
        .entry((device_id, generation))
        .and_modify(|seen| *seen = (*seen).max(observed_at_ms))
        .or_insert(observed_at_ms);
    while state.seen.len() > MAX_OBSERVED_DEVICES {
        let oldest = state
            .seen
            .iter()
            .min_by_key(|(key, seen)| (**seen, **key))
            .map(|(key, _)| *key)
            .expect("over bound");
        state.seen.remove(&oldest);
    }
    true
}

impl ObservationActor {
    pub(crate) fn retire(&self) {
        let mut state = self
            .book
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state
            .activation
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &self.token))
        {
            state.activation = None;
        }
    }
}

impl Drop for ObservationActor {
    fn drop(&mut self) {
        self.retire();
    }
}

#[cfg(test)]
mod tests;

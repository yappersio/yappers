//! Capacity is reserved before spawn and retained by each actual provider job.
//! New, unproven stores share a small slice of it, so they can never take the
//! in-flight capacity pinned and proven stores rely on, and pinned mailboxes
//! (our own) keep a reserve no other store can take (SRV-12). It is
//! concurrency, not a budget: every permit returns when its provider call ends.
use hub_core::{ids::IrohEndpointId, push::PushPlatform};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// In-flight provider calls of stores that are not pinned (proven and new).
const SHARED: usize = 256;
/// In-flight provider calls only pinned mailboxes may use: one full batch,
/// on top of whatever of the shared capacity they also win.
const PINNED_RESERVE: usize = 64;
const GLOBAL: usize = SHARED + PINNED_RESERVE;
const SOURCE: usize = 64;
/// Provider calls of stores that are not pinned, per provider pool.
const PROVIDER: usize = 128;
/// Provider calls per pool only pinned mailboxes may use.
const PROVIDER_PINNED_RESERVE: usize = 64;
/// What new stores may hold together: one full batch. Pinned and proven
/// stores keep the rest, `SHARED - NEWCOMERS` in all and at least
/// `PROVIDER - NEWCOMERS` in each provider pool.
const NEWCOMERS: usize = 64;
const _: () = assert!(NEWCOMERS < PROVIDER && PROVIDER < SHARED);
const _: () = assert!(PINNED_RESERVE >= hub_core::push::MAX_PUSH_WAKES_PER_BATCH);
const _: () = assert!(PROVIDER_PINNED_RESERVE >= hub_core::push::MAX_PUSH_WAKES_PER_BATCH);

/// How much of the gateway a sender may hold.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tier {
    /// A mailbox on the operator's pin list: all capacity, with a reserve.
    Pinned,
    /// A store that proved real wakes: the shared capacity.
    Proven,
    /// A store still unproven: the newcomers' slice of the shared capacity.
    New,
}
#[derive(Default)]
pub(super) struct Admission(Mutex<Counts>);
#[derive(Default)]
struct Counts {
    total: usize,
    /// Permits held by stores that are not pinned.
    shared: usize,
    newcomers: usize,
    sources: HashMap<IrohEndpointId, usize>,
    providers: [usize; 2],
    /// Provider calls held by stores that are not pinned, per pool.
    shared_providers: [usize; 2],
}
pub(super) struct Permit {
    owner: Arc<Admission>,
    source: IrohEndpointId,
    tier: Tier,
    provider: Option<usize>,
}
impl Admission {
    #[cfg(test)]
    pub(super) fn used(&self) -> usize {
        self.0.lock().unwrap().total
    }
    pub(super) fn reserve(
        self: &Arc<Self>,
        source: IrohEndpointId,
        tier: Tier,
        count: usize,
    ) -> Option<Vec<Permit>> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pinned = tier == Tier::Pinned;
        if count > GLOBAL - state.total
            || count > SOURCE - state.sources.get(&source).copied().unwrap_or(0)
            || (!pinned && count > SHARED - state.shared)
            || (tier == Tier::New && count > NEWCOMERS - state.newcomers)
        {
            return None;
        }
        state.total += count;
        if !pinned {
            state.shared += count;
        }
        if tier == Tier::New {
            state.newcomers += count;
        }
        *state.sources.entry(source).or_default() += count;
        Some(
            (0..count)
                .map(|_| Permit {
                    owner: Arc::clone(self),
                    source,
                    tier,
                    provider: None,
                })
                .collect(),
        )
    }
}
impl Permit {
    pub(super) fn provider(&mut self, platform: PushPlatform) -> bool {
        let index = match platform {
            PushPlatform::APNS => 0,
            PushPlatform::FCM => 1,
            _ => return true,
        };
        let mut state = self
            .owner
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pinned = self.tier == Tier::Pinned;
        if state.providers[index] == PROVIDER + PROVIDER_PINNED_RESERVE
            || (!pinned && state.shared_providers[index] == PROVIDER)
        {
            return false;
        }
        state.providers[index] += 1;
        if !pinned {
            state.shared_providers[index] += 1;
        }
        self.provider = Some(index);
        true
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self
            .owner
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pinned = self.tier == Tier::Pinned;
        state.total -= 1;
        if !pinned {
            state.shared -= 1;
        }
        if self.tier == Tier::New {
            state.newcomers -= 1;
        }
        let count = state
            .sources
            .get_mut(&self.source)
            .expect("reserved source");
        *count -= 1;
        if *count == 0 {
            state.sources.remove(&self.source);
        }
        if let Some(index) = self.provider {
            state.providers[index] -= 1;
            if !pinned {
                state.shared_providers[index] -= 1;
            }
        }
    }
}

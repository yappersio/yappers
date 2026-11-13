//! Capacity is reserved before spawn and retained by each actual provider job.
//! Mailboxes outside the allowlist share a small slice of it, so they can never
//! take the in-flight capacity the allowlisted mailboxes rely on.
use hub_core::{ids::IrohEndpointId, push::PushPlatform};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const GLOBAL: usize = 256;
const SOURCE: usize = 64;
const PROVIDER: usize = 128;
/// What unlisted mailboxes may hold together: one full batch. Allowlisted
/// mailboxes keep the rest, `GLOBAL - UNLISTED` in all and at least
/// `PROVIDER - UNLISTED` in each provider pool.
const UNLISTED: usize = 64;
const _: () = assert!(UNLISTED < PROVIDER && PROVIDER < GLOBAL);
#[derive(Default)]
pub(super) struct Admission(Mutex<Counts>);
#[derive(Default)]
struct Counts {
    total: usize,
    unlisted: usize,
    sources: HashMap<IrohEndpointId, usize>,
    providers: [usize; 2],
}
pub(super) struct Permit {
    owner: Arc<Admission>,
    source: IrohEndpointId,
    listed: bool,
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
        listed: bool,
        count: usize,
    ) -> Option<Vec<Permit>> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if count > GLOBAL - state.total
            || count > SOURCE - state.sources.get(&source).copied().unwrap_or(0)
            || (!listed && count > UNLISTED - state.unlisted)
        {
            return None;
        }
        state.total += count;
        if !listed {
            state.unlisted += count;
        }
        *state.sources.entry(source).or_default() += count;
        Some(
            (0..count)
                .map(|_| Permit {
                    owner: Arc::clone(self),
                    source,
                    listed,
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
        if state.providers[index] == PROVIDER {
            return false;
        }
        state.providers[index] += 1;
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
        state.total -= 1;
        if !self.listed {
            state.unlisted -= 1;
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
        }
    }
}

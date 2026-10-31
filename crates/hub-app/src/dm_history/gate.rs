use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::ids::DeviceId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use super::DmHistoryError;

type Peer = (DeviceId, u32);
/// The DM history sessions, inbound and outbound, one app runs at once.
const SESSION_PERMITS: u32 = 4;
struct Active {
    id: u64,
    preferred: bool,
    cancel: CancellationToken,
    done: CancellationToken,
}
#[derive(Default)]
struct State {
    next: u64,
    peers: BTreeMap<Peer, Active>,
}

/// All inbound and outbound sessions share four permits and one reservation per sibling.
/// A simultaneous dial initiated by the lower device id cancels the competing higher dial;
/// an uncontended higher dial remains valid so either device can nudge live history.
pub(crate) struct SessionAdmission {
    state: Arc<Mutex<State>>,
    permits: Arc<Semaphore>,
}
impl Default for SessionAdmission {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            permits: Arc::new(Semaphore::new(SESSION_PERMITS as usize)),
        }
    }
}
impl SessionAdmission {
    /// Waits until no session holds a permit or a reservation: every session that reserved here
    /// has returned, with all it recorded. A session's peer can finish before this side's session
    /// returns, and a preferred dial waiting for the one it superseded holds no permit yet. A
    /// served connection that has not reserved yet is not seen.
    #[cfg(test)]
    pub(super) async fn wait_idle(&self) {
        let idle = async {
            loop {
                let held = self.permits.acquire_many(SESSION_PERMITS).await;
                let held = held.expect("session permits are never closed");
                if self.state.lock().is_ok_and(|state| state.peers.is_empty()) {
                    return;
                }
                // The waiting reservation needs a permit to run and return.
                drop(held);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), idle)
            .await
            .expect("every session returned");
    }

    pub(super) fn reserve(
        &self,
        peer: Peer,
        local: DeviceId,
        initiator: DeviceId,
    ) -> Result<Reservation, DmHistoryError> {
        let preferred = initiator == local.min(peer.0);
        let mut state = self.state.lock().map_err(|_| DmHistoryError::Busy)?;
        let wait_for = if let Some(active) = state.peers.get(&peer) {
            if !preferred || active.preferred {
                return Err(DmHistoryError::Busy);
            }
            active.cancel.cancel();
            Some(active.done.clone())
        } else {
            None
        };
        let permit = if wait_for.is_some() {
            None
        } else {
            Some(
                self.permits
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| DmHistoryError::Busy)?,
            )
        };
        state.next = state.next.checked_add(1).ok_or(DmHistoryError::Busy)?;
        let id = state.next;
        let cancel = CancellationToken::new();
        let done = CancellationToken::new();
        state.peers.insert(
            peer,
            Active {
                id,
                preferred,
                cancel: cancel.clone(),
                done: done.clone(),
            },
        );
        Ok(Reservation {
            state: self.state.clone(),
            permits: self.permits.clone(),
            peer,
            id,
            cancel,
            done,
            wait_for,
            permit,
        })
    }
}

pub(super) struct Reservation {
    state: Arc<Mutex<State>>,
    permits: Arc<Semaphore>,
    peer: Peer,
    id: u64,
    pub(super) cancel: CancellationToken,
    done: CancellationToken,
    wait_for: Option<CancellationToken>,
    permit: Option<OwnedSemaphorePermit>,
}
impl Reservation {
    pub(super) async fn activate(&mut self) -> Result<(), DmHistoryError> {
        if self.cancel.is_cancelled() {
            return Err(DmHistoryError::Cancelled);
        }
        if self.permit.is_none() {
            self.permit = Some(tokio::select! {
                _ = self.cancel.cancelled() => return Err(DmHistoryError::Cancelled),
                permit = tokio::time::timeout(Duration::from_secs(3), async {
                    if let Some(done) = &self.wait_for { done.cancelled().await; }
                    self.permits.clone().acquire_owned().await.map_err(|_| DmHistoryError::Busy)
                }) => permit.map_err(|_| DmHistoryError::Busy)??,
            });
        }
        Ok(())
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.cancel.cancel();
        drop(self.permit.take());
        self.done.cancel();
        if let Ok(mut state) = self.state.lock() {
            if state
                .peers
                .get(&self.peer)
                .is_some_and(|active| active.id == self.id)
            {
                state.peers.remove(&self.peer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn device(marker: u8) -> DeviceId {
        DeviceId::from_bytes([marker; 32])
    }
    #[tokio::test]
    async fn preferred_cross_dial_preempts_and_old_drop_keeps_new_reservation() {
        let admission = SessionAdmission::default();
        let mut old = admission
            .reserve((device(1), 1), device(2), device(2))
            .unwrap();
        old.activate().await.unwrap();
        let mut preferred = admission
            .reserve((device(1), 1), device(2), device(1))
            .unwrap();
        assert!(old.cancel.is_cancelled());
        drop(old);
        preferred.activate().await.unwrap();
        assert!(matches!(
            admission.reserve((device(1), 1), device(2), device(2)),
            Err(DmHistoryError::Busy)
        ));
    }
    #[tokio::test]
    async fn all_directions_share_four_permits_and_higher_uncontended_dial_is_live() {
        let admission = SessionAdmission::default();
        let mut held = Vec::new();
        for marker in 1..=4 {
            let initiator = if marker % 2 == 0 {
                device(9)
            } else {
                device(marker)
            };
            let mut reservation = admission
                .reserve((device(marker), 1), device(9), initiator)
                .unwrap();
            reservation.activate().await.unwrap();
            held.push(reservation);
        }
        assert!(matches!(
            admission.reserve((device(5), 1), device(9), device(5)),
            Err(DmHistoryError::Busy)
        ));
        assert_eq!(admission.permits.available_permits(), 0);
        drop(held);
        assert_eq!(admission.permits.available_permits(), 4);
    }
}

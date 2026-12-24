//! The offer that wakes a callee's closed devices for an outgoing call.
//!
//! A phone whose app is closed hears of a call only through its mailbox's push, so the caller
//! queues one audio offer per call beside its rings. The delivery that carries it decides, as
//! for a message, whether a mailbox copy is needed: a device that answers over the live link
//! gets none. Once the call is answered or ends, the offer is withdrawn, so no copy that has
//! not left yet wakes a phone for a call that is over.
//!
//! Nothing here holds up the call: the offer is written off its task, and one that could not
//! be written is logged and forgotten.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::ids::{AccountId, DeliveryId};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use tokio::task::{JoinHandle, spawn_blocking};

use super::{CALLEE_RING_GRACE, DM_CALL_RING_TIMEOUT, wall_ms};
use crate::HubApp;

/// How long an offer lives: as long as a callee device may ring for the call.
const OFFER_LIFE: Duration = DM_CALL_RING_TIMEOUT.saturating_add(CALLEE_RING_GRACE);

/// How many withdrawn offers this device remembers. One is past its life long before this many
/// calls follow it.
const WITHDRAWN_OFFERS: usize = 16;

/// One outgoing call's offer.
pub(super) struct CallOffer {
    local_account: AccountId,
    peer_account: AccountId,
    withdrawn: Arc<AtomicBool>,
    written: JoinHandle<Option<DeliveryId>>,
}

impl CallOffer {
    /// Queues the offer of a call to `peer_account`, an accepted contact.
    pub(super) fn send(
        app: &Arc<HubApp>,
        local_account: AccountId,
        device: Arc<DeviceKeyBundle>,
        peer_account: AccountId,
    ) -> Self {
        let app = Arc::clone(app);
        let withdrawn = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&withdrawn);
        let written = spawn_blocking(move || {
            if ended.load(Ordering::Acquire) {
                return None;
            }
            let life_ms = u64::try_from(OFFER_LIFE.as_millis()).unwrap_or(u64::MAX);
            match app.audio_control_authoring().call_offer(
                device,
                local_account,
                peer_account,
                wall_ms(),
                life_ms,
                &mut OsEntropy,
            ) {
                Ok(delivery) => {
                    app.signal_delivery_retry_for_new_work(local_account, peer_account);
                    Some(delivery.envelope.delivery_id)
                }
                Err(error) => {
                    tracing::info!(%error, "dm call: no wake offer, the call goes on without it");
                    None
                }
            }
        });
        Self {
            local_account,
            peer_account,
            withdrawn,
            written,
        }
    }

    /// The call was answered or ended: whatever of the offer has not left yet stays here.
    pub(super) fn withdraw(self, app: &Arc<HubApp>) {
        self.withdrawn.store(true, Ordering::Release);
        let app = Arc::clone(app);
        tokio::spawn(async move {
            let Ok(Some(delivery_id)) = self.written.await else {
                return;
            };
            app.dm_calls.offer_withdrawn(delivery_id);
            let cancelled = spawn_blocking(move || {
                app.store().outbox().cancel_pending_for_route(
                    self.local_account,
                    self.peer_account,
                    delivery_id,
                    wall_ms(),
                )
            })
            .await;
            if let Ok(Err(error)) = cancelled {
                tracing::debug!(%error, "dm call: a wake offer was left to expire");
            }
        });
    }
}

/// The offers this device withdrew lately, newest last.
#[derive(Default)]
pub(super) struct WithdrawnOffers(std::collections::VecDeque<DeliveryId>);

impl WithdrawnOffers {
    pub(super) fn add(&mut self, offer: DeliveryId) {
        if self.0.len() == WITHDRAWN_OFFERS {
            self.0.pop_front();
        }
        self.0.push_back(offer);
    }

    pub(super) fn contains(&self, offer: DeliveryId) -> bool {
        self.0.contains(&offer)
    }
}

//! Current slot registration and wake capture; R5 tokens remain sealed per
//! configured service, while receive work uses the one account fetch owner.
use super::{LastPushRegistration, PushAttemptError, registration};
use crate::{
    DmCallDirection, DmCallPhase, DmCallView, HubApp, mailbox_poll_runtime::MailboxPollHandle,
};
use hub_core::push::{PushRegistrationPlain, PushWakeClass};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    IrohEndpoint,
    push::{PushGatewayDescriptor, YAPPERS_PUSH_GATEWAYS},
};
use std::{sync::Arc, time::Duration};

/// Owned current account-network capture; callers release shell locks before I/O.
#[derive(Clone)]
pub struct PushNetwork {
    pub(crate) app: Arc<HubApp>,
    pub(crate) endpoint: IrohEndpoint,
    pub(crate) device: Arc<DeviceKeyBundle>,
    pub(crate) account_id: hub_core::ids::AccountId,
    pub(crate) poll: Option<MailboxPollHandle>,
}
#[derive(Clone, Copy, Debug, Default)]
/// Actual wake work; a hint never promises delivery or availability.
pub struct PushWakeOutcome {
    /// Items inspected by the shared current fetch opportunity.
    pub fetched_items: u32,
    /// Current authenticated incoming ring, if one was admitted.
    pub incoming_call: Option<DmCallView>,
    /// The native callback's shorter execution budget ended.
    pub timed_out: bool,
    /// The call this wake watched was answered on another device before it rang here.
    pub answered_elsewhere: bool,
    /// The call this wake watched was cancelled before it rang here.
    pub cancelled: bool,
}
/// The longest a MESSAGE wake keeps its native caller's push thread.
pub(crate) const MESSAGE_WAKE_CAP: Duration = Duration::from_secs(8);
/// The longest a CALL wake waits for its ring, its fetch included.
///
/// An iPhone already shows the call while this runs, and a push cannot tell that its caller has
/// hung up since: for such a call the phone rings this long and stops. So the wait is no longer
/// than a caller still ringing needs to reach a phone that just came up: about three seconds
/// until this device is on its relay, four until the caller's next dial, and three for a
/// handshake through a slow relay. A ring that comes later still rings, as a call of its own.
pub(crate) const CALL_RING_WAIT: Duration = Duration::from_secs(10);
pub(crate) fn wall_ms() -> u64 {
    hub_core::time::unix_now_ms_saturating()
}
impl PushNetwork {
    /// Local selection only; public slot identities never expose native tokens or signing seeds.
    pub async fn registration_selection(&self) -> Result<Option<[u8; 32]>, PushAttemptError> {
        let app = Arc::clone(&self.app);
        let account = self.account_id;
        let device = Arc::clone(&self.device);
        tokio::task::spawn_blocking(move || {
            let Some(image) = app
                .store()
                .mailbox()
                .current_control_image(account)
                .map_err(|_| PushAttemptError::Retry)?
            else {
                return Ok(None);
            };
            let locator = image
                .row()
                .own_authority
                .decode()
                .map_err(|_| PushAttemptError::Retry)?;
            let mut hash = blake3::Hasher::new_derive_key("hub.push.local-slot-selection.v1");
            hash.update(account.as_bytes());
            hash.update(device.device_id().as_bytes());
            hash.update(&device.generation().to_be_bytes());
            for exact in locator.routes.as_slice() {
                let service = exact
                    .decode()
                    .and_then(|route| route.store.decode())
                    .map_err(|_| PushAttemptError::Retry)?
                    .store_id;
                let row = app
                    .store()
                    .mailbox()
                    .store_control(account, service)
                    .map_err(|_| PushAttemptError::Retry)?
                    .ok_or(PushAttemptError::Retry)?;
                let roster = row.roster.decode().map_err(|_| PushAttemptError::Retry)?;
                let key = device
                    .derive_mailbox_slot(service, roster.allocation)
                    .map_err(|_| PushAttemptError::Retry)?;
                let slot = hub_crypto::mailbox::slot_id(key.public_key(), service)
                    .map_err(|_| PushAttemptError::Retry)?;
                hash.update(service.as_bytes());
                hash.update(slot.as_bytes());
                hash.update(&roster.epoch.to_be_bytes());
            }
            Ok(Some(*hash.finalize().as_bytes()))
        })
        .await
        .map_err(|_| PushAttemptError::Retry)?
    }

    pub(crate) async fn wake_sibling(
        &self,
        target: (hub_core::ids::DeviceId, u32),
    ) -> Result<(), PushAttemptError> {
        super::sibling::wake(self, target).await
    }
    /// Sets or clears this slot's R5 envelope at every selected store.
    /// `decision_version` is the persisted monotonic owner counter, not wall time.
    pub async fn register(
        &self,
        tokens: Option<PushRegistrationPlain>,
        decision_version: u64,
    ) -> Result<Option<LastPushRegistration>, PushAttemptError> {
        self.register_with_gateways(tokens, decision_version, YAPPERS_PUSH_GATEWAYS)
            .await
    }
    /// Uses explicit installed gateway keys, never keys learned from a push blob.
    pub async fn register_with_gateways(
        &self,
        tokens: Option<PushRegistrationPlain>,
        decision_version: u64,
        gateways: &[PushGatewayDescriptor],
    ) -> Result<Option<LastPushRegistration>, PushAttemptError> {
        registration::register(self, tokens, decision_version, gateways).await
    }
    /// One request to the existing fetch/ingress owner; no second fetch loop. A CALL returns
    /// with its ring as soon as one is here, without one as soon as it was turned away, or after
    /// [`CALL_RING_WAIT`]. A MESSAGE also waits for the Space catch-up it starts to settle, never
    /// longer than [`MESSAGE_WAKE_CAP`]: its caller holds the native push thread.
    pub async fn handle_push_wake(
        &self,
        class: PushWakeClass,
        budget: Duration,
    ) -> PushWakeOutcome {
        if class == PushWakeClass::CALL {
            return self.handle_call_wake(budget).await;
        }
        let space_window = class == PushWakeClass::MESSAGE;
        let budget = if space_window {
            budget.min(MESSAGE_WAKE_CAP)
        } else {
            budget
        };
        let deadline = tokio::time::Instant::now() + budget;
        let progress = self.app.sibling_wake.space_progress();
        // Ask live authenticated Space sessions for their current digests immediately;
        // the existing bounded session scheduler also reconsiders disconnected Spaces.
        // No mailbox metadata identifies a Space, and no second sync loop is created.
        if space_window && !budget.is_zero() {
            // The hint proves no account state. Reuse the existing once-per-minute weak
            // hint path so a device can learn a Space it has not synced yet.
            self.app
                .wake_account_sync_for_unverified_copy(self.account_id);
            self.app.sibling_wake.catchup.notify_waiters();
            self.app.scoped_room_runtime.request_push_catchup();
        }
        let (fetched_items, timed_out) = match &self.poll {
            Some(poll) => {
                bounded_fetch(
                    poll.poll_now(),
                    deadline.saturating_duration_since(tokio::time::Instant::now()),
                )
                .await
            }
            None => (0, false),
        };
        if space_window {
            // A content-free hint cannot identify which Space must catch up: wait for the
            // catch-up's admitted messages to settle, with no polling or second fetch loop.
            self.app
                .sibling_wake
                .settle_catchup(progress, fetched_items > 0, deadline)
                .await;
        }
        PushWakeOutcome {
            fetched_items,
            incoming_call: None,
            timed_out,
            answered_elsewhere: false,
            cancelled: false,
        }
    }

    /// Fetches once and waits for the ring the push announced, which the caller dials directly:
    /// the mailbox never carries it. A ring that is here already ends the wait at once.
    async fn handle_call_wake(&self, budget: Duration) -> PushWakeOutcome {
        let started = tokio::time::Instant::now();
        let budget = budget.min(CALL_RING_WAIT);
        let deadline = started + budget;
        let fetch = async {
            match &self.poll {
                Some(poll) => bounded_fetch(poll.poll_now(), budget).await,
                None => (0, false),
            }
        };
        let ring = self.incoming_ring();
        let mut turned_away = self.app.dm_calls().subscribe_turned_away();
        tokio::pin!(fetch, ring);
        let mut fetched = None;
        let mut turned_away_reason = crate::dm_call::RingTurnedAway::None;
        let incoming_call = loop {
            tokio::select! {
                biased;
                call = &mut ring => break call,
                done = &mut fetch, if fetched.is_none() => fetched = Some(done),
                // The call came and is not to ring here: nothing is left to wait for.
                Ok(()) = turned_away.changed() => {
                    fetched.get_or_insert((0, false));
                    turned_away_reason = *turned_away.borrow_and_update();
                    break None;
                }
                () = tokio::time::sleep_until(deadline) => break None,
            }
        };
        let (fetched_items, timed_out) = fetched.unwrap_or((0, true));
        // A ring that is here shows itself: the caller needs no notice in its place.
        let timed_out = timed_out && incoming_call.is_none();
        let answered_elsewhere =
            turned_away_reason == crate::dm_call::RingTurnedAway::AnsweredElsewhere;
        let cancelled = turned_away_reason == crate::dm_call::RingTurnedAway::Cancelled;
        if incoming_call.is_none() {
            tracing::info!(
                fetched = fetched_items,
                timed_out,
                answered_elsewhere,
                cancelled,
                waited_ms = millis(started.elapsed()),
                "push: call wake ended without a ring"
            );
        }
        PushWakeOutcome {
            fetched_items,
            incoming_call,
            timed_out,
            answered_elsewhere,
            cancelled,
        }
    }

    /// The call that rings for this account, once one does; `None` when none can any more.
    async fn incoming_ring(&self) -> Option<DmCallView> {
        let mut calls = self.app.dm_calls().subscribe();
        calls
            .wait_for(|call| {
                call.is_some_and(|call| {
                    call.owner.account_id == self.account_id
                        && call.direction == DmCallDirection::Incoming
                        && call.phase == DmCallPhase::Ringing
                })
            })
            .await
            .ok()
            .and_then(|call| *call)
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

pub(super) async fn bounded_fetch(
    fetch: impl std::future::Future<
        Output = Result<crate::MailboxPollReport, crate::MailboxPollRuntimeError>,
    >,
    budget: Duration,
) -> (u32, bool) {
    match tokio::time::timeout(budget, fetch).await {
        Ok(Ok(report)) => (u32::from(report.items), false),
        Ok(Err(_)) => (0, false),
        Err(_) => (0, true),
    }
}

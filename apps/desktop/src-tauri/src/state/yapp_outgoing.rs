//! What this account's Yapps still have to send, whether or not their page is open
//! (`hub_store::webxdc_state`'s outgoing rows): updates a page was told are accepted, the setup
//! of a Yapp just published, and the friend packets authored DM updates owe. One worker per open
//! account takes them in order and tries again what could not go out yet; rows a quit or a crash
//! left are taken at the next start.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{ids::AccountId, webxdc::WebxdcInstanceId};
use hub_crypto::WebxdcStorageKey;
use hub_store::{
    WebxdcAcceptedUpdate, WebxdcInstance, WebxdcOwedSetup, WebxdcPlace, WebxdcSetupPlace,
    WebxdcWaitingUpdate,
};
use tokio::time::Instant;

use super::{DesktopState, DesktopStateError, StartupAccount, scoped_spaces::ScopedErrorKind};

/// The most accepted updates that wait in memory for their row, over every open page.
///
/// bound: live -- storing them frees the room; one past it is refused.
const MAX_UNSTORED_UPDATES: usize = 1_024;
/// The pace updates of one instance are authored at: a burst, then one each spacing. The pace
/// every member's device judges an author by (`hub_core::webxdc_records::APP_UPDATE_PACE`) is
/// held by the authoring itself: past it nothing is signed, and the update waits
/// ([`AuthorError::Paced`]).
const AUTHOR_BURST: u32 = 20;
const AUTHOR_SPACING: Duration = Duration::from_millis(1_100);
/// The rest before what could not go out is tried again; it doubles while nothing moves.
const FIRST_REST: Duration = Duration::from_secs(5);
const LONGEST_REST: Duration = Duration::from_secs(5 * 60);
/// How long the worker looks for a published Yapp by itself; later each start and each other
/// send looks once more.
const SETUP_LOOKED_FOR_MS: u64 = 60 * 60 * 1_000;
/// A setup whose Yapp never appeared is given up after this long.
const SETUP_KEPT_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

/// One update a page was told is accepted, before its row is written.
struct Accepted {
    account: AccountId,
    instance: WebxdcInstanceId,
    key: Arc<WebxdcStorageKey>,
    update: WebxdcAcceptedUpdate,
}

/// An update given up for good: its instance and the refusal's stable code.
pub(crate) type RefusedUpdate = (WebxdcInstanceId, &'static str);

#[derive(Default)]
pub(crate) struct YappOutgoing {
    accepted: Mutex<VecDeque<Accepted>>,
    /// Held while accepted updates move to their rows, so two callers keep their order.
    storing: Mutex<()>,
    wake: tokio::sync::Notify,
    /// One pass at a time: an instance's updates are authored in their order. It holds each
    /// instance's pace.
    pass: tokio::sync::Mutex<HashMap<WebxdcInstanceId, AuthorPace>>,
    /// The updates stored before packets were owed have been looked through.
    looked_through: AtomicBool,
    /// Updates given up, until the worker tells of them.
    refused: Mutex<Vec<RefusedUpdate>>,
}

impl YappOutgoing {
    fn refused(&self) -> std::sync::MutexGuard<'_, Vec<RefusedUpdate>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A bucket of [`AUTHOR_BURST`] that refills one each [`AUTHOR_SPACING`].
struct AuthorPace {
    used: u32,
    since: Instant,
}

impl AuthorPace {
    fn new(now: Instant) -> Self {
        Self {
            used: 0,
            since: now,
        }
    }

    /// How long until one more update may be authored; zero when it may now.
    fn wait(&mut self, now: Instant) -> Duration {
        while self.used > 0 && now.duration_since(self.since) >= AUTHOR_SPACING {
            self.used -= 1;
            self.since += AUTHOR_SPACING;
        }
        if self.used == 0 {
            self.since = now;
        }
        if self.used < AUTHOR_BURST {
            Duration::ZERO
        } else {
            (self.since + AUTHOR_SPACING).duration_since(now)
        }
    }

    /// Whether the bucket is whole again: a new one is the same.
    fn is_idle(&mut self, now: Instant) -> bool {
        self.wait(now);
        self.used == 0
    }

    fn take(&mut self) {
        self.used += 1;
    }
}

/// What one pass left behind.
#[derive(Debug, Default)]
pub(crate) struct OutgoingPass {
    /// Something went out or was settled.
    pub(crate) moved: bool,
    /// An update waits for its pace until this long from now.
    pub(crate) paced: Option<Duration>,
    /// Something failed and is tried again after a rest.
    pub(crate) failed: bool,
}

impl OutgoingPass {
    fn pace(&mut self, wait: Duration) {
        self.paced = Some(self.paced.map_or(wait, |held| held.min(wait)));
    }
}

/// What became of one owed packet.
enum OwedPacketOutcome {
    Queued,
    /// The friend's route is full, or the store was not ready: tried again after a rest.
    Waits,
    /// The peer is no friend now: nothing is tried again until something else wakes the worker.
    NoFriend,
}

/// Why an update was not authored.
pub(super) enum AuthorError {
    /// Past this device's pace, or the friend's route is full, until this time.
    Paced {
        retry_at_ms: u64,
        error: DesktopStateError,
    },
    Failed(DesktopStateError),
}

impl From<DesktopStateError> for AuthorError {
    fn from(error: DesktopStateError) -> Self {
        Self::Failed(error)
    }
}

impl AuthorError {
    /// The refusal as a command answers it.
    pub(super) fn into_state_error(self) -> DesktopStateError {
        match self {
            Self::Paced { error, .. } | Self::Failed(error) => error,
        }
    }
}

/// Whether the same update may go out later: the store, the device or a key is not ready. Any
/// other refusal is about the update or the person's standing and stays one.
fn passes_later(error: &DesktopStateError) -> bool {
    match error {
        DesktopStateError::Webxdc(code) => *code == "webxdc_unavailable",
        DesktopStateError::Scoped(kind) => matches!(
            kind,
            ScopedErrorKind::StorageUnavailable
                | ScopedErrorKind::ActionChanged
                | ScopedErrorKind::Busy
                | ScopedErrorKind::NetworkUnavailable
                | ScopedErrorKind::ClockUnavailable
                | ScopedErrorKind::ClockBehind
                | ScopedErrorKind::ChannelCatchingUp
                | ScopedErrorKind::SendPaced
        ),
        _ => true,
    }
}

impl DesktopState {
    /// Takes over one update a page's `sendUpdate` accepted: it goes out even when the page
    /// closes now. False when too many wait already.
    pub(crate) fn yapp_accept_update(
        &self,
        account: AccountId,
        instance: WebxdcInstanceId,
        key: &Arc<WebxdcStorageKey>,
        update: WebxdcAcceptedUpdate,
    ) -> bool {
        {
            let mut accepted = self
                .yapp_outgoing
                .accepted
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if accepted.len() >= MAX_UNSTORED_UPDATES {
                return false;
            }
            accepted.push_back(Accepted {
                account,
                instance,
                key: Arc::clone(key),
                update,
            });
        }
        self.yapp_outgoing.wake.notify_one();
        true
    }

    /// Writes the accepted updates to their rows, in order; a write that fails keeps them for
    /// the next call. One whose instance has too many waiting is given up.
    pub(crate) fn yapp_store_accepted(&self) -> Result<(), DesktopStateError> {
        let outgoing = &self.yapp_outgoing;
        let _storing = outgoing
            .storing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            // The next run of one instance: one write, and the order across runs is kept.
            let run: Vec<Accepted> = {
                let mut accepted = outgoing
                    .accepted
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let Some((account, instance)) = accepted
                    .front()
                    .map(|first| (first.account, first.instance))
                else {
                    return Ok(());
                };
                let end = accepted
                    .iter()
                    .position(|next| next.account != account || next.instance != instance)
                    .unwrap_or(accepted.len());
                accepted.drain(..end).collect()
            };
            let Some(first) = run.first() else {
                return Ok(());
            };
            let (account, instance, key) = (first.account, first.instance, Arc::clone(&first.key));
            let updates: Vec<WebxdcAcceptedUpdate> =
                run.iter().map(|entry| entry.update.clone()).collect();
            match self
                .app
                .store()
                .webxdc_state()
                .put_accepted_updates(&key, account, &instance, &updates)
            {
                Ok(kept) => outgoing.refused().extend(std::iter::repeat_n(
                    (instance, "webxdc_too_fast"),
                    updates.len() - kept,
                )),
                Err(error) => {
                    tracing::warn!(?error, "accepted Yapp updates could not be stored yet");
                    let mut accepted = outgoing
                        .accepted
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    for entry in run.into_iter().rev() {
                        accepted.push_front(entry);
                    }
                    return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
                }
            }
        }
    }

    /// Runs the worker until the account's tasks stop. `refused` hears of every update given up.
    pub(crate) async fn run_yapp_outgoing(
        self: Arc<Self>,
        refused: impl Fn(&WebxdcInstanceId, &'static str) + Send,
    ) {
        let mut rest = FIRST_REST;
        loop {
            let pass = self.yapp_outgoing_pass().await;
            let mut given_up = std::mem::take(&mut *self.yapp_outgoing.refused());
            given_up.dedup();
            for (instance, code) in &given_up {
                refused(instance, code);
            }
            if pass.moved {
                rest = FIRST_REST;
            }
            let again = match (pass.paced, pass.failed) {
                (paced, true) => {
                    let after = paced.map_or(rest, |paced| paced.min(rest));
                    rest = (rest * 2).min(LONGEST_REST);
                    Some(after)
                }
                (paced, false) => paced,
            };
            let wake = self.yapp_outgoing.wake.notified();
            match again {
                Some(after) => {
                    let _ = tokio::time::timeout(after, wake).await;
                }
                None => wake.await,
            }
        }
    }

    /// Takes everything that may go out now.
    pub(crate) async fn yapp_outgoing_pass(&self) -> OutgoingPass {
        let mut paces = self.yapp_outgoing.pass.lock().await;
        let now = Instant::now();
        paces.retain(|_, pace| !pace.is_idle(now));
        let mut pass = OutgoingPass {
            failed: hub_app::run_store_work(|| self.yapp_store_accepted()).is_err(),
            ..OutgoingPass::default()
        };
        let Some(account) = self.event_account_id() else {
            return pass;
        };
        if !self.yapp_outgoing.looked_through.load(Ordering::Acquire) {
            match self.yapp_owe_unsent_packets(account) {
                Ok(()) => self
                    .yapp_outgoing
                    .looked_through
                    .store(true, Ordering::Release),
                Err(error) => {
                    tracing::warn!(?error, "unsent Yapp packets could not be looked for yet");
                    pass.failed = true;
                }
            }
        }
        match hub_app::run_store_work(|| self.app.store().webxdc_state().outgoing_waits(account)) {
            Ok(true) => {}
            Ok(false) => return pass,
            Err(error) => {
                tracing::warn!(?error, "the waiting Yapp updates could not be read");
                pass.failed = true;
                return pass;
            }
        }
        let Ok(key) = self.webxdc_device_key().await else {
            pass.failed = true;
            return pass;
        };
        self.yapp_settle_setups(account, &key, &mut pass).await;
        self.yapp_author_accepted(account, &key, &mut paces, &mut pass)
            .await;
        match self.yapp_send_owed_packets(account, &key).await {
            Ok((sent, left)) => {
                pass.moved |= sent;
                pass.failed |= left;
            }
            Err(error) => {
                tracing::debug!(?error, "owed Yapp packets wait");
                pass.failed = true;
            }
        }
        pass
    }

    fn yapp_owe_unsent_packets(&self, account: AccountId) -> Result<(), DesktopStateError> {
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let owed = hub_app::run_store_work(|| {
            self.app
                .store()
                .webxdc_state()
                .owe_unsent_packets(account, identity.device_id())
        })
        .map_err(|_| DesktopStateError::Webxdc("webxdc_unavailable"))?;
        if owed > 0 {
            tracing::info!(
                owed,
                "Yapp updates an earlier version never sent go out now"
            );
        }
        Ok(())
    }

    /// Authors the accepted updates, each instance in its own order and pace: one that waits
    /// holds up only its own instance.
    async fn yapp_author_accepted(
        &self,
        account: AccountId,
        key: &WebxdcStorageKey,
        paces: &mut HashMap<WebxdcInstanceId, AuthorPace>,
        pass: &mut OutgoingPass,
    ) {
        let webxdc = self.app.store().webxdc_state();
        let Ok(instances) =
            hub_app::run_store_work(|| webxdc.instances_with_accepted_updates(account))
        else {
            pass.failed = true;
            return;
        };
        for instance in instances {
            loop {
                let next = hub_app::run_store_work(|| {
                    webxdc.next_accepted_update(key, account, &instance)
                });
                let update = match next {
                    Ok(Some(update)) => update,
                    Ok(None) => break,
                    Err(error) => {
                        tracing::warn!(?error, "a waiting Yapp update could not be read");
                        pass.failed = true;
                        break;
                    }
                };
                let pace = paces
                    .entry(instance)
                    .or_insert_with(|| AuthorPace::new(Instant::now()));
                let wait = pace.wait(Instant::now());
                if !wait.is_zero() {
                    pass.pace(wait);
                    break;
                }
                match self
                    .webxdc_author_accepted(account, &instance, key, &update)
                    .await
                {
                    Ok(()) => {
                        pace.take();
                        pass.moved = true;
                    }
                    Err(AuthorError::Paced { retry_at_ms, .. }) => {
                        pass.pace(Duration::from_millis(
                            retry_at_ms.saturating_sub(super::now_ms()).max(1),
                        ));
                        break;
                    }
                    Err(AuthorError::Failed(error)) if passes_later(&error) => {
                        tracing::warn!(?error, "a Yapp update waits");
                        pass.failed = true;
                        break;
                    }
                    Err(AuthorError::Failed(error)) => {
                        tracing::warn!(?error, "a Yapp update could not be sent");
                        let removed = hub_app::run_store_work(|| {
                            webxdc.remove_accepted_update(account, &instance, update.seq)
                        });
                        if removed.is_err() {
                            pass.failed = true;
                            break;
                        }
                        pass.moved = true;
                        self.yapp_outgoing.refused().push((
                            instance,
                            crate::command_error::CommandError::from(error).code(),
                        ));
                    }
                }
            }
        }
    }

    async fn webxdc_author_accepted(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        key: &WebxdcStorageKey,
        waiting: &WebxdcWaitingUpdate,
    ) -> Result<(), AuthorError> {
        let record = self
            .app
            .webxdc()
            .instance(account, instance)
            .map_err(super::map_webxdc_error)?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        self.webxdc_author(&record, key, super::webxdc::Authoring::Accepted(waiting))
            .await
    }

    /// Queues what is owed right after an update was authored; what cannot go out now is the
    /// worker's.
    pub(super) async fn yapp_send_owed_now(&self, account: AccountId, key: &WebxdcStorageKey) {
        match self.yapp_send_owed_packets(account, key).await {
            Ok((_, false)) => return,
            Ok((_, true)) => {}
            Err(error) => tracing::warn!(?error, "a Yapp update's packet stays owed"),
        }
        self.yapp_outgoing.wake.notify_one();
    }

    /// Queues the friend packets authored updates still owe, each friend's in order. Returns
    /// whether one was queued and whether any is to be tried again.
    async fn yapp_send_owed_packets(
        &self,
        account: AccountId,
        key: &WebxdcStorageKey,
    ) -> Result<(bool, bool), DesktopStateError> {
        let webxdc = self.app.store().webxdc_state();
        let unreadable = |_| DesktopStateError::Webxdc("webxdc_unavailable");
        let first = hub_app::run_store_work(|| webxdc.next_owed_packet(key, account, None))
            .map_err(unreadable)?;
        let Some(mut packet) = first else {
            return Ok((false, false));
        };
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::PacketNetworkUnavailable)
            .await?;
        let (mut sent, mut left) = (false, false);
        let result = loop {
            let queued = self
                .yapp_queue_owed_packet(&device, &binding, &packet)
                .await;
            let after = match queued {
                Ok(OwedPacketOutcome::Queued) => {
                    sent = true;
                    packet.next()
                }
                // The friend's later packets wait behind this one.
                Ok(outcome) => {
                    left |= matches!(outcome, OwedPacketOutcome::Waits);
                    packet.next_peer()
                }
                Err(error) => break Err(error),
            };
            match hub_app::run_store_work(|| webxdc.next_owed_packet(key, account, Some(&after))) {
                Ok(Some(next)) => packet = next,
                Ok(None) => break Ok((sent, left)),
                Err(error) => break Err(unreadable(error)),
            }
        };
        device.lock();
        result
    }

    /// Queues one owed packet, or says why not. An error ends the walk: nothing can be queued
    /// now.
    async fn yapp_queue_owed_packet(
        &self,
        device: &hub_app::UnlockedLocalDevice,
        binding: &super::device_unlock::DeviceUnlockBinding,
        packet: &hub_store::WebxdcOwedPacket,
    ) -> Result<OwedPacketOutcome, DesktopStateError> {
        // As every DM send: the account view is made current with `operations` free, and the
        // enqueue reads the stored one (`send_packet_owing_poll`).
        let deadline = std::time::Instant::now() + hub_app::ACCOUNT_VIEW_WAIT;
        loop {
            let view_current = hub_app::run_store_work(|| {
                self.app
                    .await_current_account_view(packet.account, deadline)
            });
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(binding, device) {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            let queued = hub_app::run_store_work(|| {
                if !self
                    .app
                    .store()
                    .outbox()
                    .app_update_has_room(packet.account, packet.peer)
                    .unwrap_or(false)
                {
                    return Ok(OwedPacketOutcome::Waits);
                }
                // Queued before by another pass counts as out.
                hub_app::with_stored_account_view(|| {
                    hub_app::enqueue_owed_app_update(&self.app, device.signing_device(), packet)
                })
                .map(|_| OwedPacketOutcome::Queued)
            });
            match queued {
                Ok(outcome) => return Ok(outcome),
                Err(error) if error.is_contact_not_accepted() => {
                    return Ok(OwedPacketOutcome::NoFriend);
                }
                Err(error)
                    if view_current
                        && error.is_account_view_unavailable()
                        && std::time::Instant::now() < deadline => {}
                Err(error) => {
                    tracing::warn!(?error, "an owed Yapp packet could not be queued yet");
                    return Ok(OwedPacketOutcome::Waits);
                }
            }
        }
    }

    /// Keeps what a Yapp about to be published still needs here, before it is published.
    pub(crate) async fn webxdc_owe_setup(
        &self,
        place: WebxdcSetupPlace,
        bundle_hash: [u8; 32],
        payload: Option<String>,
    ) -> Result<WebxdcOwedSetup, DesktopStateError> {
        let unavailable = DesktopStateError::Webxdc("webxdc_unavailable");
        let mut id = [0_u8; 16];
        if hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut id).is_err() {
            return Err(unavailable);
        }
        let Some(account) = self.event_account_id() else {
            return Err(unavailable);
        };
        let key = self
            .webxdc_device_key()
            .await
            .map_err(|_| DesktopStateError::Webxdc("webxdc_unavailable"))?;
        let setup = WebxdcOwedSetup {
            id,
            place,
            bundle_hash,
            created_at_ms: super::now_ms(),
            payload,
        };
        hub_app::run_store_work(|| {
            self.app
                .store()
                .webxdc_state()
                .put_owed_setup(&key, account, &setup)
        })
        .map_err(|_| unavailable)?;
        Ok(setup)
    }

    /// The Yapp of `setup` was not published.
    pub(crate) fn webxdc_forget_setup(&self, setup: &WebxdcOwedSetup) {
        let Some(account) = self.event_account_id() else {
            return;
        };
        if let Err(error) = hub_app::run_store_work(|| {
            self.app
                .store()
                .webxdc_state()
                .forget_owed_setup(account, &setup.id)
        }) {
            tracing::warn!(?error, "the setup of an unpublished Yapp is left to expire");
        }
    }

    /// The Yapp of `setup` is published, as `instance` when that is known here already: settles
    /// the setup and sends its values. What fails is logged and stays owed.
    pub(crate) async fn webxdc_setup_published(
        &self,
        setup: &WebxdcOwedSetup,
        instance: Option<&WebxdcInstanceId>,
    ) {
        if let (Some(instance), Some(account), Ok(key)) = (
            instance,
            self.event_account_id(),
            self.webxdc_device_key().await,
        ) && let Err(error) = hub_app::run_store_work(|| {
            self.app
                .store()
                .webxdc_state()
                .settle_owed_setup(&key, account, setup, instance)
        }) {
            tracing::warn!(?error, "the setup of a published Yapp stays owed");
        }
        self.yapp_outgoing_pass().await;
        // The worker goes on with what could not go out yet.
        self.yapp_outgoing.wake.notify_one();
    }

    /// Settles each owed setup whose Yapp this device holds by now.
    async fn yapp_settle_setups(
        &self,
        account: AccountId,
        key: &WebxdcStorageKey,
        pass: &mut OutgoingPass,
    ) {
        let webxdc = self.app.store().webxdc_state();
        let Ok(setups) = hub_app::run_store_work(|| webxdc.owed_setups(key, account)) else {
            pass.failed = true;
            return;
        };
        for setup in setups {
            let found = match self.yapp_setup_instance(account, &setup).await {
                Ok(found) => found,
                Err(error) => {
                    tracing::debug!(?error, "an owed Yapp setup waits");
                    pass.failed = true;
                    continue;
                }
            };
            let age_ms = super::now_ms().saturating_sub(setup.created_at_ms);
            let settled = match found {
                Some(instance) => hub_app::run_store_work(|| {
                    webxdc.settle_owed_setup(key, account, &setup, &instance)
                }),
                None if age_ms > SETUP_KEPT_MS => {
                    hub_app::run_store_work(|| webxdc.forget_owed_setup(account, &setup.id))
                        .map(|()| true)
                }
                // The publication may be under way, or its message not read here yet.
                None => {
                    pass.failed |= age_ms < SETUP_LOOKED_FOR_MS;
                    continue;
                }
            };
            match settled {
                Ok(_) => pass.moved = true,
                Err(error) => {
                    tracing::warn!(?error, "an owed Yapp setup stays owed");
                    pass.failed = true;
                }
            }
        }
    }

    /// The instance of the Yapp `setup` was kept for, once this device holds it: the first one
    /// of its bundle this account created there since.
    async fn yapp_setup_instance(
        &self,
        account: AccountId,
        setup: &WebxdcOwedSetup,
    ) -> Result<Option<WebxdcInstanceId>, DesktopStateError> {
        if let WebxdcSetupPlace::AppRoom {
            room_id,
            channel_id,
            previous_pin,
        } = setup.place
        {
            let room = self
                .webxdc_app_room(
                    &super::encode_id(room_id.as_bytes()),
                    &super::encode_id(channel_id.as_bytes()),
                )
                .await?;
            let pinned = room.pin.is_some_and(|pin| {
                Some(pin.pin_operation_id) != previous_pin
                    && pin.bundle_hash == setup.bundle_hash
                    && pin.pinned_by == account
            });
            return Ok(room
                .instance
                .filter(|_| pinned)
                .map(|record| record.instance));
        }
        let records = hub_app::run_store_work(|| self.app.webxdc().instances(account))
            .map_err(super::map_webxdc_error)?;
        Ok(records
            .into_iter()
            .filter(|record| is_setup_of(record, setup))
            .min_by_key(|record| record.created_at_ms)
            .map(|record| record.instance))
    }
}

/// Whether `record` can be the Yapp `setup` was kept for: same place, same bundle, created by
/// this account since.
fn is_setup_of(record: &WebxdcInstance, setup: &WebxdcOwedSetup) -> bool {
    let same_place = match (&record.place, &setup.place) {
        (WebxdcPlace::Dm { peer, .. }, WebxdcSetupPlace::Dm { peer: wanted }) => peer == wanted,
        (
            WebxdcPlace::Channel {
                room_id,
                channel_id,
                ..
            },
            WebxdcSetupPlace::Channel {
                room_id: wanted_room,
                channel_id: wanted_channel,
            },
        ) => room_id == wanted_room && channel_id == wanted_channel,
        _ => false,
    };
    same_place
        && record.created_by == record.account
        && record.bundle_hash == setup.bundle_hash
        && record.created_at_ms >= setup.created_at_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pace_is_a_burst_then_one_each_spacing() {
        let start = Instant::now();
        let mut pace = AuthorPace::new(start);
        for _ in 0..AUTHOR_BURST {
            assert_eq!(pace.wait(start), Duration::ZERO);
            pace.take();
        }
        assert_eq!(pace.wait(start), AUTHOR_SPACING);
        let half = start + AUTHOR_SPACING / 2;
        assert_eq!(pace.wait(half), AUTHOR_SPACING / 2);
        assert_eq!(pace.wait(start + AUTHOR_SPACING), Duration::ZERO);
        pace.take();
        assert_eq!(pace.wait(start + AUTHOR_SPACING), AUTHOR_SPACING);
        assert!(!pace.is_idle(start + AUTHOR_SPACING));
        assert!(pace.is_idle(start + AUTHOR_SPACING * (AUTHOR_BURST + 1)));
    }

    struct Room {
        state: DesktopState,
        _directory: tempfile::TempDir,
        space: String,
        channel: String,
    }

    async fn room() -> Room {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        let space = serde_json::to_value(
            state
                .scoped_create_space("Outgoing Space".to_owned())
                .await
                .unwrap(),
        )
        .unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let channel = serde_json::to_value(
            state
                .scoped_create_channel(
                    space.clone(),
                    "general".to_owned(),
                    crate::state::ScopedChannelAccessChoice::Open,
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        Room {
            state,
            _directory: directory,
            space,
            channel,
        }
    }

    const BUNDLE: &[u8] = b"PK a Yapp with a setup form";

    async fn publish(room: &Room) -> WebxdcInstance {
        let hash = hub_core::webxdc::app_bundle_hash(BUNDLE);
        let sent = room
            .state
            .scoped_send_app(
                &room.space,
                &room.channel,
                "form.xdc".to_owned(),
                BUNDLE.to_vec(),
                Some(("Form".to_owned(), None, hash)),
            )
            .await
            .unwrap();
        let operation = serde_json::to_value(sent).unwrap()["operationId"]
            .as_str()
            .unwrap()
            .to_owned();
        room.state
            .webxdc_channel_instance(&room.space, &room.channel, &operation)
            .await
            .unwrap()
            .expect("the message starts a Yapp")
    }

    async fn payloads(state: &DesktopState, record: &WebxdcInstance) -> Vec<String> {
        let key = state.webxdc_device_key().await.unwrap();
        state
            .webxdc_updates_after(record.account, &record.instance_hex(), &key, 0, 100)
            .unwrap()
            .into_iter()
            .map(|update| String::from_utf8(update.payload).unwrap())
            .collect()
    }

    /// Updates a page was told are accepted go out in order at the pace, with no page open, and
    /// each once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn accepted_updates_go_out_in_order_at_the_pace() {
        let room = room().await;
        let record = publish(&room).await;
        let state = &room.state;
        let key = Arc::new(state.webxdc_device_key().await.unwrap());
        let count = AUTHOR_BURST + 2;
        for n in 0..count {
            assert!(state.yapp_accept_update(
                record.account,
                record.instance,
                &key,
                WebxdcAcceptedUpdate {
                    payload: format!(r#"{{"n":{n}}}"#),
                    summary: String::new(),
                    checkpoint: false,
                },
            ));
        }
        let expected = |count: u32| {
            (0..count)
                .map(|n| format!(r#"{{"n":{n}}}"#))
                .collect::<Vec<_>>()
        };
        // One of the burst is spent and nothing refills for an hour, however slow this machine is.
        state.yapp_outgoing.pass.lock().await.insert(
            record.instance,
            AuthorPace {
                used: 1,
                since: Instant::now() + Duration::from_secs(60 * 60),
            },
        );
        let pass = state.yapp_outgoing_pass().await;
        assert!(pass.moved && !pass.failed);
        assert!(pass.paced.is_some(), "the rest waits for the pace");
        assert_eq!(payloads(state, &record).await, expected(AUTHOR_BURST - 1));
        // The pace has passed.
        state.yapp_outgoing.pass.lock().await.clear();
        let pass = state.yapp_outgoing_pass().await;
        assert!(pass.moved && !pass.failed && pass.paced.is_none());
        assert_eq!(payloads(state, &record).await, expected(count));
        let pass = state.yapp_outgoing_pass().await;
        assert!(!pass.moved && !pass.failed);
    }

    /// A try that published an update and ended before the update was forgotten publishes
    /// nothing again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_update_published_before_a_crash_is_not_published_again() {
        let room = room().await;
        let record = publish(&room).await;
        let state = &room.state;
        let key = state.webxdc_device_key().await.unwrap();
        let webxdc = state.app.store().webxdc_state();
        let update = WebxdcAcceptedUpdate {
            payload: r#"{"once":true}"#.to_owned(),
            summary: String::new(),
            checkpoint: false,
        };
        webxdc
            .put_accepted_updates(
                &key,
                record.account,
                &record.instance,
                std::slice::from_ref(&update),
            )
            .unwrap();
        let waiting = webxdc
            .next_accepted_update(&key, record.account, &record.instance)
            .unwrap()
            .unwrap();
        // The crash: the update is out, and its row with the noted sequence is back.
        state
            .webxdc_send_update(
                record.instance_hex(),
                &key,
                update.payload.clone(),
                String::new(),
                false,
            )
            .await
            .unwrap();
        let landed = WebxdcWaitingUpdate {
            lane_sequence: Some(1),
            ..waiting
        };
        assert!(
            state
                .webxdc_author(
                    &record,
                    &key,
                    super::super::webxdc::Authoring::Accepted(&landed)
                )
                .await
                .is_ok()
        );
        assert_eq!(payloads(state, &record).await, [update.payload]);
        assert!(!webxdc.outgoing_waits(record.account).unwrap());
    }

    /// The command ended right after the Yapp was published: a later pass finds the Yapp, marks
    /// it as hosted here and sends its setup values, once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_owed_setup_goes_out_after_a_restart_once() {
        let room = room().await;
        let (room_id, channel_id) =
            crate::state::webxdc::parse_setup_channel(&room.space, &room.channel).unwrap();
        let state = &room.state;
        let setup = state
            .webxdc_owe_setup(
                WebxdcSetupPlace::Channel {
                    room_id,
                    channel_id,
                },
                hub_core::webxdc::app_bundle_hash(BUNDLE),
                Some(r#"{"setup":1}"#.to_owned()),
            )
            .await
            .unwrap();
        // Not published yet: nothing goes out and the setup stays owed.
        let pass = state.yapp_outgoing_pass().await;
        assert!(!pass.moved && pass.failed);
        let record = publish(&room).await;
        assert!(state.yapp_outgoing_pass().await.moved);
        assert!(state.webxdc_is_host(&record));
        assert_eq!(payloads(state, &record).await, [r#"{"setup":1}"#]);
        // The command that published it comes back late.
        state
            .webxdc_setup_published(&setup, Some(&record.instance))
            .await;
        assert_eq!(payloads(state, &record).await, [r#"{"setup":1}"#]);
    }

    /// A pin that did not change keeps an app room's setup owed; the new pin settles it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_app_rooms_setup_waits_for_its_own_pin() {
        let room = room().await;
        let state = &room.state;
        let channel = state
            .scoped_create_app_channel(
                room.space.clone(),
                "app room".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap()
            .channel_id;
        let (room_id, channel_id) =
            crate::state::webxdc::parse_setup_channel(&room.space, &channel).unwrap();
        let pin = || async {
            state
                .webxdc_set_channel_app(crate::state::webxdc::ChannelAppChange {
                    room_id: &room.space,
                    channel_id: &channel,
                    file_name: "form.xdc".to_owned(),
                    bundle: BUNDLE.to_vec(),
                    name: "Form".to_owned(),
                    icon_hash: None,
                    reset_state: false,
                })
                .await
                .unwrap();
        };
        pin().await;
        state
            .webxdc_owe_setup(
                WebxdcSetupPlace::AppRoom {
                    room_id,
                    channel_id,
                    previous_pin: state.webxdc_pin_operation(room_id, channel_id).unwrap(),
                },
                hub_core::webxdc::app_bundle_hash(BUNDLE),
                Some(r#"{"setup":2}"#.to_owned()),
            )
            .await
            .unwrap();
        assert!(!state.yapp_outgoing_pass().await.moved);
        pin().await;
        assert!(state.yapp_outgoing_pass().await.moved);
        let record = state
            .webxdc_app_room(&room.space, &channel)
            .await
            .unwrap()
            .instance
            .unwrap();
        assert_eq!(payloads(state, &record).await, [r#"{"setup":2}"#]);
    }
}

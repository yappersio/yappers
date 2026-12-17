//! Executes one Space wake plan from a running push network: write the WAKE
//! decisions into the account grant ledger so the existing Auth replay
//! publishes them, seal and send each registration over the Space session,
//! then store the next state. Only acknowledged registrations advance their
//! record; a failed one is retried by the next pass.

use super::*;
use crate::HubApp;
use crate::push_registration::PushNetwork;
use crate::scoped_room::ScopedRoomSessionClient;
use hub_crypto::OsEntropy;
use hub_store::mailbox::MailboxError;
use hub_store::mailbox::control::SpaceWakeGrantRequest;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use tokio::time::{Instant, Interval, MissedTickBehavior};

const MEMBER_RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// How far above the sent revision one stale answer may move a member device;
/// a waker cannot push the room's revision to the registry's ceiling.
const MAX_STALE_REVISION_JUMP: u32 = 64;

/// The revision to retry a stale registration at: above what was sent, what
/// this waker row held and the waker's answer, but never more than
/// [`MAX_STALE_REVISION_JUMP`] above the sent one. `None` when the answer
/// cannot be a newer revision of what was sent.
fn stale_revision(sent: u32, current: u32, held: u32) -> Option<u32> {
    if current <= sent {
        return None;
    }
    let current = current.min(sent.saturating_add(MAX_STALE_REVISION_JUMP));
    sent.max(held).max(current).checked_add(1)
}

/// The revision a STORED answer confirms, only when it names exactly the
/// revision that was sent.
fn stored_revision(sent: u32, ack: &crate::scoped_room::SpaceWakeAck) -> Option<u32> {
    match ack {
        crate::scoped_room::SpaceWakeAck::Stored { revision } if *revision == sent => {
            Some(*revision)
        }
        _ => None,
    }
}

/// Every way one member-side Space wake pass can end without storing its plan.
#[derive(Debug, thiserror::Error)]
pub enum SpaceWakeRunError {
    #[error("space wake is waiting for validated policy, membership, wakers or routes")]
    NotReady,
    #[error("space wake could not record its grants in the account ledger")]
    Grants,
    #[error(transparent)]
    Store(#[from] hub_store::SpaceWakeStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
}

/// Records a waker's stored acknowledgement in the next member record. A stored clear means
/// the waker holds no registration any more, so its row must leave the record; any other
/// stored registration records the revision the waker now holds.
pub(super) fn record_stored_registration(
    next: &mut SpaceWakeMemberRecord,
    endpoint: IrohEndpointId,
    waker_account: AccountId,
    waker_device: DeviceId,
    encryption_key: hub_core::wire::X25519PublicKey,
    registration: &SpaceWakeRegistration,
    revision: u32,
) {
    let record = SpaceWakeRegistrationRecord {
        endpoint: endpoint.into_bytes(),
        account: waker_account,
        device: waker_device.into_bytes(),
        encryption_key: encryption_key.as_bytes().to_owned(),
        revision,
        issued_at_ms: registration.issued_at_ms,
    };
    next.revision = next.revision.max(revision);
    if registration.is_clear() {
        // The waker stored the clear: nothing is left to clear again, so the row that drives
        // the member cleanup (and the next clear) must not come back.
        next.registrations
            .retain(|row| row.endpoint != endpoint.into_bytes());
        return;
    }
    upsert_registration(&mut next.registrations, record);
}

impl PushNetwork {
    /// Plans and applies one Space's member-side registration at `now_ms`.
    /// Called by the host's push task; the plan is pure and the wire effects
    /// are exactly the grant decisions and sealed registrations it names.
    pub(crate) async fn reconcile_space_wake(
        &self,
        sessions: &ScopedRoomSessionClient,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<bool, SpaceWakeRunError> {
        let rooms = self.app.scoped_rooms();
        let Some((device, account)) = rooms.space_wake_local() else {
            return Err(SpaceWakeRunError::NotReady);
        };
        if account != self.account_id {
            return Err(SpaceWakeRunError::NotReady);
        }
        let (membership, settings) = member_policy(
            rooms.space_wake_membership(room_id, account),
            rooms.space_wake_settings(account, room_id),
        )
        .ok_or(SpaceWakeRunError::NotReady)?;
        let state = self
            .app
            .store()
            .space_wake_member(account, room_id)?
            .unwrap_or_default();
        if state.wakers.is_empty()
            && state.registrations.is_empty()
            && (!membership || !settings.enabled)
        {
            // Nothing was ever registered here, so there is nothing to revoke.
            return Ok(false);
        }
        let Some(route) = self.app.store().space_wake_route(account)? else {
            return Err(SpaceWakeRunError::NotReady);
        };
        let (mailboxes, secret) = rooms
            .space_wake_mailboxes(account, &device)
            .filter(|(mailboxes, _)| !mailboxes.is_empty())
            .ok_or(SpaceWakeRunError::NotReady)?;
        let permit_new = membership && settings.enabled && settings.mutes_fit();
        let wakers = if permit_new {
            rooms
                .space_wake_wakers(room_id, device.device_id(), now_ms)
                .ok_or(SpaceWakeRunError::NotReady)?
        } else {
            Vec::new()
        };
        let mut state = state;
        if state.route == [0; 8] {
            state.route = route;
        }
        // A grant whose waker is offline stays unless its account lost the
        // mirror permission or membership. Presence cannot answer that, so it
        // is read from governance.
        let online: BTreeSet<_> = wakers.iter().map(|waker| waker.endpoint).collect();
        let mut lost_standing = Vec::new();
        for registration in state.registrations.iter().filter(|_| permit_new) {
            let endpoint = IrohEndpointId::from_bytes(registration.endpoint);
            if online.contains(&endpoint) {
                continue;
            }
            match rooms.space_wake_waker_permitted(room_id, registration.account) {
                Some(false) => lost_standing.push(endpoint),
                Some(true) => {}
                None => return Err(SpaceWakeRunError::NotReady),
            }
        }
        // The permanent grant id is keyed by the account's mailbox secret. The
        // planner only names wakers and mailboxes; this closure derives the id
        // the ledger will actually hold.
        let mut grant_ids = BTreeMap::new();
        for mailbox in &mailboxes {
            for waker in &wakers {
                let id = secret
                    .space_wake_grant_id(
                        mailbox.store,
                        mailbox.allocation,
                        room_id,
                        waker.endpoint,
                        device.device_id(),
                    )
                    .map_err(|_| SpaceWakeRunError::Grants)?;
                grant_ids.insert((mailbox.store, mailbox.allocation, waker.endpoint), id);
            }
        }
        let grant_id = |store: StoreId, allocation: AllocationId, endpoint: IrohEndpointId| {
            grant_ids.get(&(store, allocation, endpoint)).copied()
        };
        let plan = super::plan(
            &state,
            &SpaceWakeInput {
                room: room_id,
                membership,
                mailboxes: &mailboxes,
                settings,
                wakers: &wakers,
                lost_standing: &lost_standing,
                grant_id: &grant_id,
                now_ms,
            },
        );
        if plan.policy_pending {
            tracing::debug!(
                ?room_id,
                "Space wake policy pending because the current frame is full"
            );
        }
        if plan.actions.is_empty() {
            if plan.state != state {
                self.app
                    .store()
                    .set_space_wake_member(account, room_id, &plan.state)?;
            }
            return Ok(false);
        }
        let requests = grant_requests(&plan, &mailboxes)?;
        let mut next = plan.state.clone();
        let mut grants_changed = false;
        for request in requests {
            let prepared = self.app.store().mailbox().prepare_space_wake_grant(
                &device,
                account,
                &SpaceWakeGrantRequest {
                    store: request.store,
                    room: room_id,
                    waker: request.endpoint,
                    member_device: device.device_id(),
                    active: request.active,
                    wakes_per_hour: SPACE_WAKE_GRANT_WAKES_PER_HOUR,
                    not_after_ms: request.not_after_ms,
                    renew_before_ms: now_ms
                        .saturating_add(SPACE_WAKE_GRANT_LIFETIME_MS - SPACE_WAKE_REFRESH_MS),
                    revision: request.revision,
                },
            );
            match prepared {
                Ok(prepared) => {
                    grants_changed |= prepared.changed;
                    if let Some(row) = next.wakers.iter_mut().find(|row| {
                        row.endpoint == request.endpoint.into_bytes()
                            && row.allocation == request.allocation
                    }) {
                        row.revision = row.revision.max(prepared.revision);
                        row.active = request.active;
                        if request.active {
                            row.not_after_ms = prepared.not_after_ms;
                        }
                    }
                }
                // A revoked row whose grant was already rotated with the MRS
                // has nothing left to revoke under the current secret.
                Err(MailboxError::NotFound) if !request.active => {
                    if let Some(row) = next.wakers.iter_mut().find(|row| {
                        row.endpoint == request.endpoint.into_bytes()
                            && row.allocation == request.allocation
                    }) {
                        row.revision = row.revision.max(request.revision);
                        row.active = false;
                    }
                }
                Err(_) => return Err(SpaceWakeRunError::Grants),
            }
        }
        if grants_changed {
            // The ledger is written; the existing Auth digest replay publishes
            // the exact decisions to each store. Never send a grant directly.
            self.app.signal_mailbox_work(account);
            self.app
                .wake_mailbox_receive(account, crate::MailboxPollTrigger::ConfigurationChanged);
        }
        let mut failed = BTreeSet::new();
        for action in &plan.actions {
            let SpaceWakeAction::Register {
                endpoint,
                account: waker_account,
                device: waker_device,
                encryption_key,
                registration,
            } = action
            else {
                continue;
            };
            if !registration.is_clear() {
                let _ = sessions
                    .ensure_session_with_device(room_id, *waker_account, *waker_device)
                    .await;
            }
            let acked = self
                .send_registration(
                    sessions,
                    room_id,
                    *endpoint,
                    *waker_account,
                    *waker_device,
                    *encryption_key,
                    registration.clone(),
                    &device,
                    &mut next,
                )
                .await?;
            if !acked {
                failed.insert(endpoint.into_bytes());
            }
        }
        let retry = !failed.is_empty();
        for endpoint in failed {
            rearm_unacknowledged(&state, &mut next, endpoint);
        }
        let fully_cleared = !membership
            && next.level == 0
            && next.wakers.iter().all(|row| !row.active)
            && next.registrations.is_empty();
        if fully_cleared {
            // Every waker took its clear and no mailbox grant remains active,
            // so the local row no longer has a job. A later rejoin starts
            // fresh; a revoke still in the ledger continues its revision.
            self.app
                .store()
                .delete_space_wake_member(account, room_id)?;
        } else {
            self.app
                .store()
                .set_space_wake_member(account, room_id, &next)?;
        }
        Ok(retry)
    }

    /// Sends one registration and awaits the waker's ack, retrying once
    /// above a stale revision or after a refusal. A stored answer advances
    /// `next`'s record to the revision the waker holds.
    #[expect(
        clippy::too_many_arguments,
        reason = "The registration's address, policy and the state row it advances stay explicit."
    )]
    async fn send_registration(
        &self,
        sessions: &ScopedRoomSessionClient,
        room_id: RoomId,
        endpoint: hub_core::ids::IrohEndpointId,
        waker_account: AccountId,
        waker_device: DeviceId,
        encryption_key: hub_core::wire::X25519PublicKey,
        mut registration: hub_core::space_wake::SpaceWakeRegistration,
        device: &hub_crypto::DeviceKeyBundle,
        next: &mut SpaceWakeMemberRecord,
    ) -> Result<bool, SpaceWakeRunError> {
        for _ in 0..2 {
            if !registration.is_clear()
                && self
                    .app
                    .scoped_rooms()
                    .space_wake_membership(room_id, self.account_id)
                    != Some(true)
            {
                return Ok(false);
            }
            let sealed = hub_crypto::space_wake::seal_space_wake_registration(
                encryption_key,
                room_id,
                device.device_id(),
                waker_device,
                &registration,
                device,
                &mut OsEntropy,
            )?;
            let ack = sessions
                .send_space_wake(room_id, endpoint, registration.revision, sealed)
                .await;
            let Some(ack) = ack else {
                return Ok(false);
            };
            if let Some(revision) = stored_revision(registration.revision, &ack) {
                record_stored_registration(
                    next,
                    endpoint,
                    waker_account,
                    waker_device,
                    encryption_key,
                    &registration,
                    revision,
                );
                return Ok(true);
            }
            match ack {
                // An answer naming another revision is not an
                // acknowledgement of what was sent; retry above it.
                crate::scoped_room::SpaceWakeAck::Stored { .. }
                | crate::scoped_room::SpaceWakeAck::Refused => {}
                crate::scoped_room::SpaceWakeAck::Stale { current } => {
                    let held = next
                        .registrations
                        .iter()
                        .find(|row| row.endpoint == endpoint.into_bytes())
                        .map_or(0, |row| row.revision);
                    let Some(revision) = stale_revision(registration.revision, current, held)
                    else {
                        return Ok(false);
                    };
                    next.revision = next.revision.max(revision);
                    registration.revision = revision;
                    registration.issued_at_ms = crate::push_registration::transport::wall_ms();
                }
            }
        }
        Ok(false)
    }
}

fn member_policy(
    membership: Option<bool>,
    settings: Option<SpaceWakeSettings>,
) -> Option<(bool, SpaceWakeSettings)> {
    match (membership, settings) {
        (Some(false), _) => Some((false, SpaceWakeSettings::disabled())),
        (Some(true), Some(settings)) => Some((true, settings)),
        (None, Some(settings)) if !settings.enabled => Some((true, settings)),
        _ => None,
    }
}

pub(super) fn rearm_unacknowledged(
    previous: &SpaceWakeMemberRecord,
    next: &mut SpaceWakeMemberRecord,
    endpoint: [u8; 32],
) {
    if let Some(row) = previous
        .registrations
        .iter()
        .find(|row| row.endpoint == endpoint)
    {
        // The saved policy can be newer than the waker's ACKed row. Make
        // that row due on the next pass using the saved revision high-water.
        let mut row = *row;
        row.issued_at_ms = 0;
        upsert_registration(&mut next.registrations, row);
    } else {
        next.registrations.retain(|row| row.endpoint != endpoint);
    }
}

/// The member-side task: re-plans every Space this account holds when its wake
/// interests, membership or presence may have moved, and on a slow timer for
/// the seven-day renewal and 30-day expiry.
pub struct SpaceWakeMemberRuntime(tokio::task::JoinHandle<()>);

impl Drop for SpaceWakeMemberRuntime {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl SpaceWakeMemberRuntime {
    pub(crate) fn spawn(network: PushNetwork, sessions: ScopedRoomSessionClient) -> Self {
        Self(tokio::spawn(run(network, sessions)))
    }

    pub(crate) async fn shutdown(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

enum MemberInput {
    Sweep,
    Wakers,
    Retry,
}

/// Remote waker changes reconcile just their rooms. Other configuration inputs
/// and the slow renewal timer can change the full directory.
async fn wait_for_member_input(
    app: &HubApp,
    membership: &mut tokio::sync::watch::Receiver<u64>,
    membership_open: &mut bool,
    ticker: &mut Interval,
    retry: &mut Interval,
    has_pending: bool,
) -> MemberInput {
    tokio::select! {
        _ = app.sibling_wake.space_wake_changed.notified() => MemberInput::Sweep,
        _ = app.sibling_wake.member_policy_changed.notified() => MemberInput::Sweep,
        _ = app.sibling_wake.member_waker_changed.notified() => MemberInput::Wakers,
        changed = membership.changed(), if *membership_open => {
            *membership_open = changed.is_ok();
            MemberInput::Sweep
        }
        _ = ticker.tick() => MemberInput::Sweep,
        _ = retry.tick(), if has_pending => MemberInput::Retry,
    }
}

async fn run(network: PushNetwork, sessions: ScopedRoomSessionClient) {
    let mut membership = network.app.scoped_rooms().space_wake_membership_changes();
    let mut membership_open = true;
    let mut ticker = tokio::time::interval(Duration::from_secs(300));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut retry = tokio::time::interval_at(
        Instant::now() + MEMBER_RETRY_INTERVAL,
        MEMBER_RETRY_INTERVAL,
    );
    retry.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut pending = BTreeSet::new();
    loop {
        let input = wait_for_member_input(
            &network.app,
            &mut membership,
            &mut membership_open,
            &mut ticker,
            &mut retry,
            !pending.is_empty(),
        )
        .await;
        let mut rooms = network.app.sibling_wake.take_member_waker_rooms();
        if matches!(input, MemberInput::Sweep | MemberInput::Retry) {
            rooms.append(&mut pending);
        }
        if matches!(input, MemberInput::Sweep) {
            if let Ok(directory) = network.app.scoped_rooms().space_directory() {
                rooms.extend(directory.entries().iter().map(|entry| entry.room_id));
            }
            // A left Space can still owe clears after leaving the directory.
            if let Ok(saved) = network
                .app
                .store()
                .space_wake_member_rooms(network.account_id)
            {
                rooms.extend(saved);
            }
        }
        for room_id in rooms {
            let now_ms = super::super::transport::wall_ms();
            pending.remove(&room_id);
            match network
                .reconcile_space_wake(&sessions, room_id, now_ms)
                .await
            {
                Ok(false) => {}
                Ok(true) => {
                    pending.insert(room_id);
                }
                Err(error) => {
                    pending.insert(room_id);
                    tracing::debug!(?room_id, ?error, "space wake member pass did not finish");
                }
            }
        }
    }
}

/// The ledger decisions this plan asks the store to compose, grouped by the
/// store that holds them.
struct PlannedGrant {
    store: StoreId,
    allocation: AllocationId,
    endpoint: IrohEndpointId,
    active: bool,
    not_after_ms: u64,
    revision: u32,
}

fn grant_requests(
    plan: &SpaceWakePlan,
    mailboxes: &[SpaceWakeMailbox],
) -> Result<Vec<PlannedGrant>, SpaceWakeRunError> {
    let stores: BTreeMap<AllocationId, StoreId> = mailboxes
        .iter()
        .map(|mailbox| (mailbox.allocation, mailbox.store))
        .collect();
    let mut grants = Vec::new();
    for action in &plan.actions {
        if let SpaceWakeAction::Grant {
            allocation,
            endpoint,
            active,
            not_after_ms,
            revision,
        } = action
        {
            let Some(store) = stores.get(allocation) else {
                return Err(SpaceWakeRunError::Grants);
            };
            grants.push(PlannedGrant {
                store: *store,
                allocation: *allocation,
                endpoint: *endpoint,
                active: *active,
                not_after_ms: *not_after_ms,
                revision: *revision,
            });
        }
    }
    Ok(grants)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S7: a huge `current` moves the retry only [`MAX_STALE_REVISION_JUMP`]
    /// above what was sent, never to the registry's ceiling.
    #[test]
    fn a_stale_answer_is_bounded_and_a_non_newer_one_is_refused() {
        assert_eq!(stale_revision(5, u32::MAX, 0), Some(5 + 64 + 1));
        assert_eq!(stale_revision(5, 6, 0), Some(7));
        assert_eq!(stale_revision(5, 7, 9), Some(10));
        assert_eq!(stale_revision(5, 5, 0), None);
        assert_eq!(stale_revision(u32::MAX, u32::MAX, 0), None);
    }

    /// S6: only a STORED answer at the sent revision counts as delivered.
    #[test]
    fn a_stored_answer_must_name_the_revision_that_was_sent() {
        use crate::scoped_room::SpaceWakeAck;
        assert_eq!(
            stored_revision(7, &SpaceWakeAck::Stored { revision: 7 }),
            Some(7)
        );
        assert_eq!(
            stored_revision(7, &SpaceWakeAck::Stored { revision: 8 }),
            None
        );
        assert_eq!(
            stored_revision(7, &SpaceWakeAck::Stale { current: 8 }),
            None
        );
        assert_eq!(stored_revision(7, &SpaceWakeAck::Refused), None);
    }

    /// H5: the member runtime waits on its own change signal, so one admitted sibling message
    /// cannot be consumed by it and lost for the sibling-wake runtime.
    #[tokio::test(start_paused = true)]
    async fn a_sibling_admission_does_not_consume_the_member_runtime_wake() {
        let directory = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        let mut membership = app.scoped_rooms().space_wake_membership_changes();
        let mut membership_open = true;
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(300));
        ticker.tick().await;
        let mut retry = tokio::time::interval(MEMBER_RETRY_INTERVAL);
        let wait = wait_for_member_input(
            &app,
            &mut membership,
            &mut membership_open,
            &mut ticker,
            &mut retry,
            false,
        );
        tokio::pin!(wait);
        app.sibling_wake.changed.notify_one();
        tokio::select! {
            _ = &mut wait => panic!("a sibling admission woke the Space-wake member runtime"),
            () = tokio::task::yield_now() => {}
        }
        app.sibling_wake.space_wake_changed.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(1), &mut wait)
            .await
            .expect("a Space-wake change wakes the member runtime");
    }

    #[test]
    fn registration_003_unknown_membership_or_policy_cannot_grant_or_revoke() {
        let mut on = SpaceWakeSettings::disabled();
        on.enabled = true;
        let off = SpaceWakeSettings::disabled();
        assert!(member_policy(None, Some(on.clone())).is_none());
        assert!(member_policy(Some(true), None).is_none());
        assert!(member_policy(None, None).is_none());
        assert_eq!(
            member_policy(Some(true), Some(on.clone())),
            Some((true, on))
        );
        assert_eq!(
            member_policy(None, Some(off.clone())),
            Some((true, off.clone()))
        );
        assert_eq!(member_policy(Some(false), None), Some((false, off)));
    }

    #[tokio::test(start_paused = true)]
    async fn registration_003_remote_changes_coalesce_and_pending_pass_retries_within_a_minute() {
        let directory = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let mut membership = app.scoped_rooms().space_wake_membership_changes();
        let mut membership_open = true;
        let mut ticker = tokio::time::interval(Duration::from_secs(300));
        ticker.tick().await;
        let began = Instant::now();
        let mut retry =
            tokio::time::interval_at(began + MEMBER_RETRY_INTERVAL, MEMBER_RETRY_INTERVAL);
        let room = RoomId::from_bytes([17; 32]);
        app.sibling_wake.member_waker_changed(room);
        app.sibling_wake.member_waker_changed(room);
        assert!(matches!(
            wait_for_member_input(
                &app,
                &mut membership,
                &mut membership_open,
                &mut ticker,
                &mut retry,
                true,
            )
            .await,
            MemberInput::Wakers
        ));
        assert_eq!(
            app.sibling_wake.take_member_waker_rooms(),
            BTreeSet::from([room])
        );
        assert!(matches!(
            wait_for_member_input(
                &app,
                &mut membership,
                &mut membership_open,
                &mut ticker,
                &mut retry,
                true,
            )
            .await,
            MemberInput::Retry
        ));
        assert!(began.elapsed() < Duration::from_secs(60));
    }
}

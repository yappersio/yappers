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
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    time::Duration,
};
use tokio::time::{Instant, Interval, MissedTickBehavior};

const MEMBER_RETRY_INTERVAL: Duration = Duration::from_secs(5);
const DIAL_WAIT: Duration = Duration::from_secs(6);

/// How far above the sent revision one stale answer may move a member device;
/// a waker cannot push the room's revision to the registry's ceiling.
const MAX_STALE_REVISION_JUMP: u32 = 64;

/// The revision to retry a stale registration at: above what was sent, what
/// this waker row held and the waker's answer, but never more than
/// [`MAX_STALE_REVISION_JUMP`] above the sent one. `None` when the answer
/// cannot be a newer revision of what was sent.
fn stale_revision(sent: u32, current: u32, held: u32) -> Option<u32> {
    if current < sent {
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

pub(crate) trait MemberSessions {
    async fn dial(&self, room: RoomId, account: AccountId, device: DeviceId);
    async fn send(
        &self,
        room: RoomId,
        endpoint: IrohEndpointId,
        revision: u32,
        sealed: hub_core::space_wake::SealedSpaceWakeRegistration,
    ) -> Option<crate::scoped_room::SpaceWakeAck>;
}

impl MemberSessions for ScopedRoomSessionClient {
    async fn dial(&self, room: RoomId, account: AccountId, device: DeviceId) {
        self.ensure_session_with_device(room, account, device).await;
    }
    async fn send(
        &self,
        room: RoomId,
        endpoint: IrohEndpointId,
        revision: u32,
        sealed: hub_core::space_wake::SealedSpaceWakeRegistration,
    ) -> Option<crate::scoped_room::SpaceWakeAck> {
        self.send_space_wake(room, endpoint, revision, sealed).await
    }
}

pub(crate) struct WakeMember<'a> {
    pub(crate) app: &'a std::sync::Arc<HubApp>,
    pub(crate) account_id: AccountId,
}

impl WakeMember<'_> {
    /// Plans and applies one Space's member-side registration at `now_ms`.
    /// Called by the host's push task; the plan is pure and the wire effects
    /// are exactly the grant decisions and sealed registrations it names.
    pub(crate) async fn reconcile_space_wake(
        &self,
        sessions: &impl MemberSessions,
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
        let selected_policy = member_policy(
            rooms.space_wake_member_membership(room_id, account),
            rooms.space_wake_settings(account, room_id),
        );
        let mut state = self
            .app
            .store()
            .space_wake_member(account, room_id)?
            .unwrap_or_default();
        let mut lost_standing = Vec::new();
        let mut observed_absences = Vec::new();
        let mut unknown = Vec::new();
        for registration in &state.registrations {
            let endpoint = IrohEndpointId::from_bytes(registration.endpoint);
            match rooms.space_wake_saved_waker_permitted(room_id, registration) {
                Some(false) => lost_standing.push(endpoint),
                Some(true) if rooms.space_wake_observed_absence(room_id, registration, now_ms) => {
                    observed_absences.push(endpoint);
                }
                Some(true) => {}
                None => unknown.push(endpoint),
            }
        }
        let policy_known = selected_policy.is_some();
        let (membership, settings) = match selected_policy {
            Some(policy) => policy,
            None if !lost_standing.is_empty() => {
                // A proven waker removal is independent of local policy and
                // presence. Preserve other saved subscriptions.
                let mut preserve = SpaceWakeSettings::disabled();
                preserve.enabled = true;
                (true, preserve)
            }
            None => return Err(SpaceWakeRunError::NotReady),
        };
        if state.wakers.is_empty()
            && state.registrations.is_empty()
            && (!membership || !settings.enabled)
        {
            return Ok(false);
        }
        let route = self
            .app
            .store()
            .space_wake_route(account)?
            .ok_or(SpaceWakeRunError::NotReady)?;
        let (mailboxes, secret) = rooms
            .space_wake_mailboxes(account, &device)
            .filter(|(mailboxes, _)| !mailboxes.is_empty())
            .ok_or(SpaceWakeRunError::NotReady)?;
        let (mut wakers, candidates_complete) =
            if policy_known && membership && settings.enabled && settings.mutes_fit() {
                rooms
                    .space_wake_candidates(room_id, device.device_id(), now_ms)
                    .unwrap_or_default()
            } else {
                (Vec::new(), false)
            };
        // A failed lookup for B must not prevent a verified refresh of A.
        // Until the inputs are complete, reserve saved active grants and
        // perform only cleanup supported by a positive loss of standing.
        wakers.retain(|waker| !unknown.contains(&waker.endpoint));
        let mut protected = Vec::new();
        if !policy_known || !candidates_complete || !unknown.is_empty() {
            observed_absences.clear();
            for row in &state.registrations {
                let endpoint = IrohEndpointId::from_bytes(row.endpoint);
                if !lost_standing.contains(&endpoint)
                    && (!policy_known
                        || state
                            .wakers
                            .iter()
                            .any(|grant| grant.endpoint == row.endpoint && grant.active))
                {
                    protected.push(endpoint);
                }
            }
        }
        if state.route == [0; 8] {
            state.route = route;
        }
        let grant_id = |store, allocation, endpoint| {
            secret
                .space_wake_grant_id(store, allocation, room_id, endpoint, device.device_id())
                .ok()
        };
        let plan = super::plan_with_protection(
            &state,
            &SpaceWakeInput {
                room: room_id,
                membership,
                mailboxes: &mailboxes,
                settings: settings.clone(),
                wakers: &wakers,
                lost_standing: &lost_standing,
                observed_absences: &observed_absences,
                grant_id: &grant_id,
                now_ms,
            },
            &protected,
        );
        if plan.policy_pending {
            tracing::debug!(
                ?room_id,
                "Space wake policy pending because the current frame is full"
            );
        }
        let requests = grant_requests(&plan, &mailboxes)?;
        let mut next = plan.state.clone();
        let apply = |request: &PlannedGrant, next: &mut SpaceWakeMemberRecord| {
            self.apply_space_wake_grant(&device, account, room_id, now_ms, request, next)
        };
        for request in requests.iter().filter(|request| !request.active) {
            apply(request, &mut next)?;
        }
        // A registration ACK predates the fix to the slot derivation. Its
        // grant id and expiry can still match, so waiting for a new frame
        // would leave this phone unreachable for up to a week.
        for target in &wakers {
            if plan.actions.iter().any(|action| {
                matches!(action,
                SpaceWakeAction::Register { endpoint, .. } if *endpoint == target.endpoint)
            }) {
                continue;
            }
            for mailbox in &mailboxes {
                let Some(row) = next.wakers.iter().find(|row| {
                    row.active
                        && row.endpoint == target.endpoint.into_bytes()
                        && row.allocation == mailbox.allocation
                }) else {
                    continue;
                };
                let held = self
                    .app
                    .store()
                    .mailbox()
                    .own_grant_decision(
                        account,
                        mailbox.store,
                        hub_core::mailbox::grants::GrantKind::WAKE,
                        row.grant_id,
                    )
                    .map_err(|_| SpaceWakeRunError::Grants)?;
                let Some(held) = held else { continue };
                let update = held.decode().map_err(|_| SpaceWakeRunError::Grants)?;
                let grant: hub_core::mailbox::grants::WakeGrant =
                    hub_core::codec::decode_canonical_body(update.payload.as_slice())
                        .map_err(|_| SpaceWakeRunError::Grants)?;
                if grant.slot != mailbox.slot
                    && grant.state == hub_core::mailbox::grants::GrantState::ACTIVE
                    && self.space_wake_plan_current(room_id, &device, &settings, target)
                {
                    apply(
                        &PlannedGrant {
                            store: mailbox.store,
                            allocation: mailbox.allocation,
                            endpoint: target.endpoint,
                            active: true,
                            not_after_ms: row.not_after_ms,
                            revision: row.revision,
                        },
                        &mut next,
                    )?;
                }
            }
        }

        // Save the attempted revision and the recipient before awaiting a dial
        // or sending any frame. A crash or lost ACK leaves a store-valid retry.
        for action in &plan.actions {
            if let SpaceWakeAction::Register { endpoint, .. } = action {
                rearm_unacknowledged(&state, &mut next, endpoint.into_bytes());
            }
        }
        if next != state {
            self.app
                .store()
                .set_space_wake_member(account, room_id, &next)?;
        }
        let mut retry = !unknown.is_empty() && membership && settings.enabled;
        let mut confirmed = true;
        // Replacements should not wait on a displaced peer's dial or its
        // refusal. All corresponding revocations were already committed.
        let registrations = |clear| {
            plan.actions.iter().filter(move |action| {
                matches!(action, SpaceWakeAction::Register { registration, .. } if registration.is_clear() == clear)
            })
        };
        for action in registrations(false).chain(registrations(true)) {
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
            let mut registration = registration.clone();
            let active = !registration.is_clear();
            let target = wakers.iter().find(|waker| waker.endpoint == *endpoint);
            let current = || {
                target.is_some_and(|waker| {
                    self.space_wake_plan_current(room_id, &device, &settings, waker)
                })
            };
            let mut current_after_dial = true;
            let mut changed = Vec::new();
            if active {
                current_after_dial = current()
                    && wake_target_after_dial(
                        sessions.dial(room_id, *waker_account, *waker_device),
                        current,
                    )
                    .await;
            } else if membership {
                // A displaced waker can still accept a clear over a new session.
                // Former members use the sessions they still hold.
                let _ = tokio::time::timeout(
                    DIAL_WAIT,
                    sessions.dial(room_id, *waker_account, *waker_device),
                )
                .await;
            }
            if active && current_after_dial {
                // Re-read the ledger on retry even if the planned row was
                // saved before the previous prepare ran.
                for mailbox in &mailboxes {
                    if !current() {
                        current_after_dial = false;
                        break;
                    }
                    let Some(row) = next.wakers.iter().find(|row| {
                        row.endpoint == endpoint.into_bytes()
                            && row.allocation == mailbox.allocation
                    }) else {
                        continue;
                    };
                    if apply(
                        &PlannedGrant {
                            store: mailbox.store,
                            allocation: mailbox.allocation,
                            endpoint: *endpoint,
                            active: true,
                            not_after_ms: row.not_after_ms,
                            revision: row.revision,
                        },
                        &mut next,
                    )? {
                        changed.push(mailbox.allocation);
                    }
                }
                if let Some(expiry) = next
                    .wakers
                    .iter()
                    .filter(|row| row.endpoint == endpoint.into_bytes() && row.active)
                    .map(|row| row.not_after_ms)
                    .min()
                {
                    registration.not_after_ms = registration.not_after_ms.min(expiry);
                }
            }
            let answer = if !active || current_after_dial {
                self.send_registration(
                    sessions,
                    room_id,
                    *endpoint,
                    *waker_account,
                    *waker_device,
                    *encryption_key,
                    registration,
                    &device,
                    &mut next,
                    current,
                )
                .await
            } else {
                Ok(false)
            };
            if active && (!current_after_dial || !current()) {
                // An expired presence lease or failed read stops a send. It
                // says nothing about the authority of an earlier grant.
                let revoked = rooms.space_wake_member_membership(room_id, account) == Some(false)
                    || rooms
                        .space_wake_settings(account, room_id)
                        .is_some_and(|policy| !policy.enabled || !policy.mutes_fit())
                    || next
                        .registrations
                        .iter()
                        .find(|row| row.endpoint == endpoint.into_bytes())
                        .is_some_and(|row| {
                            rooms.space_wake_saved_waker_permitted(room_id, row) == Some(false)
                        });
                for mailbox in &mailboxes {
                    let prior = state.wakers.iter().find(|row| {
                        row.endpoint == endpoint.into_bytes()
                            && row.allocation == mailbox.allocation
                    });
                    let prepared = changed.contains(&mailbox.allocation);
                    if !revoked && !prepared {
                        // The dial lapsed before a write. Do not persist the
                        // planner's speculative extension of a grant lifetime.
                        if let Some(prior) = prior {
                            upsert_waker(&mut next.wakers, prior.clone());
                        } else {
                            next.wakers.retain(|row| {
                                row.endpoint != endpoint.into_bytes()
                                    || row.allocation != mailbox.allocation
                            });
                        }
                        continue;
                    }
                    if !revoked && prior.is_some_and(|grant| grant.active) {
                        continue;
                    }
                    let Some(row) = next.wakers.iter().find(|row| {
                        row.active
                            && row.endpoint == endpoint.into_bytes()
                            && row.allocation == mailbox.allocation
                    }) else {
                        continue;
                    };
                    apply(
                        &PlannedGrant {
                            store: mailbox.store,
                            allocation: mailbox.allocation,
                            endpoint: *endpoint,
                            active: false,
                            not_after_ms: row.not_after_ms,
                            revision: row.revision.saturating_add(1),
                        },
                        &mut next,
                    )?;
                }
                retry = true;
                confirmed = false;
            }
            self.app
                .store()
                .set_space_wake_member(account, room_id, &next)?;
            let stored = answer?;
            retry |= !stored;
            confirmed &= !active || stored;
        }
        if confirmed && next.level != plan.state.level {
            next.level = plan.state.level;
            self.app
                .store()
                .set_space_wake_member(account, room_id, &next)?;
        }
        if !membership
            && next.level == 0
            && next.wakers.iter().all(|row| !row.active)
            && next.registrations.is_empty()
            && !state.registrations.is_empty()
        {
            self.app
                .store()
                .delete_space_wake_member(account, room_id)?;
        }
        Ok(retry)
    }

    fn space_wake_plan_current(
        &self,
        room: RoomId,
        device: &hub_crypto::DeviceKeyBundle,
        settings: &SpaceWakeSettings,
        waker: &SpaceWakeWaker,
    ) -> bool {
        let rooms = self.app.scoped_rooms();
        self.app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| identity.account_id() == self.account_id)
            && rooms.space_wake_local().is_some_and(|(live, account)| {
                account == self.account_id
                    && live.device_id() == device.device_id()
                    && live.generation() == device.generation()
            })
            && rooms.space_wake_member_membership(room, self.account_id) == Some(true)
            && rooms.space_wake_settings(self.account_id, room).as_ref() == Some(settings)
            && rooms.space_wake_current_waker(room, *waker, super::super::transport::wall_ms())
    }

    fn apply_space_wake_grant(
        &self,
        device: &hub_crypto::DeviceKeyBundle,
        account: AccountId,
        room: RoomId,
        now_ms: u64,
        request: &PlannedGrant,
        next: &mut SpaceWakeMemberRecord,
    ) -> Result<bool, SpaceWakeRunError> {
        let prepared = self.app.store().mailbox().prepare_space_wake_grant(
            device,
            account,
            &SpaceWakeGrantRequest {
                store: request.store,
                room,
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
        let prepared = match prepared {
            Ok(prepared) => Some(prepared),
            Err(MailboxError::NotFound) if !request.active => None,
            Err(_) => return Err(SpaceWakeRunError::Grants),
        };
        if let Some(row) = next.wakers.iter_mut().find(|row| {
            row.endpoint == request.endpoint.into_bytes() && row.allocation == request.allocation
        }) {
            row.revision = row.revision.max(
                prepared
                    .as_ref()
                    .map_or(request.revision, |grant| grant.revision),
            );
            row.active = request.active;
            if let Some(grant) = prepared.as_ref().filter(|_| request.active) {
                row.not_after_ms = grant.not_after_ms;
            }
        }
        let changed = prepared.is_some_and(|grant| grant.changed);
        if changed {
            self.app.signal_mailbox_work(account);
            self.app
                .wake_mailbox_receive(account, crate::MailboxPollTrigger::ConfigurationChanged);
        }
        Ok(changed)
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
        sessions: &impl MemberSessions,
        room_id: RoomId,
        endpoint: hub_core::ids::IrohEndpointId,
        waker_account: AccountId,
        waker_device: DeviceId,
        encryption_key: hub_core::wire::X25519PublicKey,
        mut registration: hub_core::space_wake::SpaceWakeRegistration,
        device: &hub_crypto::DeviceKeyBundle,
        next: &mut SpaceWakeMemberRecord,
        current: impl Fn() -> bool,
    ) -> Result<bool, SpaceWakeRunError> {
        for _ in 0..2 {
            if !registration.is_clear() && !current() {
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
            let ack = tokio::time::timeout(
                DIAL_WAIT,
                sessions.send(room_id, endpoint, registration.revision, sealed),
            )
            .await
            .ok()
            .flatten();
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
                crate::scoped_room::SpaceWakeAck::Stale { current: remote } => {
                    let held = next
                        .registrations
                        .iter()
                        .find(|row| row.endpoint == endpoint.into_bytes())
                        .map_or(0, |row| row.revision);
                    let Some(revision) =
                        stale_revision(registration.revision, remote, held.max(next.revision))
                    else {
                        return Ok(false);
                    };
                    next.revision = next.revision.max(revision);
                    self.app
                        .store()
                        .set_space_wake_member(self.account_id, room_id, next)?;
                    registration.revision = revision;
                    registration.issued_at_ms = crate::push_registration::transport::wall_ms();
                }
            }
        }
        Ok(false)
    }
}

async fn wake_target_after_dial(
    dial: impl std::future::Future,
    current: impl FnOnce() -> bool,
) -> bool {
    let _ = tokio::time::timeout(DIAL_WAIT, dial).await;
    current()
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
    let held = previous
        .registrations
        .iter()
        .find(|row| row.endpoint == endpoint);
    if let Some(row) = next
        .registrations
        .iter_mut()
        .find(|row| row.endpoint == endpoint)
    {
        // The policy has not been confirmed yet. Use v1's existing unset
        // level and revision high-water, preserving the last ACK verbatim.
        next.level = 0;
        if let Some(held) = held {
            *row = *held;
        }
    } else if let Some(held) = held
        && next.registrations.len() < SPACE_WAKE_MAX_REGISTRATIONS
    {
        // Revocation is durable before this save. Keep an unanswered clear
        // for another attempt only while an active registration needs no slot.
        next.registrations.push(*held);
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
    let app = std::sync::Arc::clone(&network.app);
    run_member_loop(&app, network.account_id, move |room| {
        let network = network.clone();
        let sessions = sessions.clone();
        async move {
            WakeMember {
                app: &network.app,
                account_id: network.account_id,
            }
            .reconcile_space_wake(&sessions, room, super::super::transport::wall_ms())
            .await
        }
    })
    .await;
}

async fn run_member_loop<Fut>(
    app: &std::sync::Arc<HubApp>,
    account_id: AccountId,
    mut reconcile: impl FnMut(RoomId) -> Fut,
) where
    Fut: std::future::Future<Output = Result<bool, SpaceWakeRunError>> + Send + 'static,
{
    let mut membership = app.scoped_rooms().space_wake_membership_changes();
    let mut membership_open = true;
    let mut ticker = tokio::time::interval(Duration::from_secs(300));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut retry = tokio::time::interval_at(
        Instant::now() + MEMBER_RETRY_INTERVAL,
        MEMBER_RETRY_INTERVAL,
    );
    retry.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut queue = MemberQueue::default();
    let mut jobs = tokio::task::JoinSet::new();
    let mut running = std::collections::HashMap::new();
    loop {
        while jobs.len() < 4 {
            let Some(room) = queue.pop() else { break };
            let pass = reconcile(room);
            let task = jobs.spawn(pass);
            running.insert(task.id(), room);
        }
        let input = tokio::select! {
            Some(completed) = jobs.join_next_with_id(), if !jobs.is_empty() => {
                let (id, result) = match completed {
                    Ok(outcome) => outcome,
                    Err(error) => (error.id(), Err(SpaceWakeRunError::Grants)),
                };
                if let Some(room) = running.remove(&id) {
                    queue.complete(room, result);
                }
                continue;
            }
            input = wait_for_member_input(
                app, &mut membership, &mut membership_open, &mut ticker, &mut retry,
                queue.retries.iter().any(|queue| !queue.is_empty()),
            ) => input,
        };
        match input {
            MemberInput::Retry => queue.due(Instant::now()),
            MemberInput::Wakers => {
                for room in app.sibling_wake.take_member_waker_rooms() {
                    queue.signal(room);
                }
            }
            MemberInput::Sweep => {
                if let Ok(directory) = app.scoped_rooms().space_directory() {
                    for entry in directory.entries() {
                        queue.schedule(entry.room_id);
                    }
                }
                if let Ok(saved) = app.store().space_wake_member_rooms(account_id) {
                    for room in saved {
                        queue.schedule(room);
                    }
                }
            }
        }
    }
}

// Only changed rooms and due retries jump the safety sweep. Each room has
// one running pass and at most one follow-up, including while a dial waits.
#[derive(Default)]
struct MemberQueue {
    sweep: VecDeque<RoomId>,
    scheduled: HashSet<RoomId>,
    ready: VecDeque<RoomId>,
    signaled: HashSet<RoomId>,
    running: HashSet<RoomId>,
    // Each backoff has a fixed delay, so completions append in deadline order.
    retries: [VecDeque<(Instant, RoomId)>; 3],
    pending: HashMap<RoomId, (Instant, usize)>,
}

impl MemberQueue {
    fn schedule(&mut self, room: RoomId) {
        if self.running.contains(&room) {
            self.signaled.insert(room);
        } else if !self.signaled.contains(&room) && self.scheduled.insert(room) {
            self.sweep.push_back(room);
        }
    }

    fn signal(&mut self, room: RoomId) {
        if self.signaled.insert(room) && !self.running.contains(&room) {
            self.ready.push_back(room);
        }
    }

    fn pop(&mut self) -> Option<RoomId> {
        let room = if let Some(room) = self.ready.pop_front() {
            self.signaled.remove(&room);
            self.scheduled.remove(&room);
            room
        } else {
            loop {
                let room = self.sweep.pop_front()?;
                if self.scheduled.remove(&room) {
                    break room;
                }
            }
        };
        self.running.insert(room);
        Some(room)
    }

    fn due(&mut self, now: Instant) {
        for retry in &mut self.retries {
            while retry.front().is_some_and(|(at, _)| *at <= now) {
                if let Some((at, room)) = retry.pop_front()
                    && self.pending.get(&room).is_some_and(|(due, _)| *due == at)
                    && !self.running.contains(&room)
                    && self.signaled.insert(room)
                {
                    self.ready.push_back(room);
                }
            }
        }
    }

    fn complete(&mut self, room: RoomId, result: Result<bool, SpaceWakeRunError>) {
        self.running.remove(&room);
        if self.signaled.contains(&room) {
            self.ready.push_back(room);
        }
        let attempt = self.pending.remove(&room).map_or(0, |(_, count)| count);
        let transient = match result {
            Ok(retry) => retry,
            Err(error) => {
                tracing::debug!(?room, ?error, "space wake member pass did not finish");
                matches!(
                    error,
                    SpaceWakeRunError::Grants | SpaceWakeRunError::Crypto(_)
                )
            }
        };
        if transient && let Some(retry) = self.retries.get_mut(attempt) {
            let at = Instant::now() + MEMBER_RETRY_INTERVAL * (1 << attempt);
            self.pending.insert(room, (at, attempt + 1));
            retry.push_back((at, room));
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
    use std::collections::BTreeSet;

    /// S7: a huge `current` moves the retry only [`MAX_STALE_REVISION_JUMP`]
    /// above what was sent, never to the registry's ceiling.
    #[test]
    fn a_stale_answer_is_bounded_and_an_older_one_is_refused() {
        assert_eq!(stale_revision(5, u32::MAX, 0), Some(5 + 64 + 1));
        assert_eq!(stale_revision(5, 6, 0), Some(7));
        assert_eq!(stale_revision(5, 7, 9), Some(10));
        assert_eq!(stale_revision(5, 5, 0), Some(6));
        assert_eq!(stale_revision(5, 4, 0), None);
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
        tokio::select! {
            _ = &mut wait => panic!("an incoming message woke the member sweep"),
            () = tokio::task::yield_now() => {}
        }
        app.sibling_wake.member_policy_changed.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(1), &mut wait)
            .await
            .expect("a Space-wake change wakes the member runtime");
    }

    #[tokio::test(start_paused = true)]
    async fn registration_003_space_wake_route_arrives_last_with_both_consumers() {
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let account = AccountId::from_bytes([42; 32]);
        let room = RoomId::from_bytes([55; 32]);
        app.store()
            .set_space_wake_member(
                account,
                room,
                &SpaceWakeMemberRecord {
                    route: [3; 8],
                    ..Default::default()
                },
            )
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let scheduler = run_member_loop(&app, account, |id| {
            let tx = tx.clone();
            let route = app.store().space_wake_route(account).unwrap();
            async move {
                assert_eq!(room, id);
                tx.send(route).unwrap();
                route.map(|_| false).ok_or(SpaceWakeRunError::NotReady)
            }
        });
        let incoming = app.sibling_wake.space_wake_changed.notified();
        tokio::pin!(incoming);
        tokio::pin!(scheduler);
        tokio::select! {
            biased;
            _ = &mut incoming => panic!("no incoming work"),
            _ = &mut scheduler => unreachable!(),
            first = rx.recv() => assert_eq!(first, Some(None)),
        }
        super::super::super::registration::ensure_member_route(&app, account, [5; 8]).unwrap();
        tokio::select! {
            biased;
            _ = &mut incoming => panic!("the waker stole the member route event"),
            _ = &mut scheduler => unreachable!(),
            ready = tokio::time::timeout(Duration::from_secs(59), rx.recv()) => assert_eq!(ready.unwrap(), Some(Some([5;8]))),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn registration_003_space_wake_arrival_and_retry_during_saturated_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let account = AccountId::from_bytes([42; 32]);
        let ready = RoomId::from_bytes([99; 32]);
        for id in 1..=28 {
            app.store()
                .set_space_wake_member(
                    account,
                    RoomId::from_bytes([id; 32]),
                    &SpaceWakeMemberRecord {
                        route: [3; 8],
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let scheduler = run_member_loop(&app, account, |room| {
            let tx = tx.clone();
            async move {
                tx.send(room).unwrap();
                if room != ready {
                    tokio::time::sleep(Duration::from_secs(12)).await;
                }
                Ok(room == ready)
            }
        });
        let progress = async {
            for _ in 0..4 {
                assert_ne!(rx.recv().await.unwrap(), ready);
            }
            app.sibling_wake.member_waker_changed(ready);
            for _ in 0..2 {
                while rx.recv().await.unwrap() != ready {}
            }
        };
        tokio::select! {
            _ = scheduler => unreachable!(),
            result = tokio::time::timeout(Duration::from_secs(59), progress) => result.expect("both the new room and its retry must run during the sweep"),
        }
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

    #[test]
    fn registration_003_room_changes_during_a_dial_have_one_follow_up() {
        let room = RoomId::from_bytes([4; 32]);
        let mut queue = MemberQueue::default();
        queue.schedule(room);
        assert_eq!(queue.pop(), Some(room));
        queue.signal(room);
        queue.schedule(room);
        queue.signal(room);
        assert_eq!(queue.pop(), None);
        queue.complete(room, Ok(false));
        assert_eq!(queue.pop(), Some(room));
        assert_eq!(queue.pop(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn registration_003_review_policy_or_standing_can_change_during_dial() {
        for revoke_permission in [false, true] {
            let off = std::cell::Cell::new(false);
            let permitted = std::cell::Cell::new(true);
            let dial = wake_target_after_dial(tokio::time::sleep(Duration::from_secs(3)), || {
                !off.get() && permitted.get()
            });
            tokio::pin!(dial);
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                _ = &mut dial => panic!("the dial must still be pending"),
            }
            if revoke_permission {
                permitted.set(false);
            } else {
                off.set(true);
            }
            assert!(!dial.await);
        }
    }
}

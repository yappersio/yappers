//! Executes one Space wake plan from a running push network: write the WAKE
//! decisions into the account grant ledger so the existing Auth replay
//! publishes them, seal and send each registration over the Space session,
//! then store the next state. Only acknowledged registrations advance their
//! record; a failed one is retried by the next pass.

use super::*;
use crate::push_registration::PushNetwork;
use crate::scoped_room::ScopedRoomSessionClient;
use hub_crypto::OsEntropy;
use hub_store::mailbox::MailboxError;
use hub_store::mailbox::control::SpaceWakeGrantRequest;
use std::collections::{BTreeMap, BTreeSet};

/// Every way one member-side Space wake pass can end without storing its plan.
#[derive(Debug, thiserror::Error)]
pub enum SpaceWakeRunError {
    #[error("space wake needs the running Space presence and a stored push route")]
    NotReady,
    #[error("space wake could not record its grants in the account ledger")]
    Grants,
    #[error(transparent)]
    Store(#[from] hub_store::SpaceWakeStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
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
    ) -> Result<(), SpaceWakeRunError> {
        let Some((device, account)) = self.app.scoped_rooms().space_wake_local() else {
            return Err(SpaceWakeRunError::NotReady);
        };
        if account != self.account_id {
            return Err(SpaceWakeRunError::NotReady);
        }
        let settings = self
            .app
            .scoped_rooms()
            .space_wake_settings(account, room_id);
        let membership = self
            .app
            .scoped_rooms()
            .space_wake_membership(room_id, account);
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
            return Ok(());
        }
        let Some(route) = self.app.store().space_wake_route(account)? else {
            return Err(SpaceWakeRunError::NotReady);
        };
        let mailboxes = self
            .app
            .scoped_rooms()
            .space_wake_mailboxes(account, &device);
        let wakers = self.app.scoped_rooms().space_wake_wakers(room_id, now_ms);
        let mut state = state;
        if state.route == [0; 8] {
            state.route = route;
        }
        // The permanent grant id is keyed by the account's mailbox secret. The
        // planner only names wakers and mailboxes; this closure derives the id
        // the ledger will actually hold.
        let Some(image) = self
            .app
            .store()
            .mailbox()
            .current_control_image(account)
            .map_err(|_| SpaceWakeRunError::NotReady)?
        else {
            return Err(SpaceWakeRunError::NotReady);
        };
        let secret = hub_crypto::mailbox::MailboxSecret::from_bytes(image.row().mrs.into());
        let grant_id = |store: StoreId, allocation: AllocationId, endpoint: IrohEndpointId| {
            secret
                .space_wake_grant_id(store, allocation, room_id, endpoint, device.device_id())
                .expect("a bounded wake grant id always derives")
        };
        let plan = super::plan(
            &state,
            &SpaceWakeInput {
                room: room_id,
                membership,
                mailboxes: &mailboxes,
                settings,
                wakers: &wakers,
                grant_id: &grant_id,
                now_ms,
            },
        );
        if plan.actions.is_empty() {
            if plan.state != state {
                self.app
                    .store()
                    .set_space_wake_member(account, room_id, &plan.state)?;
            }
            return Ok(());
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
                },
            );
            match prepared {
                Ok(prepared) => {
                    grants_changed |= prepared.changed;
                    if request.active
                        && let Some(row) = next.wakers.iter_mut().find(|row| {
                            row.endpoint == request.endpoint.into_bytes()
                                && row.allocation == request.allocation
                        })
                    {
                        row.not_after_ms = prepared.not_after_ms;
                    }
                }
                // A revoked row whose grant was already rotated with the MRS
                // has nothing left to revoke under the current secret.
                Err(MailboxError::NotFound) if !request.active => {}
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
        for endpoint in failed {
            if let Some(previous) = state
                .registrations
                .iter()
                .find(|row| row.endpoint == endpoint)
            {
                upsert_registration(&mut next.registrations, *previous);
            } else {
                next.registrations.retain(|row| row.endpoint != endpoint);
            }
        }
        let fully_cleared = !membership
            && next.level == 0
            && next.wakers.is_empty()
            && next.registrations.is_empty();
        if fully_cleared {
            // Every waker took its clear and no mailbox grant remains, so the
            // local row no longer has a job. A later rejoin starts fresh.
            self.app
                .store()
                .delete_space_wake_member(account, room_id)?;
        } else {
            self.app
                .store()
                .set_space_wake_member(account, room_id, &next)?;
        }
        Ok(())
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
            let sealed = hub_crypto::space_wake::seal_space_wake_registration(
                encryption_key,
                room_id,
                device.device_id(),
                waker_device,
                &registration,
                device,
                &mut OsEntropy,
            )?;
            match sessions
                .send_space_wake(room_id, endpoint, registration.revision, sealed)
                .await
            {
                Some(crate::scoped_room::SpaceWakeAck::Stored { revision }) => {
                    registration.revision = revision;
                    let record = SpaceWakeRegistrationRecord {
                        endpoint: endpoint.into_bytes(),
                        account: waker_account,
                        device: waker_device.into_bytes(),
                        encryption_key: encryption_key.as_bytes().to_owned(),
                        revision,
                        issued_at_ms: registration.issued_at_ms,
                    };
                    next.revision = next.revision.max(revision);
                    upsert_registration(&mut next.registrations, record);
                    return Ok(true);
                }
                Some(crate::scoped_room::SpaceWakeAck::Stale { current }) => {
                    let revision = next.revision.max(current).saturating_add(1);
                    next.revision = revision;
                    registration.revision = revision;
                    registration.issued_at_ms = crate::push_registration::transport::wall_ms();
                }
                Some(crate::scoped_room::SpaceWakeAck::Refused) => {}
                None => return Ok(false),
            }
        }
        Ok(false)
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

async fn run(network: PushNetwork, sessions: ScopedRoomSessionClient) {
    let mut membership = network.app.scoped_rooms().space_wake_membership_changes();
    let mut membership_open = true;
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(300));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = network.app.sibling_wake.changed.notified() => {}
            changed = membership.changed(), if membership_open => {
                membership_open = changed.is_ok();
            }
            _ = ticker.tick() => {}
        }
        let mut rooms: BTreeSet<RoomId> = BTreeSet::new();
        if let Ok(directory) = network.app.scoped_rooms().space_directory() {
            rooms.extend(directory.entries().iter().map(|entry| entry.room_id));
        }
        // A Space this account left may already be gone from the directory;
        // its saved registrations still owe the wakers a clear.
        if let Ok(saved) = network
            .app
            .store()
            .space_wake_member_rooms(network.account_id)
        {
            rooms.extend(saved);
        }
        for room_id in rooms {
            let now_ms = super::super::transport::wall_ms();
            if let Err(error) = network
                .reconcile_space_wake(&sessions, room_id, now_ms)
                .await
            {
                tracing::debug!(?room_id, ?error, "space wake member pass did not finish");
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
            });
        }
    }
    Ok(grants)
}

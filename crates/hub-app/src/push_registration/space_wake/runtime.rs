//! Executes one Space wake plan from a running push network: publish the WAKE
//! grants at each mailbox, seal and send each registration over the Space
//! session, then store the next state. Only successful registrations advance
//! their record; a failed one is retried by the next pass.

use super::*;
use crate::mailbox::{connections::AccountMailboxConnections, resources::store_turn_deadline};
use crate::push_registration::PushNetwork;
use crate::scoped_room::ScopedRoomSessionClient;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox::{grants::GrantUpdate, inbox::GrantResultState, requests::GrantBatch},
};
use hub_crypto::{EntropySource, OsEntropy};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};

/// Every way one member-side Space wake pass can end without storing its plan.
#[derive(Debug, thiserror::Error)]
pub enum SpaceWakeRunError {
    #[error("space wake needs the running Space presence and a stored push route")]
    NotReady,
    #[error("space wake could not publish its grants")]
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
        let plan = super::plan(
            &state,
            &SpaceWakeInput {
                room: room_id,
                membership,
                mailboxes: &mailboxes,
                settings,
                wakers: &wakers,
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
        let grants = grant_targets(&plan, &mailboxes)?;
        if !grants.is_empty() {
            self.publish_grants(&grants).await?;
        }
        let mut next = plan.state.clone();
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
            let sealed = hub_crypto::space_wake::seal_space_wake_registration(
                *encryption_key,
                room_id,
                registration,
                &device,
                &mut OsEntropy,
            )?;
            if !registration.is_clear() {
                let _ = sessions
                    .ensure_session_with_device(room_id, *waker_account, *waker_device)
                    .await;
            }
            if !sessions.send_space_wake(room_id, *endpoint, sealed).await {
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

    async fn publish_grants(
        &self,
        grants: &[(StoreId, CanonicalBytes<GrantUpdate, 219>)],
    ) -> Result<(), SpaceWakeRunError> {
        let resources = self
            .app
            .mailbox_resources
            .get(self.account_id)
            .map_err(|_| SpaceWakeRunError::Grants)?;
        let mut opportunity = resources
            .fetch
            .begin_wait()
            .await
            .map_err(|_| SpaceWakeRunError::Grants)?;
        let catalog = self
            .app
            .mailbox_catalog()
            .map_err(|_| SpaceWakeRunError::Grants)?;
        let connections = AccountMailboxConnections::with_account_resources(
            self.account_id,
            self.app.shared_store(),
            Arc::clone(&self.device),
            catalog,
            &resources,
            false,
        );
        let began = Instant::now();
        let mut by_store: BTreeMap<StoreId, Vec<CanonicalBytes<GrantUpdate, 219>>> =
            BTreeMap::new();
        for (store, update) in grants {
            by_store.entry(*store).or_default().push(update.clone());
        }
        let count = by_store.len();
        for (index, (store, updates)) in by_store.into_iter().enumerate() {
            let until = store_turn_deadline(opportunity.deadline(), count.saturating_sub(index))
                .map_err(|_| SpaceWakeRunError::Grants)?;
            let result = timeout_at(until, async {
                let now = super::super::transport::wall_ms()
                    .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
                let connection = connections
                    .connect_configured_slot(
                        until,
                        &mut opportunity,
                        &self.endpoint,
                        store,
                        None,
                        now,
                        &mut OsEntropy,
                    )
                    .await
                    .map_err(|_| SpaceWakeRunError::Grants)?;
                let mut id = [0; 16];
                OsEntropy
                    .fill(&mut id)
                    .map_err(|_| SpaceWakeRunError::Grants)?;
                let reply = connection
                    .set_grants(
                        &mut opportunity,
                        id,
                        GrantBatch {
                            grants: BoundedVec::new(updates)
                                .map_err(|_| SpaceWakeRunError::Grants)?,
                            ext: Default::default(),
                        },
                    )
                    .await
                    .map_err(|_| SpaceWakeRunError::Grants)?;
                let accepted = !reply.results.is_empty()
                    && reply.results.as_slice().iter().all(|result| {
                        result.decode().is_ok_and(|result| {
                            matches!(
                                result.state,
                                GrantResultState::APPLIED | GrantResultState::STALE
                            )
                        })
                    });
                if accepted {
                    Ok(())
                } else {
                    Err(SpaceWakeRunError::Grants)
                }
            })
            .await;
            match result {
                Ok(Ok(())) => {}
                _ => return Err(SpaceWakeRunError::Grants),
            }
        }
        Ok(())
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

fn grant_targets(
    plan: &SpaceWakePlan,
    mailboxes: &[SpaceWakeMailbox],
) -> Result<Vec<(StoreId, CanonicalBytes<GrantUpdate, 219>)>, SpaceWakeRunError> {
    let stores: BTreeMap<AllocationId, StoreId> = mailboxes
        .iter()
        .map(|mailbox| (mailbox.allocation, mailbox.store))
        .collect();
    let mut grants = Vec::new();
    for action in &plan.actions {
        if let SpaceWakeAction::Grant {
            allocation, update, ..
        } = action
        {
            let Some(store) = stores.get(allocation) else {
                return Err(SpaceWakeRunError::Grants);
            };
            grants.push((*store, update.clone()));
        }
    }
    Ok(grants)
}

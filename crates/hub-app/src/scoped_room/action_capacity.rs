//! Committed local membership plus directory-only discovery, never uncommitted signing.
use super::{ScopedRoomError, governance};
use crate::{
    HubApp, account_view_publication::prepare_account_reduction_for_reading,
    action_limits::ActionReservation,
};
use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    view::SpaceDirectoryView,
};
use hub_room::GovernanceState;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

type DirectoryMemberships = BTreeMap<RoomId, BTreeSet<RoomOperationId>>;

fn effective(
    state: &GovernanceState,
    account: AccountId,
    directory: Option<&BTreeSet<RoomOperationId>>,
) -> bool {
    if state.is_archived() || state.is_banned(account) {
        return false;
    }
    if state.is_member(account) {
        return true;
    }
    // A directory-only sibling can name a membership this device has not
    // fetched yet. A known founding operation ended locally is not exempt.
    directory.is_some_and(|heads| {
        heads
            .iter()
            .any(|membership| !state.founds_incarnation(*membership, account))
    })
}
fn directory(entries: &[SpaceDirectoryView]) -> DirectoryMemberships {
    let mut rooms = DirectoryMemberships::new();
    for entry in entries {
        rooms
            .entry(entry.room_id)
            .or_default()
            .insert(entry.membership_operation_id);
    }
    rooms
}

pub(super) fn committed_membership(state: &GovernanceState, account: AccountId) -> Option<bool> {
    (state.is_member(account)
        || state.ever_member(account)
        || state.is_banned(account)
        || state.is_archived())
    .then(|| state.is_member(account) && !state.is_banned(account) && !state.is_archived())
}

fn room_live(
    app: &HubApp,
    room: RoomId,
    account: AccountId,
    directory: Option<&BTreeSet<RoomOperationId>>,
) -> Result<bool, ScopedRoomError> {
    match governance::committed_state(app, room) {
        Ok(state) => Ok(effective(&state, account, directory)),
        Err(ScopedRoomError::SpaceNotFound { .. }) => Ok(directory.is_some()),
        Err(error) => Err(error),
    }
}
impl HubApp {
    /// Admission needs only the account core's directory. Peer writes can
    /// invalidate or hold the full projection without changing this directory.
    fn space_admission_directory(
        &self,
        account: AccountId,
        seen: Option<u64>,
    ) -> Result<Option<(u64, DirectoryMemberships)>, ScopedRoomError> {
        let store = self.store();
        let repository = store.account_views();
        let changed = |generation| seen.is_none_or(|seen| generation > seen);
        let unavailable = |_| ScopedRoomError::ActionAdmissionUnavailable;
        if let Some(view) = repository.current_view(account).map_err(unavailable)? {
            let generation = view.state().account_touch;
            return Ok(changed(generation)
                .then(|| (generation, directory(view.space_directory().as_slice()))));
        }
        for _ in 0..3 {
            let (generation, header) = {
                let snapshot = repository.refresh_state(account).map_err(unavailable)?;
                (snapshot.state.account_touch, snapshot.header)
            };
            if !changed(generation) {
                return Ok(None);
            }
            if let Some(header) = header {
                return Ok(Some((
                    generation,
                    directory(header.space_directory.as_slice()),
                )));
            }
            let authority = self.cached_current_authority(account).ok().flatten();
            let core = crate::run_store_work(|| {
                prepare_account_reduction_for_reading(store, account, authority.as_deref())
            })
            .map_err(|_| ScopedRoomError::ActionAdmissionUnavailable)?;
            // Pair the fold with the core revision. Only a concurrent core
            // write can require another read.
            let current_generation = repository
                .refresh_state(account)
                .map_err(unavailable)?
                .state
                .account_touch;
            if current_generation == generation {
                return Ok(Some((
                    generation,
                    directory(core.space_directory().entries()),
                )));
            }
        }
        Err(ScopedRoomError::ActionAdmissionUnavailable)
    }

    pub(crate) fn refresh_space_action_occupancy(&self) -> Result<AccountId, ScopedRoomError> {
        let account = self.scoped_room_runtime.local_account_id(self.store())?;
        let initialized = self.action_slots.space_initialized(account);
        let seen = initialized.then(|| self.action_slots.directory_generation(account));
        let started = self.action_slots.serial();
        let Some((generation, next)) = self.space_admission_directory(account, seen)? else {
            return Ok(account);
        };
        if !initialized {
            let _seed = self
                .action_slots
                .seed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !self.action_slots.space_initialized(account) {
                let mut known = self.store().room_scoped_known_rooms()?;
                known.extend(next.keys().copied());
                known.sort();
                known.dedup();
                let mut live = BTreeSet::new();
                for room in known {
                    if room_live(self, room, account, next.get(&room))? {
                        live.insert(room);
                    }
                }
                self.action_slots
                    .seed_spaces(account, started, live, next, generation);
                return Ok(account);
            }
        }
        let (previous, old) = self.action_slots.directory_state(account);
        if generation > previous {
            let mut changed = old
                .keys()
                .chain(next.keys())
                .copied()
                .collect::<BTreeSet<_>>();
            changed.retain(|room| old.get(room) != next.get(room));
            let mut changes = Vec::new();
            for room in changed {
                changes.push((room, room_live(self, room, account, next.get(&room))?));
            }
            self.action_slots
                .refresh_directory(account, started, generation, next, changes);
        }
        Ok(account)
    }
    pub(crate) fn reserve_space_action(
        &self,
        room: RoomId,
    ) -> Result<ActionReservation, ScopedRoomError> {
        let account = self.refresh_space_action_occupancy()?;
        self.action_slots.reserve_space(account, room)
    }
    pub(crate) fn check_space_action(&self, room: RoomId) -> Result<(), ScopedRoomError> {
        let account = self.refresh_space_action_occupancy()?;
        self.action_slots.check_space(account, room)
    }

    /// Test-only: a small admission limit for the cap tests; no shipped build sees it.
    #[cfg(test)]
    pub(crate) fn set_space_limit_for_test(&self, limit: Option<usize>) {
        self.action_slots.set_space_limit_for_test(limit);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use hub_core::{
        friend::FriendDisplayName, ids::AccountId, room_scoped_control::RoomScopedJoinPolicy,
        sender_authority::ArtifactAuthorityPageSequence,
    };
    use hub_crypto::{AccountMnemonic, OsEntropy};
    use hub_net::FriendControlBody;

    use crate::{FriendRequestIngress, friend_test_hooks, friend_test_support as friends};

    fn account_with_staged_relationship() -> friends::account::Account {
        let words = AccountMnemonic::generate(&mut OsEntropy).unwrap();
        let local = friends::account::Account::new(&words.expose_words(), 31);
        let words = AccountMnemonic::generate(&mut OsEntropy).unwrap();
        let peer = friends::account::Account::new(&words.expose_words(), 71);
        local.knows(&peer);
        peer.knows(&local);
        let local_authority = local.app.current_manifest_authority(local.id).unwrap();
        let peer_authority = peer.app.current_manifest_authority(peer.id).unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        let requested = local
            .app
            .friend_authoring()
            .request(
                local.device.as_ref(),
                local_authority.clone(),
                &local.card,
                &peer.card,
                FriendDisplayName::new("TEST owner".to_owned()).unwrap(),
                now,
                &mut OsEntropy,
            )
            .unwrap();
        friends::admit_request(
            &peer.app,
            &peer.device,
            &requested.request,
            &local.operations,
            now + 1,
        )
        .unwrap();
        let accepted = peer
            .app
            .friend_authoring()
            .accept(
                peer.device.as_ref(),
                peer_authority,
                &peer.card,
                local.id,
                requested.request_id,
                now + 2,
                &mut OsEntropy,
            )
            .unwrap();
        let packet = accepted.decision.packet.packet_id;
        let decision = FriendControlBody::decision(accepted.decision);
        let mut sequence =
            ArtifactAuthorityPageSequence::new(decision.authority().unwrap()).unwrap();
        accepted
            .authority_plan
            .for_each_page(|page| sequence.accept_page(page).unwrap())
            .unwrap();
        sequence.accept_eof().unwrap();
        let authority = sequence.finalize().unwrap();
        let ingress = FriendRequestIngress::new_with_authority(
            Arc::clone(&local.app),
            Arc::clone(&local.device),
            local_authority,
        )
        .unwrap();

        // Hold the live publication after the incoming acceptance commits its staging.
        friend_test_hooks::fail_next_live_publication(packet);
        ingress
            .receive_from_mailbox_with_finalized_authority(decision, &authority)
            .unwrap();
        assert!(
            local
                .app
                .store()
                .account_views()
                .publication_in_flight(local.id)
                .unwrap()
        );
        local
    }

    #[test]
    fn create_space_survives_a_committed_unrelated_account_action() {
        let local = account_with_staged_relationship();
        let rooms = local.app.scoped_rooms();
        let created = rooms
            .create_space_with_policy(
                &local.device,
                "TEST Space",
                RoomScopedJoinPolicy::APPROVAL,
                hub_core::time::unix_now_ms_saturating(),
            )
            .expect("Space genesis is independent of relationship publication");
        assert_eq!(
            rooms.join_policy(created.room_id).unwrap(),
            RoomScopedJoinPolicy::APPROVAL
        );
    }

    #[test]
    fn warm_space_admission_visits_no_dirty_peers() {
        let local = account_with_staged_relationship();
        let created = local
            .app
            .scoped_rooms()
            .create_space(
                &local.device,
                "TEST warm Space",
                hub_core::time::unix_now_ms_saturating(),
            )
            .unwrap();
        let views = local.app.store().account_views();
        let visits = [32_u8, 64].map(|n| {
            let peers: Vec<_> = (1..=n)
                .map(|peer| AccountId::from_bytes([peer; 32]))
                .collect();
            views.mark_peers_dirty_for_test(local.id, &peers);
            views.take_dirty_peer_visits_for_test();
            for _ in 0..n {
                local.app.check_space_action(created.room_id).unwrap();
            }
            views.take_dirty_peer_visits_for_test()
        });
        assert_eq!(visits, [0, 0], "dirty-peer visits for N and 2N checks");
    }
}

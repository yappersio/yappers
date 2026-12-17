//! One room's in-memory registration index (#170): accounts to their member
//! devices, the per-channel ALL set and the roles the registered accounts
//! hold. A message looks up only its mention refs, reply author and role
//! holders, never every registration of the room. A registration change
//! updates one account in place; the index is rebuilt only when it was not
//! loaded.

use super::mailbox::WakeEntry;
use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomOperationId},
    mailbox::ids::StoreId,
    space_wake::{SpaceWakeChannelState, SpaceWakeLevel, SpaceWakeMailboxRoute},
};
use hub_store::SpaceWakeWakerRegistration;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, OnceLock},
};

pub(super) type RouteKey = (StoreId, [u8; 32], Vec<u8>);
pub(super) type WakeDevice = (AccountId, DeviceId);
pub(super) type RouteEntries = Vec<RoutedEntry>;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct RoutedEntry {
    pub(super) entry: WakeEntry,
    pub(super) devices: Vec<WakeDevice>,
}

/// Registration membership is independent of the text, author and mention
/// targets of the waiting messages that reference a route.
#[derive(Default)]
struct RegisteredRoute {
    members: HashMap<WakeEntry, HashSet<WakeDevice>>,
    snapshot: OnceLock<Arc<RouteEntries>>,
}

pub(super) fn route_key(route: &SpaceWakeMailboxRoute) -> RouteKey {
    (
        route.store,
        route.endpoint,
        route.relay_hint.as_slice().to_vec(),
    )
}

/// Every registration one waker holds for one Space, indexed for the
/// per-message target lookup.
pub(crate) struct RoomRegistrationIndex {
    /// Each account's member-device rows, in the order the store returned.
    accounts: BTreeMap<AccountId, Vec<SpaceWakeWakerRegistration>>,
    routes: HashMap<RouteKey, RegisteredRoute>,
    /// Each channel's explicit ALL overrides.
    all_overrides: BTreeMap<RoomChannelId, BTreeSet<AccountId>>,
    /// Each channel's explicit mutes, so a level-ALL account muted there is
    /// not even a candidate.
    muted_overrides: BTreeMap<RoomChannelId, BTreeSet<AccountId>>,
    /// Accounts whose registration level is ALL.
    all_level: BTreeSet<AccountId>,
    /// Registered accounts holding each role.
    roles: BTreeMap<RoomOperationId, BTreeSet<AccountId>>,
    /// How many registration rows the test lookups examined.
    #[cfg(test)]
    examined: std::cell::Cell<usize>,
    /// How many rows the index incorporated, built or inserted.
    #[cfg(test)]
    indexed: std::cell::Cell<usize>,
}

impl RoomRegistrationIndex {
    /// Indexes `rows`; `roles_of` names the roles each registered account
    /// holds now, read once when the index is built.
    pub(crate) fn build(
        rows: Vec<SpaceWakeWakerRegistration>,
        roles_of: impl Fn(AccountId) -> BTreeSet<RoomOperationId>,
    ) -> Self {
        let mut grouped: BTreeMap<AccountId, Vec<SpaceWakeWakerRegistration>> = BTreeMap::new();
        for row in rows {
            grouped.entry(row.account).or_default().push(row);
        }
        let mut index = Self {
            accounts: BTreeMap::new(),
            routes: HashMap::new(),
            all_overrides: BTreeMap::new(),
            muted_overrides: BTreeMap::new(),
            all_level: BTreeSet::new(),
            roles: BTreeMap::new(),
            #[cfg(test)]
            examined: std::cell::Cell::new(0),
            #[cfg(test)]
            indexed: std::cell::Cell::new(0),
        };
        for (account, rows) in grouped {
            for row in &rows {
                index.add_routes(row);
            }
            index.insert_account(account, rows, &roles_of);
        }
        index
    }

    /// Applies one stored registration to a loaded index without re-reading
    /// the room. The changed account is the only one re-indexed.
    pub(crate) fn set(
        &mut self,
        row: SpaceWakeWakerRegistration,
        roles_of: impl Fn(AccountId) -> BTreeSet<RoomOperationId>,
    ) {
        let account = row.account;
        let mut rows = self.accounts.remove(&account).unwrap_or_default();
        if let Some(existing) = rows.iter_mut().find(|held| held.device == row.device) {
            if existing.registration.stores != row.registration.stores {
                self.remove_routes(existing);
                self.add_routes(&row);
            }
            *existing = row;
        } else {
            self.add_routes(&row);
            rows.push(row);
        }
        self.remove_account(account);
        self.insert_account(account, rows, &roles_of);
    }

    /// Applies one cleared registration to a loaded index.
    pub(crate) fn clear(
        &mut self,
        account: AccountId,
        device: DeviceId,
        roles_of: impl Fn(AccountId) -> BTreeSet<RoomOperationId>,
    ) {
        let Some(mut rows) = self.accounts.remove(&account) else {
            return;
        };
        rows.retain(|held| {
            if held.device != device {
                return true;
            }
            self.remove_routes(held);
            false
        });
        self.remove_account(account);
        if !rows.is_empty() {
            self.insert_account(account, rows, &roles_of);
        }
    }

    fn add_routes(&mut self, row: &SpaceWakeWakerRegistration) {
        for store in row.registration.stores.as_slice() {
            let route = self.routes.entry(route_key(&store.mailbox)).or_default();
            route.snapshot.take();
            route
                .members
                .entry((store.grant_id, store.slot))
                .or_default()
                .insert((row.account, row.device));
        }
    }

    fn remove_routes(&mut self, row: &SpaceWakeWakerRegistration) {
        for store in row.registration.stores.as_slice() {
            let key = route_key(&store.mailbox);
            if let std::collections::hash_map::Entry::Occupied(mut entry) = self.routes.entry(key) {
                let route = entry.get_mut();
                route.snapshot.take();
                let slot = (store.grant_id, store.slot);
                if let std::collections::hash_map::Entry::Occupied(mut targets) =
                    route.members.entry(slot)
                {
                    targets.get_mut().remove(&(row.account, row.device));
                    if targets.get().is_empty() {
                        targets.remove();
                    }
                }
                if route.members.is_empty() {
                    entry.remove();
                }
            }
        }
    }

    pub(super) fn route_count(&self) -> usize {
        self.routes.len()
    }

    pub(super) fn routes(&self) -> impl Iterator<Item = &RouteKey> {
        self.routes.keys()
    }

    pub(super) fn route_members(&self, key: &RouteKey) -> Option<Arc<RouteEntries>> {
        let route = self.routes.get(key)?;
        Some(Arc::clone(route.snapshot.get_or_init(|| {
            Arc::new(
                route
                    .members
                    .iter()
                    .map(|(&entry, devices)| RoutedEntry {
                        entry,
                        devices: devices.iter().copied().collect(),
                    })
                    .collect(),
            )
        })))
    }

    fn insert_account(
        &mut self,
        account: AccountId,
        rows: Vec<SpaceWakeWakerRegistration>,
        roles_of: &impl Fn(AccountId) -> BTreeSet<RoomOperationId>,
    ) {
        for row in &rows {
            let registration = &row.registration;
            if registration.level == SpaceWakeLevel::ALL {
                self.all_level.insert(account);
            }
            for choice in registration.channels.as_slice() {
                match choice.state {
                    SpaceWakeChannelState::ALL => {
                        self.all_overrides
                            .entry(choice.channel)
                            .or_default()
                            .insert(account);
                    }
                    SpaceWakeChannelState::MUTED => {
                        self.muted_overrides
                            .entry(choice.channel)
                            .or_default()
                            .insert(account);
                    }
                    // Unknown overrides are ignored, never a reason to skip a
                    // member this build does not understand.
                    _ => {}
                }
            }
        }
        for role in roles_of(account) {
            self.roles.entry(role).or_default().insert(account);
        }
        #[cfg(test)]
        self.indexed.set(self.indexed.get() + rows.len());
        self.accounts.insert(account, rows);
    }

    fn remove_account(&mut self, account: AccountId) {
        self.all_level.remove(&account);
        for set in self.all_overrides.values_mut() {
            set.remove(&account);
        }
        for set in self.muted_overrides.values_mut() {
            set.remove(&account);
        }
        for set in self.roles.values_mut() {
            set.remove(&account);
        }
    }

    /// One account's rows, never a walk of the other accounts.
    pub(crate) fn rows_for(&self, account: AccountId) -> &[SpaceWakeWakerRegistration] {
        let rows = self
            .accounts
            .get(&account)
            .map_or(&[] as &[_], Vec::as_slice);
        #[cfg(test)]
        self.examined.set(self.examined.get() + rows.len());
        rows
    }

    /// The registered accounts that read `channel` as ALL: an explicit
    /// override, or level ALL without a mute there. Iterated in place, never
    /// cloned for one message.
    pub(crate) fn all_accounts(
        &self,
        channel: RoomChannelId,
    ) -> impl Iterator<Item = AccountId> + '_ {
        let overrides = self
            .all_overrides
            .get(&channel)
            .into_iter()
            .flat_map(|accounts| accounts.iter().copied());
        let muted = self.muted_overrides.get(&channel);
        let level = self
            .all_level
            .iter()
            .copied()
            .filter(move |account| muted.is_none_or(|muted| !muted.contains(account)));
        overrides.chain(level)
    }

    /// The registered accounts holding `role`.
    pub(crate) fn role_accounts(&self, role: RoomOperationId) -> &BTreeSet<AccountId> {
        static EMPTY: BTreeSet<AccountId> = BTreeSet::new();
        self.roles.get(&role).unwrap_or(&EMPTY)
    }

    #[cfg(test)]
    pub(crate) fn examined(&self) -> usize {
        self.examined.get()
    }

    #[cfg(test)]
    pub(crate) fn indexed(&self) -> usize {
        self.indexed.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        ids::RoomId,
        mailbox::ids::{GrantId, SlotId, StoreId},
        space_wake::{
            SpaceWakeChannel, SpaceWakeMailboxRoute, SpaceWakeRegistration,
            SpaceWakeRegistrationExt, SpaceWakeStore,
        },
        wire::WireVersion,
    };

    fn account(index: usize) -> AccountId {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
        AccountId::from_bytes(bytes)
    }

    fn row(account_id: AccountId, level: SpaceWakeLevel) -> SpaceWakeWakerRegistration {
        SpaceWakeWakerRegistration {
            room: RoomId::from_bytes([3; 32]),
            account: account_id,
            device: hub_core::ids::DeviceId::from_bytes([4; 32]),
            registration: SpaceWakeRegistration {
                version: WireVersion::new(),
                room: RoomId::from_bytes([3; 32]),
                stores: BoundedVec::new(vec![SpaceWakeStore {
                    mailbox: SpaceWakeMailboxRoute {
                        store: StoreId::from_bytes([5; 16]),
                        endpoint: [6; 32],
                        relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
                    },
                    grant_id: GrantId::from_bytes([7; 16]),
                    slot: SlotId::from_bytes([8; 16]),
                }])
                .unwrap(),
                level,
                channels: BoundedVec::new(Vec::new()).unwrap(),
                revision: 1,
                issued_at_ms: 1_000,
                not_after_ms: 2_000,
                ext: SpaceWakeRegistrationExt::default(),
            },
        }
    }

    /// Item 4: one mention examines one row whether the room holds 1,000 or
    /// 4,000 registrations.
    #[test]
    fn a_mention_examines_one_row_at_one_or_four_thousand_registrations() {
        let mentioned = account(0);
        for count in [1_000, 4_000] {
            let rows = (0..count)
                .map(|index| row(account(index), SpaceWakeLevel::MENTIONS))
                .collect();
            let index = RoomRegistrationIndex::build(rows, |_| BTreeSet::new());
            assert_eq!(index.rows_for(mentioned).len(), 1);
            assert_eq!(index.examined(), 1, "a mention read {count} rows");
        }
    }

    #[test]
    fn the_all_set_is_per_channel_and_skips_its_mutes() {
        let channel = RoomChannelId::from_bytes([9; 32]);
        let other = RoomChannelId::from_bytes([10; 32]);
        let mut all = row(account(1), SpaceWakeLevel::ALL);
        all.registration.channels = BoundedVec::new(vec![SpaceWakeChannel {
            channel,
            state: SpaceWakeChannelState::MUTED,
        }])
        .unwrap();
        let rows = vec![all, row(account(2), SpaceWakeLevel::MENTIONS)];
        let index = RoomRegistrationIndex::build(rows, |_| BTreeSet::new());
        assert_eq!(
            index.all_accounts(other).collect::<BTreeSet<_>>(),
            BTreeSet::from([account(1)]),
            "level ALL applies to every channel without an override"
        );
        assert!(
            index.all_accounts(channel).next().is_none(),
            "the explicit mute removes the level-ALL account there"
        );
    }

    /// Item 5: n enrollments interleaved with messages index O(n) rows in
    /// total, never a rebuild of the whole room per enrollment.
    #[test]
    fn n_enrollments_interleaved_with_messages_read_o_n_rows() {
        const N: usize = 500;
        let mut index = RoomRegistrationIndex::build(Vec::new(), |_| BTreeSet::new());
        for step in 0..N {
            index.set(row(account(step), SpaceWakeLevel::MENTIONS), |_| {
                BTreeSet::new()
            });
            assert_eq!(index.rows_for(account(0)).len(), 1);
        }
        assert_eq!(index.indexed(), N, "each enrollment was indexed once");
        assert_eq!(index.examined(), N, "each message read one row");
    }

    /// Item 5: a clear removes only that device and keeps the account's other
    /// devices indexed.
    #[test]
    fn a_clear_removes_one_device() {
        let account_id = account(1);
        let mut second = row(account_id, SpaceWakeLevel::ALL);
        second.device = DeviceId::from_bytes([9; 32]);
        let mut index = RoomRegistrationIndex::build(
            vec![row(account_id, SpaceWakeLevel::MENTIONS), second],
            |_| BTreeSet::new(),
        );
        index.clear(account_id, DeviceId::from_bytes([4; 32]), |_| {
            BTreeSet::new()
        });
        let rows = index.rows_for(account_id);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device, DeviceId::from_bytes([9; 32]));
        assert!(
            index
                .all_accounts(RoomChannelId::from_bytes([9; 32]))
                .any(|held| held == account_id),
            "the remaining ALL device still indexes the account"
        );
    }
}

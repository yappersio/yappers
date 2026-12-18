//! DeliveryIndex maps a message's interests to mailboxes and their phones.
//! RoomRegistrationIndex presents just the selected rows to the shared
//! eligibility checks, including when a frame is rechecked after dialing.

use super::mailbox::WakeEntry;
use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomOperationId},
    mailbox::ids::StoreId,
    space_wake::{SpaceWakeChannelState, SpaceWakeLevel, SpaceWakeMailboxRoute},
};
use hub_store::SpaceWakeWakerRegistration;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::Entry};

pub(super) type RouteKey = (StoreId, [u8; 32], Vec<u8>);
pub(super) type WakeDevice = (AccountId, DeviceId);
pub(super) type RouteEntries = Vec<RoutedEntry>;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct RoutedEntry {
    pub(super) entry: WakeEntry,
    pub(super) devices: Vec<WakeDevice>,
}

/// Each subscription is a lookup key, never a copy of a route's members.
/// A blocked post can retain just these keys until the mailbox is due.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Interest {
    Member(AccountId),
    Role(RoomOperationId),
    Channel(RoomChannelId),
    All,
}

impl Interest {
    fn mention(self) -> bool {
        matches!(self, Self::Member(_) | Self::Role(_))
    }
}

struct Registration {
    row: SpaceWakeWakerRegistration,
    interests: Vec<Interest>,
}

#[derive(Default)]
pub(super) struct DeliveryIndex {
    rows: HashMap<WakeDevice, Registration>,
    #[cfg(test)]
    indexed: usize,
    by_interest: HashMap<Interest, HashMap<RouteKey, HashSet<WakeDevice>>>,
    #[cfg(test)]
    examined: std::cell::Cell<usize>,
}

impl DeliveryIndex {
    pub(super) fn set(
        &mut self,
        row: SpaceWakeWakerRegistration,
        roles: BTreeSet<RoomOperationId>,
    ) {
        let device = (row.account, row.device);
        self.clear(device);
        let mut interests = vec![Interest::Member(row.account)];
        interests.extend(roles.into_iter().map(Interest::Role));
        if row.registration.level == SpaceWakeLevel::ALL {
            interests.push(Interest::All);
        }
        for choice in row.registration.channels.as_slice() {
            if choice.state == SpaceWakeChannelState::ALL {
                interests.push(Interest::Channel(choice.channel));
            }
        }
        #[cfg(test)]
        {
            self.indexed += 1;
        }
        self.rows.insert(device, Registration { row, interests });
        self.selectable(device, true, true);
        self.selectable(device, false, true);
    }

    pub(super) fn clear(&mut self, device: WakeDevice) {
        self.selectable(device, true, false);
        self.selectable(device, false, false);
        self.rows.remove(&device);
    }

    /// Cooldown changes affect just the accepted phone and class. Removing it
    /// from the lookup avoids revisiting every covered phone on each queued post.
    pub(super) fn selectable(&mut self, device: WakeDevice, mention: bool, enabled: bool) {
        let Some(registration) = self.rows.get(&device) else {
            return;
        };
        for store in registration.row.registration.stores.as_slice() {
            let key = route_key(&store.mailbox);
            for &interest in &registration.interests {
                if interest.mention() != mention {
                    continue;
                }
                if enabled {
                    self.by_interest
                        .entry(interest)
                        .or_default()
                        .entry(key.clone())
                        .or_default()
                        .insert(device);
                } else if let Entry::Occupied(mut routes) = self.by_interest.entry(interest) {
                    if let Entry::Occupied(mut members) = routes.get_mut().entry(key.clone()) {
                        members.get_mut().remove(&device);
                        if members.get().is_empty() {
                            members.remove();
                        }
                    }
                    if routes.get().is_empty() {
                        routes.remove();
                    }
                }
            }
        }
    }

    pub(super) fn interests(&self, device: WakeDevice) -> &[Interest] {
        self.rows.get(&device).map_or(&[], |held| &held.interests)
    }

    pub(super) fn row(&self, device: WakeDevice) -> Option<&SpaceWakeWakerRegistration> {
        self.rows.get(&device).map(|held| &held.row)
    }

    pub(super) fn rows(&self) -> impl Iterator<Item = &SpaceWakeWakerRegistration> {
        self.rows.values().map(|held| &held.row)
    }

    pub(super) fn routes(&self, interest: Interest) -> impl Iterator<Item = &RouteKey> {
        self.by_interest
            .get(&interest)
            .into_iter()
            .flat_map(HashMap::keys)
    }

    pub(super) fn select(
        &self,
        route: &RouteKey,
        interests: &[Interest],
        selected: &mut HashMap<WakeDevice, SpaceWakeWakerRegistration>,
    ) {
        for interest in interests {
            let Some(devices) = self
                .by_interest
                .get(interest)
                .and_then(|routes| routes.get(route))
            else {
                continue;
            };
            #[cfg(test)]
            self.examined.set(self.examined.get() + devices.len());
            for &device in devices {
                if let Some(row) = self.row(device) {
                    selected.entry(device).or_insert_with(|| row.clone());
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn examined(&self) -> usize {
        self.examined.get()
    }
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
    /// Each channel's explicit ALL overrides.
    all_overrides: BTreeMap<RoomChannelId, BTreeSet<AccountId>>,
    /// Accounts whose every level-ALL device muted this channel.
    muted_overrides: BTreeMap<RoomChannelId, BTreeSet<AccountId>>,
    /// Accounts whose registration level is ALL.
    all_level: BTreeSet<AccountId>,
    /// Registered accounts holding each role.
    roles: BTreeMap<RoomOperationId, BTreeSet<AccountId>>,
    /// How many registration rows the test lookups examined.
    #[cfg(test)]
    examined: std::cell::Cell<usize>,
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
            all_overrides: BTreeMap::new(),
            muted_overrides: BTreeMap::new(),
            all_level: BTreeSet::new(),
            roles: BTreeMap::new(),
            #[cfg(test)]
            examined: std::cell::Cell::new(0),
        };
        for (account, rows) in grouped {
            index.insert_account(account, rows, &roles_of);
        }
        index
    }

    fn insert_account(
        &mut self,
        account: AccountId,
        rows: Vec<SpaceWakeWakerRegistration>,
        roles_of: &impl Fn(AccountId) -> BTreeSet<RoomOperationId>,
    ) {
        let mut all_devices = 0;
        let mut mutes = HashMap::new();
        for row in &rows {
            let registration = &row.registration;
            let all = registration.level == SpaceWakeLevel::ALL;
            if all {
                all_devices += 1;
            }
            for choice in registration.channels.as_slice() {
                match choice.state {
                    SpaceWakeChannelState::ALL => {
                        self.all_overrides
                            .entry(choice.channel)
                            .or_default()
                            .insert(account);
                    }
                    SpaceWakeChannelState::MUTED if all => {
                        // Channel overrides are distinct within each registration.
                        *mutes.entry(choice.channel).or_insert(0_usize) += 1;
                    }
                    // Unknown overrides are ignored, never a reason to skip a
                    // member this build does not understand.
                    _ => {}
                }
            }
        }
        if all_devices > 0 {
            self.all_level.insert(account);
            for (channel, count) in mutes {
                if count == all_devices {
                    self.muted_overrides
                        .entry(channel)
                        .or_default()
                        .insert(account);
                }
            }
        }
        for role in roles_of(account) {
            self.roles.entry(role).or_default().insert(account);
        }
        self.accounts.insert(account, rows);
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
    /// override, or at least one level-ALL device without a mute. Iterated in place, never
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
        let mut index = DeliveryIndex::default();
        let interest = Interest::Member(account(0));
        for step in 0..N {
            index.set(
                row(account(step), SpaceWakeLevel::MENTIONS),
                BTreeSet::new(),
            );
            let mut selected = HashMap::new();
            for route in index.routes(interest) {
                index.select(route, &[interest], &mut selected);
            }
            assert_eq!(selected.len(), 1);
        }
        assert_eq!(index.indexed, N, "each enrollment was indexed once");
        assert_eq!(index.examined(), N, "each message read one row");
    }

    /// Item 5: a clear removes only that device and keeps the account's other
    /// devices indexed.
    #[test]
    fn a_clear_removes_one_device() {
        let account_id = account(1);
        let mut second = row(account_id, SpaceWakeLevel::ALL);
        second.device = DeviceId::from_bytes([9; 32]);
        let mut index = DeliveryIndex::default();
        index.set(row(account_id, SpaceWakeLevel::MENTIONS), BTreeSet::new());
        index.set(second, BTreeSet::new());
        index.clear((account_id, DeviceId::from_bytes([4; 32])));
        let mut selected = HashMap::new();
        for route in index.routes(Interest::All) {
            index.select(route, &[Interest::All], &mut selected);
        }
        assert_eq!(index.rows.len(), 1);
        assert!(selected.contains_key(&(account_id, DeviceId::from_bytes([9; 32]))));
    }
}

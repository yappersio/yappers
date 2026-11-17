//! One room's in-memory registration index (#170): accounts to their member
//! devices, the per-channel ALL set and the roles the registered accounts
//! hold. A message looks up only its mention refs, reply author and role
//! holders, never every registration of the room.

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomOperationId},
    space_wake::{SpaceWakeChannelState, SpaceWakeLevel},
};
use hub_store::SpaceWakeWakerRegistration;
use std::collections::{BTreeMap, BTreeSet};

/// Every registration one waker holds for one Space, indexed for the
/// per-message target lookup.
pub(crate) struct RoomRegistrationIndex {
    /// Each account's member-device rows, in the order the store returned.
    accounts: BTreeMap<AccountId, Vec<SpaceWakeWakerRegistration>>,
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
}

impl RoomRegistrationIndex {
    /// Indexes `rows`; `roles_of` names the roles each registered account
    /// holds now, read once when the index is built.
    pub(crate) fn build(
        rows: Vec<SpaceWakeWakerRegistration>,
        roles_of: impl Fn(AccountId) -> BTreeSet<RoomOperationId>,
    ) -> Self {
        let mut accounts: BTreeMap<AccountId, Vec<SpaceWakeWakerRegistration>> = BTreeMap::new();
        let mut all_overrides: BTreeMap<RoomChannelId, BTreeSet<AccountId>> = BTreeMap::new();
        let mut muted_overrides: BTreeMap<RoomChannelId, BTreeSet<AccountId>> = BTreeMap::new();
        let mut all_level = BTreeSet::new();
        let mut roles: BTreeMap<RoomOperationId, BTreeSet<AccountId>> = BTreeMap::new();
        for row in rows {
            let registration = &row.registration;
            if registration.level == SpaceWakeLevel::ALL {
                all_level.insert(row.account);
            }
            for choice in registration.channels.as_slice() {
                match choice.state {
                    SpaceWakeChannelState::ALL => {
                        all_overrides
                            .entry(choice.channel)
                            .or_default()
                            .insert(row.account);
                    }
                    SpaceWakeChannelState::MUTED => {
                        muted_overrides
                            .entry(choice.channel)
                            .or_default()
                            .insert(row.account);
                    }
                    // Unknown overrides are ignored, never a reason to skip a
                    // member this build does not understand.
                    _ => {}
                }
            }
            for role in roles_of(row.account) {
                roles.entry(role).or_default().insert(row.account);
            }
            accounts.entry(row.account).or_default().push(row);
        }
        Self {
            accounts,
            all_overrides,
            muted_overrides,
            all_level,
            roles,
            #[cfg(test)]
            examined: std::cell::Cell::new(0),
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
    /// override, or level ALL without a mute there.
    pub(crate) fn all_accounts(&self, channel: RoomChannelId) -> BTreeSet<AccountId> {
        let mut accounts = self
            .all_overrides
            .get(&channel)
            .cloned()
            .unwrap_or_default();
        let muted = self.muted_overrides.get(&channel);
        accounts.extend(
            self.all_level
                .iter()
                .copied()
                .filter(|account| muted.is_none_or(|muted| !muted.contains(account))),
        );
        accounts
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
            index.all_accounts(other),
            BTreeSet::from([account(1)]),
            "level ALL applies to every channel without an override"
        );
        assert!(
            index.all_accounts(channel).is_empty(),
            "the explicit mute removes the level-ALL account there"
        );
    }
}

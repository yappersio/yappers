//! Channel key epochs and their rotation when a member loses access (ADR
//! 0055 owner decision 20, plan slice S32).
//!
//! [`ScopedRoomUseCases::author_channel_epoch`] authors a channel's next
//! epoch: its first (`INITIAL`) for a channel that has none, else a
//! successor of its current one (`MEMBERSHIP_CHANGED`), under a fresh
//! random key the announcement commits to, sealed to every current device
//! of every current member holding effective access to the channel, as
//! writer-lane `KEYS_SEALED` operations in the author's own lane of the
//! channel, in the announcement's batch (ADR 0055 plan slice S46a). Every
//! new channel object is encrypted under the channel's current epoch and
//! binds its id, so what was written before a rotation stays readable to
//! the devices that hold that earlier epoch, and nothing written after it
//! is readable to a device that lost access, whatever ciphertext it
//! obtains.
//!
//! # When a channel rotates
//!
//! A channel needs a new epoch exactly when its current one reached an
//! account that no longer holds effective access there: some sealed key of
//! the epoch that counts (`super::index::counted_key_holders`) targets a
//! device of such an account ([`epoch_refresh`]). A `manage_channels` holder
//! announces an epoch for any reason, and one rotates in three places:
//!
//! - **A loss.** A loss batch authored by a `manage_channels` holder rotates
//!   every channel it reads that the loss leaves exposed -- and any an
//!   earlier, unrotated loss left exposed -- in the same atomic batch as the
//!   revocation, but only when the line's current epoch is older than ten
//!   minutes (`super::denial`). A
//!   later loss within that window stays lazy.
//! - **The sweep.** A device that admits a loss -- including one it authored
//!   itself -- sweeps the channels it touches a while later (`super::sweep`),
//!   rotating each one still exposed when it holds `manage_channels` there.
//! - **The send path, lazily.** A leave is authored by the leaver, which
//!   holds no `manage_channels` (the owner cannot leave), so nothing rotates
//!   with it, and neither does a kick or ban by a moderator whose roles give
//!   it `kick` or `ban` without `manage_channels` (ADR 0055 plan slice S33b).
//!   Instead every use case that encrypts new content in a channel
//!   -- a message, an edit, attachments -- first runs
//!   [`ScopedRoomUseCases::refresh_channel_epoch`] under the room lock, and
//!   a channel its state shows exposed is rotated right there by a
//!   `manage_channels` holder, before anything is encrypted. A reader without
//!   that bit writes under the epoch it already has and waits for a manager.
//!   So the first time such a device writes in
//!   a channel after it admitted a loss there, the loss is rotated away
//!   first -- after the device records, in that channel, every loss whose
//!   author could not (see `super::denial`, "Channels the author cannot
//!   see"). The hook sits in the send path rather than the session runtime
//!   because only the send path is sure to run before this device encrypts
//!   anything new, under the one lock that also keeps an admission from
//!   landing in between; a runtime hook would race the send it has to
//!   precede.
//!
//! The deep red-team round withdrew the reader-authored successor: a reader
//! cannot prove a complete seal set in governance, so a modified reader could
//! announce a random key with no grants and make the line unusable. Rotation
//! is again a `manage_channels` holder's alone. A manager whose device cannot
//! open the current epoch -- a peer's epoch it never received the key for --
//! rotates to a fresh epoch it can key before writing, so the line always
//! recovers. Readers simply wait for a manager's send or sweep.
//!
//! A deleted channel, and every channel of a deleted Space, never rotates or
//! reseals in any of these (ADR 0055 plan slice S41c, owner decision 71):
//! nothing is ever encrypted there again.
//!
//! # Concurrent rotations
//!
//! Two devices may rotate the same channel at once. The reducer admits both
//! epochs and keeps the higher-numbered one current, of equal numbers the
//! first one canonical order admits (see `hub_room::scoped_space`'s
//! "Channel key epochs"), so every device converges on it, and what each
//! device wrote under its own epoch stays readable, since each sealed its
//! epoch to every member it saw with access.
//! A device whose rotation lost reseals nothing it does not need to: the
//! refresh seals the current epoch only to an account that holds effective
//! access but no key for that epoch at all -- one the winning rotation did
//! not see, such as a member granted access concurrently -- and only when
//! this device holds that key itself.
//!
//! # History
//!
//! Who reads a channel's whole retained history -- every admitted epoch of
//! it -- is [`history_readers`] (ADR 0055 plan slice S35): the owner and
//! every Admin (owner decision 32), and every member whose history there is
//! `ALL_RETAINED` (`hub_room::GovernanceState::channel_history`), as the
//! Space's history policy gives a joiner by default. Such a reader is sealed
//! every retained epoch it lacks by the batch that gives it the channel --
//! a join's issuer ([`ScopedRoomUseCases::seal_open_channels`]), an access
//! grant ([`ScopedRoomUseCases::grant_channel_access_with_history`]), a role
//! assignment or an Admin appointment (`super::roles`) -- as far as that
//! batch's author can open each epoch
//! ([`ScopedRoomUseCases::seal_retained_epochs`]). An epoch its author could
//! not open is sealed by a `manage_channels` holder's next send there, which
//! reseals every retained epoch a history reader lacks after the current
//! epoch's own refresh, and by the sweep of any device that can open it. A
//! member reading from its join or grant on (`FROM_GRANT`) is sealed the
//! current epoch alone, exactly as before any rotation, and every later one
//! as a reader.
//!
//! # Devices (ADR 0055 plan slice S37e, owner decisions 65 and 66)
//!
//! Every rule above counts accounts. An account's devices change on their
//! own -- a device paired, recovered from the seed or revoked -- and each
//! such change reaches every device that learns the account's new authority
//! ([`super::registry::ScopedRoomRuntime::authority_changes`]), whose sweep
//! then checks that account's devices in every channel it reads
//! ([`ScopedRoomUseCases::seal_account_devices`]):
//!
//! - **Own devices** seal every epoch their account holds, and this device
//!   can open, to each active device of their account's current manifest no
//!   grant of it targets: a new sibling reads everything its account reads,
//!   and nothing more.
//! - **Other readers** seal the current epoch to each active device of the
//!   account that lacks it, and each epoch of the account's history there --
//!   every retained one when it reads the whole history, else the epoch its
//!   first counted key reached and every later one (audit 2026-12-10 HIGH-2)
//!   -- to each active device lacking it. Its own devices seal first: the
//!   other readers' sweep waits a while (`super::sweep`'s "Who seals a changed
//!   account's devices"), so a device still lacking a key then has no live
//!   sibling holding it -- a restore from the recovery words, whose lost
//!   devices stay active (audit 2026-12-10 HIGH-1, scenario C).
//! - **Any reader**, `manage_channels` or not (audit 2026-12-10 HIGH-1),
//!   seals those keys: a seal needs read access alone and its recipient opens
//!   it against the announcement's commitment, so a restored account in a
//!   Space no other `manage_channels` holder reaches -- its owner gone, or
//!   the owner itself restoring -- still regains its history. A member's seal
//!   counts for no other account (review finding 2), so a member takes the
//!   seals of every reader for held ([`EpochDeviceHolders::claimed`]) and
//!   ranks behind the `manage_channels` holders (`super::sweep`).
//! - **Rotation.** A `manage_channels` holder rotates a channel whose
//!   current epoch reached a device its account's governance shows revoked
//!   ([`reached_revoked_device`]): nothing written there from then on is
//!   readable to it. A device this device does not know yet is never taken
//!   for a revoked one.
//!
//! Seals and rotations only ever target the account's active devices as
//! this device knows them, so the account's entitlement never widens.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::{Arc, PoisonError},
};

use hub_core::{
    channel_epoch_key_grant::{CompactKeyGrantAad, KeyGrantor},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    key_bundle::KeyBundleEntry,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind, RoomScopedControlAction,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::{WireVersion, derive_encryption_key_id},
};
use hub_crypto::{
    ChannelEpochKey, DeviceKeyBundle, EntropySource, OsEntropy, derive_channel_epoch_key_commitment,
};
use hub_room::{
    AcceptedRoomAccountAuthority, GovernanceState, ScopedChannelHistory, ScopedChannelKeyEpoch,
};
use hub_store::{Store, room_scoped_owed_rotation::OwedRotationRow};

use super::{
    ScopedRoomError, ScopedRoomUseCases,
    authoring::{self, SealedEpochKey},
    governance, index,
    key_bundle::EpochSealing,
};

/// SEC-1: how long a channel must stay exposed before a non-manager's channel
/// read says a removed member may still read it.
pub(super) const REMOVED_MEMBER_NOTICE_AFTER_MS: u64 = 10 * 60 * 1_000;

/// SEC-1: how long after `now_ms` a notice first seen at `first_seen_ms` falls
/// due, for the watcher's timer.
pub(super) fn notice_wait_ms(first_seen_ms: u64, now_ms: u64) -> u64 {
    first_seen_ms
        .saturating_add(REMOVED_MEMBER_NOTICE_AFTER_MS)
        .saturating_sub(now_ms)
}

/// SEC-1: whether a non-manager's channel read should say that a removed
/// member may still read new messages in `channel_id`: the local account
/// lacks `manage_channels`, and this device first saw the channel's current
/// epoch exposed more than ten minutes ago. Reads one map entry, never the
/// store: the exposure scan that fills it runs in the room's watcher
/// ([`note_exposures`]). The age is this device's own memory, not a stored
/// admission time.
pub(super) fn removed_member_may_read(
    app: &Arc<crate::HubApp>,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> bool {
    let Some(now_ms) = super::session_runtime::current_time_ms() else {
        return false;
    };
    removed_member_may_read_at(app, state, channel_id, now_ms)
}

/// GOV-D01 PLUG-IN POINT (app side): whether `account` may rotate a key line
/// of `state` -- announce a channel key epoch -- and seal its keys to other
/// accounts. Every app path that decides who rotates, seals, pays an owed
/// rotation, sweeps or counts a seal asks this one function. It mirrors the
/// evaluator's single judge, `may_rotate_epoch` in
/// `hub-room/src/governance/rules.rs`; when GOV-D01's demotion judge lands,
/// both bodies change together and no caller does.
pub(super) fn may_rotate(state: &GovernanceState, account: AccountId) -> bool {
    state
        .permission_of(account)
        .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS))
}

/// [`removed_member_may_read`] at `now_ms`, for a caller that already read the
/// local clock and for tests.
pub(super) fn removed_member_may_read_at(
    app: &Arc<crate::HubApp>,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> bool {
    let Ok(local_account_id) = app.scoped_rooms().local_account_id() else {
        return false;
    };
    if may_rotate(state, local_account_id) {
        return false;
    }
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return false;
    };
    app.scoped_room_runtime
        .exposure_first_seen(state.room_id(), channel_id, current.epoch_id)
        .is_some_and(|first_seen_ms| {
            now_ms.saturating_sub(first_seen_ms) > REMOVED_MEMBER_NOTICE_AFTER_MS
        })
}

/// SEC-1: records, in this device's runtime, the first sight of every exposed
/// channel among `channels` and forgets every one no longer exposed. The
/// room's watcher runs this off the UI path on a device without
/// `manage_channels`, in its first pass and in every loss sweep, and returns
/// the earliest first-seen time a notice falls due from.
pub(super) fn note_exposures(
    app: &Arc<crate::HubApp>,
    state: &GovernanceState,
    channels: impl IntoIterator<Item = RoomChannelId>,
    now_ms: u64,
) -> Option<u64> {
    let mut earliest = None;
    for channel_id in channels {
        match epoch_refresh_with_bundles(app, state, channel_id) {
            Ok(EpochRefresh::Rotate) => {
                let Some(current) = state.channel_key_epoch(channel_id) else {
                    continue;
                };
                let first_seen_ms = app.scoped_room_runtime.note_exposure(
                    state.room_id(),
                    channel_id,
                    current.epoch_id,
                    now_ms,
                );
                earliest =
                    Some(earliest.map_or(first_seen_ms, |earlier: u64| earlier.min(first_seen_ms)));
            }
            Ok(_) => {
                app.scoped_room_runtime
                    .forget_exposure(state.room_id(), channel_id);
            }
            Err(error) => {
                tracing::warn!(
                    room = ?state.room_id(),
                    channel = ?channel_id,
                    ?error,
                    "scoped notice: an exposure could not be read; it waits for the next scan"
                );
            }
        }
    }
    earliest
}

/// What a channel's current epoch needs before this device encrypts
/// anything new under it (ADR 0055 plan slice S32; see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum EpochRefresh {
    /// Nothing: every account the epoch reached still holds access, and
    /// every account holding access holds a key for it -- or the channel
    /// has no epoch yet.
    Fresh,
    /// A new epoch: the current one reached a device of an account without
    /// effective access to the channel.
    Rotate,
    /// Seal the current epoch to these accounts, each under the membership
    /// incarnation it writes under (ADR 0055 plan slice S34b): they hold
    /// effective access but no key for the epoch.
    Reseal(Vec<(AccountId, RoomOperationId)>),
}

/// What `channel_id`'s current epoch needs in `state`, the room's
/// governance, with the sealed keys `store` holds, before anything new is
/// encrypted under it: [`EpochRefresh::Rotate`] once any sealed key of it
/// that counts targets an account without effective access there
/// ([`hub_room::GovernanceState::channel_lane_basis`]), else
/// [`EpochRefresh::Reseal`] for every current member with effective access
/// that no such key targets at all ([`unsealed_readers`]). Reads only stored
/// state and, for whom it reseals, this device's own marks
/// ([`governance::served_reader`]).
pub(super) fn epoch_refresh(
    app: &crate::HubApp,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<EpochRefresh, ScopedRoomError> {
    let store = app.store();
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return Ok(EpochRefresh::Fresh);
    };
    if current
        .audience
        .is_some_and(|b| !state.audience_active(b.root_id, b.audience_id))
    {
        return Ok(EpochRefresh::Rotate);
    }
    let holders = epoch_holders(store, state, current.epoch_id)?;
    let bound = current.audience.is_some();
    let exposed = holders.iter().any(|account_id| {
        state.channel_lane_basis(channel_id, *account_id).is_none()
            && !(bound && state.left_open_space_by_choice(*account_id))
    });
    if exposed {
        return Ok(EpochRefresh::Rotate);
    }
    let unsealed = readers_without_key(app, state, channel_id, &holders)?;
    Ok(if unsealed.is_empty() {
        EpochRefresh::Fresh
    } else {
        EpochRefresh::Reseal(unsealed)
    })
}

/// Every current member with effective access to `channel_id` in `state`
/// that no sealed key of the channel's current epoch that counts targets,
/// each under the membership incarnation it writes under (ADR 0055 plan
/// slice S34d): whom a new access grant's batch, or a join's issuer, seals
/// that epoch to. Empty for a channel with no epoch yet.
pub(super) fn unsealed_readers(
    app: &crate::HubApp,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<Vec<(AccountId, RoomOperationId)>, ScopedRoomError> {
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return Ok(Vec::new());
    };
    let holders = epoch_holders(app.store(), state, current.epoch_id)?;
    readers_without_key(app, state, channel_id, &holders)
}

/// Every current member of `state` that reads `channel_id`'s whole retained
/// history, every admitted epoch of it, each under the membership
/// incarnation it reads the channel under (ADR 0055 owner decision 32, plan
/// slice S35; see [`reads_whole_history`]): the owner, every effective Admin
/// and every member whose history there is `ALL_RETAINED`
/// ([`ScopedRoomUseCases::seal_retained_epochs`]), save one this device
/// serves no key ([`governance::served_reader`]).
pub(super) fn history_readers(
    app: &crate::HubApp,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<Vec<(AccountId, RoomOperationId)>, ScopedRoomError> {
    let marks = governance::marks(app, state.room_id())?;
    Ok(served(
        &marks,
        state,
        channel_id,
        state
            .members()
            .map(|(account_id, _)| account_id)
            .filter(|account_id| reads_whole_history(state, *account_id, channel_id)),
    ))
}

/// Whether `account_id` reads `channel_id`'s whole retained history in
/// `state` (ADR 0055 plan slice S35,
/// `hub_room::GovernanceState::channel_history`).
pub(super) fn reads_whole_history(
    state: &GovernanceState,
    account_id: AccountId,
    channel_id: RoomChannelId,
) -> bool {
    state.channel_history(account_id, channel_id) == Some(ScopedChannelHistory::AllRetained)
}

/// ADR 0055 plan slice S37e: every epoch of `channel_id` in `state` the
/// active devices of `recipient`'s account lack and are owed (see the module
/// doc's "Devices"), by the grants in `holders`; empty when the account does
/// not read the channel or lacks nothing. Reads no key. For another account
/// an epoch is owed when some active device lacks it and it is the current
/// one or of the account's history: every one for a whole-history reader,
/// else from the first epoch the account holds a counted key of, on any of
/// its devices, revoked ones included (audit 2026-12-10 HIGH-1 and HIGH-2).
pub(super) fn account_devices_lacking(
    state: &GovernanceState,
    channel_id: RoomChannelId,
    recipient: &AcceptedRoomAccountAuthority,
    own: bool,
    holders: &EpochDeviceHolders,
) -> Vec<ChannelKeyEpochId> {
    let account_id = recipient.account_id();
    if state.channel_lane_basis(channel_id, account_id).is_none() {
        return Vec::new();
    }
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return Vec::new();
    };
    let devices = AccountDevices::of(recipient);
    let whole_history = reads_whole_history(state, account_id, channel_id);
    let history_from = holders.first_held(account_id);
    state
        .channel_key_epochs(channel_id)
        .filter(|epoch| {
            let holding = holders.devices(epoch.epoch_id, account_id);
            !devices.active.iter().all(|key| holding.contains(key))
                && (own
                    || epoch.epoch_id == current.epoch_id
                    || whole_history
                    || history_from.is_some_and(|first| epoch.epoch >= first))
        })
        .map(|epoch| epoch.epoch_id)
        .collect()
}

/// Every account a sealed key of `epoch_id` that counts in `state` targets
/// (ADR 0055 plan slice S46a), from the epoch's key-grant rows alone
/// ([`index::counted_key_holders`]).
fn epoch_holders(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> Result<BTreeSet<AccountId>, ScopedRoomError> {
    #[cfg(test)]
    note_key_refresh_read();
    Ok(index::counted_key_holders(store, state, epoch_id)?
        .into_iter()
        .map(|(account_id, _, _)| account_id)
        .collect())
}

/// Every current member with effective access to `channel_id` outside
/// `holders`, under the membership incarnation it writes under, save one
/// this device serves no key ([`governance::served_reader`]).
fn readers_without_key(
    app: &crate::HubApp,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    holders: &BTreeSet<AccountId>,
) -> Result<Vec<(AccountId, RoomOperationId)>, ScopedRoomError> {
    let marks = governance::marks(app, state.room_id())?;
    Ok(served(
        &marks,
        state,
        channel_id,
        state
            .members()
            .map(|(account_id, _)| account_id)
            .filter(|account_id| !holders.contains(account_id)),
    ))
}

/// Of `accounts`, each with access to `channel_id` now, under the membership
/// incarnation it writes under, save one this device serves no key by
/// `marks` ([`governance::served_reader`]): no store read per reader.
fn served(
    marks: &BTreeSet<RoomOperationId>,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    accounts: impl IntoIterator<Item = AccountId>,
) -> Vec<(AccountId, RoomOperationId)> {
    accounts
        .into_iter()
        .filter(|account_id| governance::served_reader(marks, state, channel_id, *account_id))
        .filter_map(|account_id| {
            Some((
                account_id,
                state.channel_lane_basis(channel_id, account_id)?,
            ))
        })
        .collect()
}

/// ADR 0055 plan slice S37e: one account's devices by the authority this
/// device holds for it -- the active ones of its current manifest a peer
/// serves (P-DEVICE-CAP: at most five, its most recently authorized), and
/// every one its governance knows but holds inactive, a revoked device above
/// all.
pub(super) struct AccountDevices {
    pub(super) active: BTreeSet<(DeviceId, u32)>,
    pub(super) inactive: BTreeSet<(DeviceId, u32)>,
}

impl AccountDevices {
    pub(super) fn of(authority: &AcceptedRoomAccountAuthority) -> Self {
        let active: BTreeSet<(DeviceId, u32)> = served_devices(authority)
            .iter()
            .map(|entry| (entry.device_id, entry.device_generation))
            .collect();
        let inactive = authority
            .governance()
            .reduction()
            .devices
            .iter()
            .flat_map(|device| {
                device
                    .generations
                    .iter()
                    .filter(|generation| !generation.active)
                    .map(|generation| (device.device_id, generation.device_generation))
            })
            .filter(|key| !active.contains(key))
            .collect();
        Self { active, inactive }
    }
}

/// ADR 0055 plan slice S37e: every device each account holds each epoch of
/// one channel on, by the sealed keys that count -- gathered in one pass
/// over the channel's grants, so a sweep checking many accounts reads them
/// once per channel.
pub(super) struct EpochDeviceHolders {
    holders: BTreeMap<(ChannelKeyEpochId, AccountId), BTreeSet<(DeviceId, u32)>>,
    /// Audit 2026-12-10 HIGH-2: the lowest number among the channel's epochs
    /// each account holds a counted key of, on any device, revoked ones
    /// included: where its history there starts.
    first: BTreeMap<AccountId, u32>,
    none: BTreeSet<(DeviceId, u32)>,
}

impl EpochDeviceHolders {
    /// Every grant that counts in `state` of every epoch of `channel_id`,
    /// from the key-grant rows alone ([`index::counted_key_holders`]).
    pub(super) fn of(
        store: &Store,
        state: &GovernanceState,
        channel_id: RoomChannelId,
    ) -> Result<Self, ScopedRoomError> {
        let mut holders = Self::empty();
        for epoch in state.channel_key_epochs(channel_id) {
            for (account_id, device_id, generation) in
                index::counted_key_holders(store, state, epoch.epoch_id)?
            {
                holders.insert(epoch, account_id, (device_id, generation), true);
            }
        }
        Ok(holders)
    }

    /// Audit 2026-12-10 HIGH-1: [`Self::of`] with the keys a member reading
    /// `channel_id` sealed taken for held too ([`index::claimed_key_holders`]):
    /// what a sweep without `manage_channels` seals another account's devices
    /// against, so that once one member's seal reached a device no other
    /// member seals it again. Only counted keys say where an account's
    /// history starts ([`Self::first_held`]).
    pub(super) fn claimed(
        store: &Store,
        state: &GovernanceState,
        channel_id: RoomChannelId,
    ) -> Result<Self, ScopedRoomError> {
        let mut holders = Self::empty();
        for epoch in state.channel_key_epochs(channel_id) {
            for (account_id, device_id, generation, counts) in
                index::claimed_key_holders(store, state, epoch.epoch_id, channel_id)?
            {
                holders.insert(epoch, account_id, (device_id, generation), counts);
            }
        }
        Ok(holders)
    }

    fn empty() -> Self {
        Self {
            holders: BTreeMap::new(),
            first: BTreeMap::new(),
            none: BTreeSet::new(),
        }
    }

    fn insert(
        &mut self,
        epoch: &ScopedChannelKeyEpoch,
        account_id: AccountId,
        device: (DeviceId, u32),
        counts: bool,
    ) {
        self.holders
            .entry((epoch.epoch_id, account_id))
            .or_default()
            .insert(device);
        if counts {
            self.first
                .entry(account_id)
                .and_modify(|first| *first = (*first).min(epoch.epoch))
                .or_insert(epoch.epoch);
        }
    }

    /// Audit 2026-12-10 HIGH-2: the lowest number among the channel's epochs
    /// `account_id` holds a counted key of, on any device; `None` for none.
    pub(super) fn first_held(&self, account_id: AccountId) -> Option<u32> {
        self.first.get(&account_id).copied()
    }

    /// A reader only needs its own bounded device set; other accounts' holder rows are irrelevant.
    pub(super) fn own(
        store: &Store,
        state: &GovernanceState,
        channel: RoomChannelId,
        author: &AcceptedRoomAccountAuthority,
    ) -> Result<Self, ScopedRoomError> {
        let mut holders = Self::empty();
        let account = author.account_id();
        for epoch in state.channel_key_epochs(channel) {
            for device in served_devices(author) {
                for grant in
                    index::counted_key_grants(store, state, epoch.epoch_id, Some(device.device_id))?
                {
                    let grantor = grant.grant.grantor_account_id();
                    let seal = grant
                        .key
                        .get(64..96)
                        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                        .map(RoomOperationId::from_bytes)
                        .ok_or(hub_store::StoreError::Corrupt("scoped own grant key"))?;
                    if grant.target_account_id == account
                        && grant.target_device_generation == device.device_generation
                        && (grantor == account || may_rotate(state, grantor))
                        && !super::key_wanted::is_disowned(
                            store,
                            epoch.epoch_id,
                            device.device_id,
                            device.device_generation,
                            seal,
                        )?
                    {
                        holders.insert(
                            epoch,
                            account,
                            (device.device_id, device.device_generation),
                            true,
                        );
                    }
                }
            }
        }
        Ok(holders)
    }

    /// Every device of `account_id` a sealed key of `epoch_id` targets.
    pub(super) fn devices(
        &self,
        epoch_id: ChannelKeyEpochId,
        account_id: AccountId,
    ) -> &BTreeSet<(DeviceId, u32)> {
        self.holders
            .get(&(epoch_id, account_id))
            .unwrap_or(&self.none)
    }
}

/// ADR 0055 plan slice S37e, owner decision 66: whether `channel_id`'s current
/// epoch in `state` reached a device of `account_id` that `devices`, its
/// account's devices by this device, holds inactive -- revoked: the channel
/// then rotates. `holders` are the channel's grants in `state`. A device this
/// device does not know at all is never taken for one.
pub(super) fn reached_revoked_device(
    state: &GovernanceState,
    channel_id: RoomChannelId,
    account_id: AccountId,
    devices: &AccountDevices,
    holders: &EpochDeviceHolders,
) -> bool {
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return false;
    };
    holders
        .devices(current.epoch_id, account_id)
        .iter()
        .any(|key| devices.inactive.contains(key))
}

/// One channel epoch this device just authored, not committed yet: the
/// announcement and the operations sealing it, in dependency order, and the
/// new epoch's id and key -- the key to cache once the batch commits.
pub(super) struct AuthoredChannelEpoch {
    pub(super) operations: Vec<SignedRoomScopedOperation>,
    pub(super) epoch_id: ChannelKeyEpochId,
    pub(super) epoch_key: ChannelEpochKey,
}

/// External review round 4, finding 3: what the account authorities an
/// off-lock rotation seals against were, read before the sealing: the stamp
/// of the local account's own authority, and per member the stamp of the
/// authority this device stores and the commitment of any it holds only in
/// memory (`ScopedRoomRuntime::registered`). Any of them moving -- a device
/// added or revoked, an authority first learned -- is what a rotation seals
/// to without changing the room's governance.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AuthorityWitness {
    local: hub_store::RoomAccountAuthorityStamp,
    peers: Vec<AccountId>,
    stamps: Vec<hub_store::RoomAccountAuthorityStamp>,
    registered: Vec<Option<hub_core::manifest_authority::ManifestAuthorityCommitment>>,
}

/// A channel epoch [`ScopedRoomUseCases::seal_channel_epoch`] sealed, not
/// yet announced.
pub(super) struct SealedChannelEpoch {
    channel_id: RoomChannelId,
    epoch: u32,
    epoch_id: ChannelKeyEpochId,
    epoch_key: ChannelEpochKey,
    action: ChannelKeyEpochAnnouncementAction,
    audience: Option<super::audience_keys::SealedAudienceEpoch>,
    grants: Vec<SealedEpochKey>,
    missing_authority: Vec<AccountId>,
    bundle: Option<hub_core::key_bundle::KeyBundle>,
    /// Its bundle's parts are written, unlisted.
    staged: bool,
    bundles: bool,
}

impl SealedChannelEpoch {
    /// The hashes of the bundles whose parts the sealing staged: what a
    /// rotation that does not commit deletes.
    pub(super) fn staged_bundles(&self) -> Vec<[u8; 32]> {
        let own = self
            .bundle
            .as_ref()
            .filter(|_| self.staged)
            .map(|bundle| hub_core::key_bundle::derive_key_bundle_hash(&bundle.header_bytes));
        own.into_iter()
            .chain(
                self.audience
                    .as_ref()
                    .and_then(|audience| audience.staged_bundle()),
            )
            .collect()
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: the phases a rotation's locked part spent its time on, on this thread.
    static LOCKED_PHASES: std::cell::RefCell<Vec<(&'static str, std::time::Duration)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `work`, the locked part's phase `phase`; a test reads the phases back
/// ([`take_locked_phases_for_test`]) to see where the room lock's time goes.
#[cfg_attr(not(test), allow(unused_variables))]
pub(super) fn locked_phase<T>(phase: &'static str, work: impl FnOnce() -> T) -> T {
    #[cfg(test)]
    let started = std::time::Instant::now();
    let result = work();
    #[cfg(test)]
    LOCKED_PHASES.with(|phases| phases.borrow_mut().push((phase, started.elapsed())));
    result
}

#[cfg(test)]
pub(super) fn take_locked_phases_for_test() -> Vec<(&'static str, std::time::Duration)> {
    LOCKED_PHASES.with(|phases| std::mem::take(&mut *phases.borrow_mut()))
}

#[cfg(test)]
thread_local! {
    /// Test-only: runs on this thread between an off-lock rotation's sealing
    /// and its commit, as another task's admission would.
    static BEFORE_OFF_LOCK_COMMIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

#[cfg(test)]
pub(super) fn set_before_off_lock_commit_for_test(hook: impl FnOnce() + 'static) {
    BEFORE_OFF_LOCK_COMMIT.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
fn run_before_off_lock_commit_for_test() {
    if let Some(hook) = BEFORE_OFF_LOCK_COMMIT.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

impl ScopedRoomUseCases {
    /// Authors `channel_id`'s next epoch (see the module doc) as `author`'s
    /// `device`: its first, reason `INITIAL`, when `state` holds none, else
    /// the successor of its current one, reason `MEMBERSHIP_CHANGED`, one
    /// number higher. The announcement commits to the fresh key
    /// ([`derive_channel_epoch_key_commitment`], ADR 0055 plan slice S46a),
    /// which is sealed to every current device of every member holding
    /// effective access in `state`, under the membership incarnation it
    /// writes under, the author's own included, as `KEYS_SEALED` operations
    /// in the author's own lane of the channel
    /// ([`authoring::author_keys_sealed_operations`]); a member whose
    /// authority this device cannot resolve is sealed nothing now, and
    /// [`Self::refresh_channel_epoch`] seals the epoch to it once this device
    /// can.
    ///
    /// `context` holds every uncommitted operation of the same batch, the
    /// ones this epoch rests on among them, in dependency order -- a denial
    /// among them -- and `state` must be the
    /// room's governance with them (`super::governance::state` once they are
    /// signed). The announcement continues this device's chain in the
    /// channel scope after its last operation there
    /// (`super::governance::sign`). The caller commits
    /// [`AuthoredChannelEpoch::operations`] after `context` in one batch,
    /// then caches the key.
    pub(super) fn author_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        context: &[SignedRoomScopedOperation],
        now_ms: u64,
    ) -> Result<AuthoredChannelEpoch, ScopedRoomError> {
        self.author_channel_epoch_with_bundles(
            device,
            author,
            state,
            channel_id,
            context,
            now_ms,
            super::key_bundle::BUNDLE_ROTATIONS_ENABLED,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Epoch authoring binds current authority, channel, pending context and explicit bundle publication policy."
    )]
    pub(super) fn author_channel_epoch_with_bundles(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        context: &[SignedRoomScopedOperation],
        now_ms: u64,
        bundles: bool,
    ) -> Result<AuthoredChannelEpoch, ScopedRoomError> {
        let sealed =
            self.seal_channel_epoch(device, author, state, channel_id, context, bundles)?;
        self.finish_channel_epoch(device, author, state, sealed, context, now_ms)
    }

    /// [`Self::author_channel_epoch_with_bundles`]'s part that needs no room
    /// lock: the new epoch and its key, sealed to every reader's served
    /// devices -- for a public channel, the Space's new audience root
    /// ([`Self::seal_audience_epoch`]) -- and assembled as a bundle above a
    /// small one. It reads `state` and the store and writes nothing but the
    /// key caches: the per-member and per-device work of a rotation, which
    /// [`Self::rotate_channel_epoch_off_lock`] runs with no lock held.
    pub(super) fn seal_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        context: &[SignedRoomScopedOperation],
        bundles: bool,
    ) -> Result<SealedChannelEpoch, ScopedRoomError> {
        let room_id = state.room_id();
        let account_id = author.account_id();

        let mut entropy = OsEntropy;
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        // A successor of the last possible number keeps that number, which
        // the room's governance refuses (`InvalidChannelKeyEpochContext`)
        // below.
        let (epoch, reason, previous_epoch_id) = match state.channel_key_epoch(channel_id) {
            Some(current) => (
                current.epoch.saturating_add(1),
                ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED,
                Some(current.epoch_id),
            ),
            None => (1, ChannelKeyEpochReasonKind::INITIAL, None),
        };
        let mut epoch_body = ChannelKeyEpochIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            epoch,
            issuer_account_id: account_id,
            issuer_device_id: device.device_id(),
            issuer_device_generation: device.generation(),
            nonce,
            previous_epoch_id,
            // A placeholder until the key is known; key derivation ignores it.
            key_commitment: [1; 32],
        };
        // A public channel rotates the Space's audience root; a private
        // channel's own epoch can travel as a bundle.
        let audience = self.seal_audience_epoch(device, state, &epoch_body, context, true)?;
        let epoch_key = match &audience {
            Some(sealed) => {
                let material = sealed.material();
                material.key.channel_key(&material.root, &epoch_body)?
            }
            None => ChannelEpochKey::generate(&mut entropy)?,
        };
        epoch_body.key_commitment = derive_channel_epoch_key_commitment(&epoch_key);
        let epoch_id = derive_channel_key_epoch_id(&epoch_body)?;
        let mut action = ChannelKeyEpochAnnouncementAction {
            version: WireVersion::new(),
            epoch: epoch_body,
            reason,
            ext: Default::default(),
        };
        if let Some(sealed) = &audience {
            action.ext.history = sealed.material().channel_history(&epoch_body)?;
            return Ok(SealedChannelEpoch {
                channel_id,
                epoch,
                epoch_id,
                epoch_key,
                action,
                audience,
                grants: Vec::new(),
                missing_authority: Vec::new(),
                bundle: None,
                staged: false,
                bundles,
            });
        }

        let mut grants = Vec::new();
        let mut missing_authority = Vec::new();
        let marks = governance::marks(&self.app, room_id)?;
        for (member_account_id, _) in state.members() {
            let Some(membership) = state.channel_lane_basis(channel_id, member_account_id) else {
                continue;
            };
            if !governance::served_reader(&marks, state, channel_id, member_account_id) {
                continue;
            }
            let member = match self.resolve_authority(room_id, member_account_id) {
                Ok(member) => member,
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
                    missing_authority.push(member_account_id);
                    continue;
                }
                Err(other) => return Err(other),
            };
            grants.extend(seal_epoch_to_account(
                device, author, epoch_id, &epoch_key, &member, membership,
            )?);
        }
        let bundle = if bundles && grants.len() > 64 {
            let bundle = hub_core::key_bundle::KeyBundle::assemble(
                hub_core::key_bundle::KeyBundleIdentity {
                    room_id,
                    line_id: channel_id,
                    epoch_id,
                    sealer: KeyGrantor {
                        account_id,
                        device_id: device.device_id(),
                        device_generation: device.generation(),
                        manifest_id: author.current_manifest().manifest_id,
                    },
                },
                std::mem::take(&mut grants)
                    .into_iter()
                    .map(|grant| grant.entry)
                    .collect(),
            )
            .map_err(|_| ScopedRoomError::Rejected(hub_room::ScopedRejectReason::InvalidPayload))?;
            action.ext.key_bundle = Some(bundle.commitment().map_err(|_| {
                ScopedRoomError::Rejected(hub_room::ScopedRejectReason::InvalidPayload)
            })?);
            Some(bundle)
        } else {
            None
        };
        // The bundle's bulk, its parts, is written here, unlisted; the locked
        // part lists it (`finish_channel_epoch`).
        let staged = match &bundle {
            Some(bundle) => self.app.store().stage_room_scoped_key_bundle_parts(
                bundle,
                super::key_bundle_holders::held_bundle_budget(state, channel_id),
            )?,
            None => false,
        };
        Ok(SealedChannelEpoch {
            channel_id,
            epoch,
            epoch_id,
            epoch_key,
            action,
            audience: None,
            grants,
            missing_authority,
            bundle,
            staged,
            bundles,
        })
    }

    /// [`Self::author_channel_epoch_with_bundles`]'s part under the room
    /// lock: what [`Self::seal_channel_epoch`] sealed against `state`, its
    /// announcements signed after `context`, its staged bundle held for the
    /// commit that carries its announcement (`governance::hold_bundle_listing`:
    /// listed in that commit's own write, so a commit that does not land
    /// lists nothing) or its seals authored. One signature per operation.
    pub(super) fn finish_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        sealed: SealedChannelEpoch,
        context: &[SignedRoomScopedOperation],
        now_ms: u64,
    ) -> Result<AuthoredChannelEpoch, ScopedRoomError> {
        let SealedChannelEpoch {
            channel_id,
            epoch,
            epoch_id,
            epoch_key,
            mut action,
            audience,
            grants,
            missing_authority,
            bundle,
            staged,
            bundles,
        } = sealed;
        let room_id = state.room_id();
        let channel = authoring::channel_scope(room_id, channel_id);
        if let Some(sealed) = audience {
            let material = self.finish_audience_epoch(device, state, sealed, context, now_ms)?;
            action.ext.audience = Some(material.binding);
            let control = RoomScopedControlAction::channel_key_epoch(&action)?;
            let mut batch = context.to_vec();
            batch.extend(material.operations.clone());
            let announcement = locked_phase("sign_channel", || {
                governance::sign(&self.app, device, channel, author, &control, &batch, now_ms)
            })?;
            let mut operations = material.operations;
            operations.push(announcement);
            return Ok(AuthoredChannelEpoch {
                operations,
                epoch_id,
                epoch_key,
            });
        }

        // Review R4/R5: a reader whose authority this device does not hold
        // yet is sealed later, never a reason to hold the rotation. Inline
        // seals find it unsealed by their own rows; a bundle names who it
        // holds only in its header, so its skipped readers are kept as owed
        // ([`note_skipped`]).
        if bundles {
            note_skipped(self.app.store(), epoch_id, &missing_authority)?;
        }
        if let Some(bundle) = bundle {
            let control = RoomScopedControlAction::channel_key_epoch(&action)?;
            let announcement = governance::sign(
                &self.app, device, channel, author, &control, context, now_ms,
            )?;
            // Derived HPKE ciphertext custody, never governance authority.
            if staged {
                governance::hold_bundle_listing(
                    &self.app,
                    room_id,
                    announcement.unsigned.operation_id,
                    hub_store::KeyBundleListing::of(
                        room_id,
                        channel_id,
                        &bundle,
                        u64::from(epoch),
                        super::key_bundle_holders::held_bundle_budget(state, channel_id),
                    ),
                )?;
            }
            if let Some(index) = bundle.header.chunk_for(device.device_id()) {
                let chunk = hub_core::codec::decode_canonical_body::<
                    hub_core::key_bundle::KeyBundleChunk,
                >(&bundle.chunks[index])?;
                if let Some(part) = super::key_bundle::own_part(
                    &bundle.header,
                    &chunk,
                    index,
                    &bundle.chunks[index],
                    device.device_id(),
                ) {
                    self.app
                        .store()
                        .put_room_scoped_key_part(room_id, channel_id, epoch_id, &part)?;
                }
            }
            return Ok(AuthoredChannelEpoch {
                operations: vec![announcement],
                epoch_id,
                epoch_key,
            });
        }
        let control = RoomScopedControlAction::channel_key_epoch(&action)?;
        let announcement = governance::sign(
            &self.app, device, channel, author, &control, context, now_ms,
        )?;
        let mut batch = context.to_vec();
        batch.push(announcement.clone());
        let sealed = authoring::author_keys_sealed_operations_with_root(
            &self.app, device, author, state, channel_id, &batch, grants, now_ms, None,
        )?;
        let mut operations = Vec::with_capacity(1 + sealed.len());
        operations.push(announcement);
        operations.extend(sealed);
        Ok(AuthoredChannelEpoch {
            operations,
            epoch_id,
            epoch_key,
        })
    }

    /// External review (perf #1): `channel_id`'s due rotation with its
    /// per-member sealing off the room lock. The epoch is sealed against the
    /// room's governance as read now, with no lock held; the lock is taken
    /// only to sign and commit, and only while that governance is still the
    /// room's -- the very snapshot, so nothing a seal rests on (members,
    /// access, policy) moved meanwhile. When it moved, nothing is committed
    /// and `Ok(false)` leaves the rotation to the caller's own locked path.
    /// Admissions and sends of the room wait for the commit only, never for
    /// the sealing.
    pub(super) fn rotate_channel_epoch_off_lock(
        &self,
        device: &DeviceKeyBundle,
        state: &Arc<GovernanceState>,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let room_id = state.room_id();
        // Read before the sealing: an authority that moves after this read
        // fails the comparison under the lock, whatever the sealing saw.
        let witness = self.authority_witness(state)?;
        let author = self.local_account_authority(room_id)?;
        let sealed = self.seal_channel_epoch(
            device,
            &author,
            state,
            channel_id,
            &[],
            super::key_bundle::BUNDLE_ROTATIONS_ENABLED,
        )?;
        #[cfg(test)]
        run_before_off_lock_commit_for_test();
        let staged = sealed.staged_bundles();
        let mut stale = Vec::new();
        let committed = self.commit_sealed_channel_epoch(
            device, &author, state, &witness, sealed, now_ms, &mut stale,
        );
        // Off the lock again: what the listing pushed out, and, when nothing
        // committed, the staged parts no line will ever list.
        if !matches!(committed, Ok(true)) {
            stale.extend(staged);
        }
        if let Err(error) = self.app.store().delete_room_scoped_key_bundle_parts(&stale) {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped rotation: unlisted bundle parts wait for the next open"
            );
        }
        committed
    }

    /// [`Self::rotate_channel_epoch_off_lock`]'s locked part: under the room
    /// lock, `sealed` finished and committed while `state` is still the
    /// room's governance; `Ok(false)`, nothing written, once it is not.
    #[expect(
        clippy::too_many_arguments,
        reason = "The locked part takes the sealed epoch with the snapshot and witness it was sealed against."
    )]
    fn commit_sealed_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        author: &Arc<AcceptedRoomAccountAuthority>,
        state: &Arc<GovernanceState>,
        witness: &AuthorityWitness,
        sealed: SealedChannelEpoch,
        now_ms: u64,
        stale: &mut Vec<[u8; 32]>,
    ) -> Result<bool, ScopedRoomError> {
        let room_id = state.room_id();
        let owner = self.room_owner(room_id)?;
        let _guard = locked_phase("lock_wait", || {
            owner.lock().unwrap_or_else(PoisonError::into_inner)
        });
        if !Arc::ptr_eq(state, &governance::state(&self.app, room_id)?) {
            return Ok(false);
        }
        // External review round 4, finding 3: a device added or revoked moves
        // an account's authority, not the room's governance. Every member's
        // authority, and the author's own, must be what it was before the
        // sealing, or the seals may reach a revoked device or miss a new one.
        if locked_phase("authority_witness", || self.authority_witness(state))? != *witness {
            return Ok(false);
        }
        let epoch = self.finish_channel_epoch(device, author, state, sealed, &[], now_ms)?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), Arc::clone(author));
        // The staged bundle is listed in this commit's own write; the parts of
        // what that listing pushed out are deleted after the lock.
        stale.extend(locked_phase("commit", || {
            self.commit_operations_keeping_stale_bundles(room_id, epoch.operations, &authorities)
        })?);
        self.app
            .scoped_room_runtime
            .cache_channel_epoch_key(epoch.epoch_id, epoch.epoch_key);
        Ok(true)
    }

    /// What every member's account authority in `state` is now, and the
    /// local account's own (see [`AuthorityWitness`]): one store snapshot of
    /// the stamps and one read of the registered authorities.
    pub(super) fn authority_witness(
        &self,
        state: &GovernanceState,
    ) -> Result<AuthorityWitness, ScopedRoomError> {
        let room_id = state.room_id();
        let local_account_id = self.local_account_id()?;
        let peers: Vec<AccountId> = state
            .members()
            .map(|(account_id, _)| account_id)
            .filter(|account_id| *account_id != local_account_id)
            .collect();
        let store = self.app.store();
        let stamps = store.peer_account_authority_stamps(local_account_id, &peers)?;
        let registered = self
            .app
            .scoped_room_runtime
            .registered_commitments(room_id, &peers);
        Ok(AuthorityWitness {
            local: store.local_account_authority_stamp(local_account_id)?,
            peers,
            stamps,
            registered,
        })
    }

    /// The send path's rotation, before it takes the room lock: when
    /// `channel_id` owes a due rotation under the governance read now, it is
    /// paid off the lock ([`Self::rotate_channel_epoch_off_lock`]), so the
    /// locked refresh that follows finds the channel fresh. Anything else --
    /// a reader, a complete channel, a rotation not due, governance that
    /// moved, an error -- is left to that locked refresh, which decides as
    /// before.
    pub(super) fn pay_due_rotation_before_lock(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) {
        let rotate = || -> Result<(), ScopedRoomError> {
            let state = governance::state(&self.app, room_id)?;
            if state.is_archived()
                || state.is_channel_archived(channel_id)
                || !may_rotate(&state, self.local_account_id()?)
                || self
                    .app
                    .scoped_room_runtime
                    .channel_keys_complete(room_id, channel_id, &state)
            {
                return Ok(());
            }
            if epoch_refresh_with_bundles(&self.app, &state, channel_id)? == EpochRefresh::Rotate
                && super::denial::line_rotation_due_for(&state, channel_id, now_ms)
            {
                self.rotate_channel_epoch_off_lock(device, &state, channel_id, now_ms)?;
            }
            Ok(())
        };
        if let Err(error) = rotate() {
            tracing::debug!(
                room = ?room_id,
                channel = ?channel_id,
                ?error,
                "scoped rotation: the unlocked pass left the rotation to the locked refresh"
            );
        }
    }

    /// The send path's rotation hook (see the module doc): before `device`
    /// encrypts anything new in `channel_id`, a channel whose current epoch
    /// reached an account without access gets a new epoch, and one whose
    /// current epoch a member with access holds no key for gets that key
    /// sealed to it -- either committed in its own batch, before the caller
    /// reads the channel's current epoch. Then every retained epoch a reader
    /// of the channel's whole history lacks is sealed to it
    /// ([`Self::reseal_channel_history`], ADR 0055 plan slice S35), in a
    /// batch of its own.
    ///
    /// A local account without `manage_channels` authors nothing and costs
    /// one state read: readers wait for a manager's send or sweep. A manager
    /// whose device cannot open the current epoch -- one a peer announced but
    /// did not seal to it -- rotates to a fresh epoch it can key before
    /// writing, so a key line nobody honest can use always recovers. Neither
    /// path does anything for a deleted channel or Space (ADR 0055 plan slice
    /// S41c). The caller holds the room lock, so nothing is admitted between
    /// this refresh and the write it precedes.
    pub(super) fn refresh_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        self.refresh_channel_keys(device, room_id, channel_id, now_ms, Rotation::Allowed)
    }

    /// [`Self::refresh_channel_epoch`], rotating only when `rotation` allows
    /// it: a member's `KeyWanted` reseals and never rotates (review R2).
    fn refresh_channel_keys(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
        rotation: Rotation,
    ) -> Result<(), ScopedRoomError> {
        let mut state = governance::state(&self.app, room_id)?;
        let manages_channels = may_rotate(&state, self.local_account_id()?);
        let deleted = state.is_archived() || state.is_channel_archived(channel_id);
        if deleted {
            return Ok(());
        }
        if !manages_channels {
            return Ok(());
        }
        // P-SPACE-SCALE SS5: a channel found complete under this governance and these seals
        // costs nothing more.
        let runtime = &self.app.scoped_room_runtime;
        if runtime.channel_keys_complete(room_id, channel_id, &state) {
            return Ok(());
        }
        // A manager that cannot open the current epoch rotates to one it can:
        // a peer's epoch sealed to no one else must not brick the line. Only
        // once the epoch is older than the coalescing window (review R2): a
        // bundle part not fetched yet, or a seal still in flight, is no
        // reason to rotate, and two managers fetching their parts must not
        // rotate each other in turn. This check runs only when the channel's
        // keys are not complete, so a repeated send under complete keys costs
        // no key read.
        if rotation == Rotation::Allowed
            && let Some(current) = state.channel_key_epoch(channel_id)
            && super::denial::line_rotation_due_for(&state, channel_id, now_ms)
            && self
                .resolve_channel_epoch_key(room_id, channel_id, device, current.epoch_id)?
                .is_none()
        {
            self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
            state = governance::state(&self.app, room_id)?;
        }
        let seal_generation = runtime.seal_generation(room_id);
        let mut fresh = true;
        match epoch_refresh_with_bundles(&self.app, &state, channel_id)? {
            EpochRefresh::Fresh => {}
            EpochRefresh::Rotate => {
                fresh = false;
                // The ten-minute coalescing window holds on every authoring
                // path, not only a loss batch: a leave/rejoin churn cannot
                // turn every manager send into a full rotation. After the
                // window the next send rotates; a manager that cannot open the
                // current epoch recovered above.
                if rotation == Rotation::Allowed
                    && super::denial::line_rotation_due_for(&state, channel_id, now_ms)
                {
                    self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
                    state = governance::state(&self.app, room_id)?;
                }
            }
            EpochRefresh::Reseal(recipients) => {
                fresh = false;
                self.reseal_channel_epoch(device, &state, channel_id, recipients, now_ms)?;
                state = governance::state(&self.app, room_id)?;
            }
        }
        let history_complete = self.reseal_channel_history(device, &state, channel_id, now_ms)?;
        if fresh && history_complete {
            runtime.note_channel_keys_complete(room_id, channel_id, &state, seal_generation);
        }
        Ok(())
    }

    /// [`Self::refresh_channel_epoch`]'s history reseal (ADR 0055 plan slice
    /// S35): every retained epoch of `channel_id` this device can open,
    /// sealed to every reader of the channel's whole history holding no key
    /// of it ([`history_readers`], [`Self::seal_retained_epochs`]) -- such as
    /// an epoch a join's issuer could not open -- and committed in its own
    /// batch. A channel that never rotated, whose one epoch the refresh
    /// itself reseals, costs nothing more, and one every such reader already
    /// holds every epoch of costs no authority and seals nothing. Returns
    /// whether every such reader held every epoch already.
    fn reseal_channel_history(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let recipients = history_readers(&self.app, state, channel_id)?;
        if !history_lacking_with_bundles(&self.app, state, channel_id, &recipients)? {
            return Ok(true);
        }
        let room_id = state.room_id();
        let author = self.local_account_authority(room_id)?;
        let grants = self.seal_retained_epochs(device, &author, state, channel_id, &recipients)?;
        // What is left lacks an epoch this device cannot open or a reader whose
        // authority it does not hold yet: a later seal or the sweep reaches
        // those, and the channel's sends stop rescanning for them meanwhile.
        if grants.is_empty() {
            return Ok(true);
        }
        let sealed = authoring::author_keys_sealed_operations(
            &self.app,
            device,
            &author,
            state,
            channel_id,
            &[],
            grants,
            now_ms,
        )?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        // Like a reseal, a key sealed to a member shows nowhere by itself.
        self.commit_operations(room_id, sealed, Vec::new(), &authorities, Vec::new())?;
        Ok(false)
    }

    /// [`Self::refresh_channel_epoch`]'s and the sweep's rotation: authors
    /// `channel_id`'s next epoch against `state` and commits it in its own
    /// batch, then caches its key for the write that follows.
    pub(super) fn rotate_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = state.room_id();
        let author = self.local_account_authority(room_id)?;
        let epoch = self.author_channel_epoch(device, &author, state, channel_id, &[], now_ms)?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        // ADR 0055 plan slice S18: a new epoch changes nothing a projection
        // shows -- every message reads exactly as before -- so it publishes
        // no invalidation of its own.
        self.commit_operations(
            room_id,
            epoch.operations,
            Vec::new(),
            &authorities,
            Vec::new(),
        )?;
        self.app
            .scoped_room_runtime
            .cache_channel_epoch_key(epoch.epoch_id, epoch.epoch_key);
        Ok(())
    }

    /// SEC-1: pays `room_id`'s owed channel rotations that are due at
    /// `due_by_ms`, as the room's sweep watcher runs them (see `super::sweep`):
    /// a line still exposed gets the same lazy rotation the send path uses,
    /// signed with the local clock at this pass, and the row is cleared in a
    /// small write once nothing it covers is left exposed. A line no longer
    /// exposed is only cleared. A device whose account holds no
    /// `manage_channels` clears the room's due rows and authors nothing: only
    /// a manager rotates. The first exposure pass runs without the room
    /// lock; the lock is taken only when a channel is exposed, and the state
    /// is read again under it. Every
    /// clear compares the row with the value read before the pass decided to
    /// clear it, so a loss this device authors on another task while the
    /// unlocked pass runs keeps its row for the next pass. A rotation that
    /// fails leaves its row for the watcher's next pass, and never stops the
    /// other channels from rotating.
    pub(super) fn pay_owed_rotations(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        due_by_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        // A room that owes nothing costs one read, never a write or a lock.
        let owed = self.app.store().room_scoped_owed_rotations(room_id)?;
        if owed.is_empty() {
            return Ok(());
        }
        let due = self
            .app
            .store()
            .room_scoped_owed_rotations_due(room_id, due_by_ms)?;
        if due.is_empty() {
            return Ok(());
        }
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !may_rotate(&state, local_account_id) {
            self.app
                .store()
                .clear_room_scoped_owed_rotations_if_unchanged(room_id, &owed)?;
            return Ok(());
        }
        let now_ms = governance::owed_rotation_clock_ms(&self.app).unwrap_or(due_by_ms);
        for (line, read) in due {
            // The Space's line carries every public channel's audience root;
            // one rotation of it is every exposed public channel's, as a loss
            // batch does. A private channel's line is the channel itself.
            let state = governance::state(&self.app, room_id)?;
            if state.is_archived() {
                self.clear_owed_rotation(room_id, line, read)?;
                continue;
            }
            // A channel this account does not read can hold no key and no
            // record: rotating it would fail for ever, so it is not visited.
            let reads = |channel_id: RoomChannelId| {
                state
                    .channel_lane_basis(channel_id, local_account_id)
                    .is_some()
            };
            let channels: Vec<RoomChannelId> = if line == state.space_line() {
                state
                    .channels()
                    .filter(|(channel_id, _)| {
                        !state.is_channel_archived(*channel_id) && reads(*channel_id)
                    })
                    .map(|(channel_id, _)| channel_id)
                    .collect()
            } else if state.channel_line(line) == Some(line)
                && !state.is_channel_archived(line)
                && reads(line)
            {
                vec![line]
            } else {
                Vec::new()
            };
            // A Space-line row covers every channel. A manager that cannot
            // read one of them cannot know whether it is exposed, so it must
            // not clear the row: a manager who can read it keeps the fallback.
            let unreadable = line == state.space_line()
                && state.channels().any(|(channel_id, _)| {
                    !state.is_channel_archived(channel_id) && !reads(channel_id)
                });
            // The first exposure pass runs unlocked: in the ordinary case a
            // ranked sweep already rotated, and this pass only clears the row.
            let mut exposed = Vec::new();
            let mut young = false;
            let mut failed = false;
            for channel_id in channels {
                let state = governance::state(&self.app, room_id)?;
                match epoch_refresh_with_bundles(&self.app, &state, channel_id) {
                    Ok(EpochRefresh::Rotate) => {
                        if super::denial::line_rotation_due_for(&state, channel_id, now_ms) {
                            exposed.push(channel_id);
                        } else {
                            young = true;
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(
                            room = ?room_id,
                            channel = ?channel_id,
                            ?error,
                            "scoped sweep: an owed rotation's exposure could not be read; it waits"
                        );
                        failed = true;
                    }
                }
            }
            if failed {
                continue;
            }
            if exposed.is_empty() {
                if young || unreadable {
                    // The line is exposed inside its window, or covers a
                    // channel this manager cannot read: keep the row.
                    continue;
                }
                #[cfg(test)]
                run_before_owed_rotation_clear_for_test();
                self.clear_owed_rotation(room_id, line, read)?;
                continue;
            }
            // Something is exposed: each exposed channel is sealed off the
            // lock and committed while the governance it was sealed against
            // holds (`rotate_channel_epoch_off_lock`); the locked pass below
            // re-reads the state and rotates only what that left.
            for channel_id in &exposed {
                let state = governance::state(&self.app, room_id)?;
                if let Err(error) =
                    self.rotate_channel_epoch_off_lock(device, &state, *channel_id, now_ms)
                {
                    tracing::debug!(
                        room = ?room_id,
                        channel = ?channel_id,
                        ?error,
                        "scoped sweep: the unlocked rotation left it to the locked pass"
                    );
                }
            }
            // Take the room lock and re-read the state under it before
            // authoring anything.
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
            let state = governance::state(&self.app, room_id)?;
            if state.is_archived() {
                self.clear_owed_rotation(room_id, line, read)?;
                continue;
            }
            // A due channel this manager stopped reading under the lock is
            // now one it cannot rotate: like an unreadable channel, it keeps
            // the row for a manager who can.
            let (exposed, lost): (Vec<RoomChannelId>, Vec<RoomChannelId>) = exposed
                .into_iter()
                .filter(|channel_id| !state.is_channel_archived(*channel_id))
                .partition(|channel_id| {
                    state
                        .channel_lane_basis(*channel_id, local_account_id)
                        .is_some()
                });
            let unreadable = unreadable || !lost.is_empty();
            if exposed.is_empty() {
                if young || unreadable {
                    continue;
                }
                self.clear_owed_rotation(room_id, line, read)?;
                continue;
            }
            for channel_id in &exposed {
                let state = governance::state(&self.app, room_id)?;
                // A sibling's rotation already covered this channel: read it
                // again right before rotating, as a loss batch does.
                match epoch_refresh_with_bundles(&self.app, &state, *channel_id) {
                    Ok(EpochRefresh::Rotate)
                        if super::denial::line_rotation_due_for(&state, *channel_id, now_ms) => {}
                    Ok(EpochRefresh::Rotate) => continue,
                    Ok(_) => continue,
                    Err(error) => {
                        tracing::warn!(
                            room = ?room_id,
                            channel = ?channel_id,
                            ?error,
                            "scoped sweep: an owed rotation's exposure could not be read; it waits"
                        );
                        failed = true;
                        continue;
                    }
                }
                if let Err(error) = self.rotate_channel_epoch(device, &state, *channel_id, now_ms) {
                    tracing::warn!(
                        room = ?room_id,
                        channel = ?channel_id,
                        ?error,
                        "scoped sweep: paying an owed rotation failed; it waits"
                    );
                    failed = true;
                }
            }
            if failed {
                continue;
            }
            let mut still_exposed = false;
            for channel_id in &exposed {
                let state = governance::state(&self.app, room_id)?;
                match epoch_refresh_with_bundles(&self.app, &state, *channel_id) {
                    Ok(EpochRefresh::Rotate) => {
                        still_exposed = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(
                            room = ?room_id,
                            channel = ?channel_id,
                            ?error,
                            "scoped sweep: an owed rotation's exposure could not be read; it waits"
                        );
                        still_exposed = true;
                        break;
                    }
                }
            }
            if !still_exposed && !young && !unreadable {
                self.clear_owed_rotation(room_id, line, read)?;
            }
        }
        Ok(())
    }

    /// SEC-1: drops `line`'s owed rotation of `room_id`, after finding it no
    /// longer exposed, only when the row still holds `read`: a loss that
    /// refreshed it since the pass read it keeps it for the next pass.
    fn clear_owed_rotation(
        &self,
        room_id: RoomId,
        line: RoomChannelId,
        read: OwedRotationRow,
    ) -> Result<(), ScopedRoomError> {
        self.app
            .store()
            .clear_room_scoped_owed_rotation_if_unchanged(room_id, line, read)?;
        Ok(())
    }

    /// [`Self::refresh_channel_epoch`]'s reseal: seals `channel_id`'s
    /// current epoch to `recipients` -- members with effective access holding
    /// no key for it ([`Self::seal_current_epoch`]) -- and commits the seals
    /// in their own batch.
    fn reseal_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        recipients: Vec<(AccountId, RoomOperationId)>,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = state.room_id();
        let author = self.local_account_authority(room_id)?;
        if let Some((_, sealed)) = self.author_audience_grants(
            device,
            &author,
            state,
            channel_id,
            &recipients,
            &[],
            now_ms,
        )? {
            let authorities = BTreeMap::from([((room_id, author.account_id()), author)]);
            return self.commit_operations(room_id, sealed, Vec::new(), &authorities, Vec::new());
        }
        let grants = self.seal_current_epoch(device, &author, state, channel_id, &recipients)?;
        let sealed = authoring::author_keys_sealed_operations(
            &self.app,
            device,
            &author,
            state,
            channel_id,
            &[],
            grants,
            now_ms,
        )?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        // Like a rotation, a key sealed to a member shows nowhere by itself.
        self.commit_operations(room_id, sealed, Vec::new(), &authorities, Vec::new())
    }

    /// `channel_id`'s current epoch in `state` sealed as `author`'s `device`
    /// to every current device of each of `recipients`, under the membership
    /// incarnation named beside it (ADR 0055 owner decisions 20 and 31): the
    /// grants a reseal ([`Self::refresh_channel_epoch`]), an access grant
    /// ([`Self::grant_channel_access`]) or a join's issuer
    /// ([`Self::seal_open_channels`]) carries. Seals nothing for a channel
    /// with no epoch yet or while this device cannot open that epoch itself,
    /// and nothing to a member whose authority it cannot resolve yet: a
    /// `manage_channels` holder's next send reseals the epoch to such a
    /// member once its device can.
    pub(super) fn seal_current_epoch(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        recipients: &[(AccountId, RoomOperationId)],
    ) -> Result<Vec<SealedEpochKey>, ScopedRoomError> {
        let room_id = state.room_id();
        let Some(current) = state.channel_key_epoch(channel_id) else {
            return Ok(Vec::new());
        };
        if recipients.is_empty() {
            return Ok(Vec::new());
        }
        let Some(epoch_key) =
            self.resolve_channel_epoch_key(room_id, channel_id, device, current.epoch_id)?
        else {
            return Ok(Vec::new());
        };
        let mut grants = Vec::new();
        for (account_id, membership) in recipients {
            let recipient = match self.resolve_authority(room_id, *account_id) {
                Ok(recipient) => recipient,
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => continue,
                Err(other) => return Err(other),
            };
            grants.extend(seal_epoch_to_account(
                device,
                author,
                current.epoch_id,
                &epoch_key,
                &recipient,
                *membership,
            )?);
        }
        Ok(grants)
    }

    /// Every admitted epoch of `channel_id` in `state`, current or not,
    /// sealed as `author`'s `device` to every current device of each of
    /// `recipients` that no admitted sealed key of that epoch targets yet,
    /// under the membership incarnation named beside it (ADR 0055 plan slice
    /// S34d, owner decision 32): the retained history the owner and every
    /// Admin read, which an Admin appointment's batch (`super::roles`) and
    /// the sweep (`super::sweep`) carry. Seals nothing of an epoch this
    /// device cannot open, and nothing to a recipient whose authority it
    /// cannot resolve yet.
    pub(super) fn seal_retained_epochs(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        recipients: &[(AccountId, RoomOperationId)],
    ) -> Result<Vec<SealedEpochKey>, ScopedRoomError> {
        let room_id = state.room_id();
        // Resolved only once some epoch lacks a recipient, and once each: a
        // channel whose history already reached everyone costs no authority.
        let mut resolved: BTreeMap<AccountId, Option<Arc<AcceptedRoomAccountAuthority>>> =
            BTreeMap::new();
        let mut grants = Vec::new();
        for epoch in state.channel_key_epochs(channel_id) {
            let holders = EpochKeyHolders::read(&self.app, state, epoch)?;
            let mut missing = Vec::new();
            for (account, membership) in recipients {
                if holders.lacks(&self.app, room_id, *account)? {
                    missing.push((*account, *membership));
                }
            }
            if missing.is_empty() {
                continue;
            }
            let Some(epoch_key) =
                self.resolve_channel_epoch_key(room_id, channel_id, device, epoch.epoch_id)?
            else {
                continue;
            };
            for (account_id, membership) in missing {
                let recipient = match resolved.entry(account_id) {
                    btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    btree_map::Entry::Vacant(entry) => {
                        let recipient = match self.resolve_authority(room_id, account_id) {
                            Ok(recipient) => Some(recipient),
                            Err(ScopedRoomError::AuthorityUnavailable { .. }) => None,
                            Err(other) => return Err(other),
                        };
                        entry.insert(recipient)
                    }
                };
                let Some(recipient) = recipient else {
                    continue;
                };
                grants.extend(seal_epoch_to_account(
                    device,
                    author,
                    epoch.epoch_id,
                    &epoch_key,
                    recipient,
                    membership,
                )?);
            }
        }
        Ok(grants)
    }

    /// ADR 0055 plan slice S37e: the keys the devices of `recipient`'s
    /// account lack in `channel_id` by `state`, sealed as `author`'s `device`
    /// (see the module doc's "Devices"): for the local account every epoch
    /// this device can open to each active own device no grant of it
    /// targets; for another account the current epoch and each epoch of its
    /// history there ([`account_devices_lacking`]) to each active device
    /// lacking it. Nothing for an account that does not read the channel.
    /// `holders` are the channel's grants in `state`.
    pub(super) fn seal_account_devices(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        recipient: &AcceptedRoomAccountAuthority,
        holders: &EpochDeviceHolders,
    ) -> Result<Vec<SealedEpochKey>, ScopedRoomError> {
        let room_id = state.room_id();
        let account_id = recipient.account_id();
        let Some(membership) = state.channel_lane_basis(channel_id, account_id) else {
            return Ok(Vec::new());
        };
        let own = account_id == author.account_id();
        if !own
            && !governance::served_reader(
                &*governance::marks(&self.app, room_id)?,
                state,
                channel_id,
                account_id,
            )
        {
            return Ok(Vec::new());
        }
        let mut grants = Vec::new();
        for epoch_id in account_devices_lacking(state, channel_id, recipient, own, holders) {
            let Some(epoch_key) =
                self.resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            else {
                continue;
            };
            grants.extend(seal_epoch_to_devices(
                device,
                author,
                epoch_id,
                &epoch_key,
                recipient,
                membership,
                holders.devices(epoch_id, account_id),
            )?);
        }
        Ok(grants)
    }

    /// [`Self::refresh_channel_epoch`] for a caller that holds no room lock
    /// ([`Self::stage_attachments`], whose encryption must not wait on it):
    /// takes the lock for exactly the refresh.
    pub(super) fn refresh_channel_epoch_under_room_lock(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        self.pay_due_rotation_before_lock(device, room_id, channel_id, now_ms);
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)
    }

    /// A member's `KeyWanted` answered (`super::key_wanted::reseal`): the
    /// current epoch sealed again to `peer`, the account whose device asked,
    /// then the current epoch and history sealed again where they are owed,
    /// under the room lock, and never a rotation (review R2) -- a member with
    /// sessions to two managers must not drive them to rotate each other.
    /// `peer` is sealed directly: the holder set is per account and a
    /// bundle's standing too, so another device of `peer` still holding the
    /// key, or a bundle that named it, would otherwise hide the device whose
    /// seals `super::key_wanted::disown` stopped counting.
    pub(super) fn reseal_wanted_under_room_lock(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        peer: AccountId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let state = governance::state(&self.app, room_id)?;
        if may_rotate(&state, self.local_account_id()?)
            && !state.is_archived()
            && !state.is_channel_archived(channel_id)
        {
            // ADR 0066 key custody: only a reader this device serves.
            let recipients = served(
                &*governance::marks(&self.app, room_id)?,
                &state,
                channel_id,
                [peer],
            );
            if !recipients.is_empty() {
                self.reseal_channel_epoch(device, &state, channel_id, recipients, now_ms)?;
            }
        }
        self.refresh_channel_keys(device, room_id, channel_id, now_ms, Rotation::Never)
    }

    /// The rotation a loss carries for one channel (see the module doc):
    /// `channel_id`'s next epoch when, with `context` -- every record of the
    /// batch, uncommitted, the loss among them,
    /// which the room's governance already holds -- the channel's current
    /// epoch reached an account without effective access, else `None` --
    /// always for a deleted channel or Space.
    pub(super) fn rotate_exposed_channel(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        room_id: RoomId,
        channel_id: RoomChannelId,
        context: &[SignedRoomScopedOperation],
        now_ms: u64,
    ) -> Result<Option<AuthoredChannelEpoch>, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let deleted = state.is_archived() || state.is_channel_archived(channel_id);
        if deleted
            || epoch_refresh_with_bundles(&self.app, &state, channel_id)? != EpochRefresh::Rotate
            || !super::denial::line_rotation_due_for(&state, channel_id, now_ms)
        {
            return Ok(None);
        }
        self.author_channel_epoch(device, author, &state, channel_id, context, now_ms)
            .map(Some)
    }
}

/// The devices of `recipient`'s current manifest a peer seals to
/// (P-DEVICE-CAP, `hub_viewbase::served_devices`): at most five, its most
/// recently authorized.
pub(super) fn served_devices(
    recipient: &AcceptedRoomAccountAuthority,
) -> Vec<hub_core::manifest::ActiveDeviceEntry> {
    hub_viewbase::served_devices(
        recipient.current_manifest(),
        recipient.governance_envelopes(),
    )
}

/// `epoch_key` sealed as `grantor`'s `device` to every served device of
/// `recipient`, under its membership incarnation
/// `recipient_membership_operation_id` (ADR 0055 owner decisions 20, 26 and
/// 31): one compact grant per device (P-KEY-BUNDLE), for
/// [`authoring::author_keys_sealed_operations`] to carry as `KEYS_SEALED`.
pub(super) fn seal_epoch_to_account(
    device: &DeviceKeyBundle,
    grantor: &AcceptedRoomAccountAuthority,
    epoch_id: ChannelKeyEpochId,
    epoch_key: &ChannelEpochKey,
    recipient: &AcceptedRoomAccountAuthority,
    recipient_membership_operation_id: RoomOperationId,
) -> Result<Vec<SealedEpochKey>, ScopedRoomError> {
    seal_epoch_to_devices(
        device,
        grantor,
        epoch_id,
        epoch_key,
        recipient,
        recipient_membership_operation_id,
        &BTreeSet::new(),
    )
}

/// [`seal_epoch_to_account`] to every served device of `recipient` but those
/// in `holding`, which hold the epoch already (ADR 0055 plan slice S37e). The
/// grantor is the `KEYS_SEALED` operation's own author: `grantor`'s
/// account and current manifest, and `device`.
pub(super) fn seal_epoch_to_devices(
    device: &DeviceKeyBundle,
    grantor: &AcceptedRoomAccountAuthority,
    epoch_id: ChannelKeyEpochId,
    epoch_key: &ChannelEpochKey,
    recipient: &AcceptedRoomAccountAuthority,
    recipient_membership_operation_id: RoomOperationId,
    holding: &BTreeSet<(DeviceId, u32)>,
) -> Result<Vec<SealedEpochKey>, ScopedRoomError> {
    let mut entropy = OsEntropy;
    let sealer = KeyGrantor {
        account_id: grantor.account_id(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        manifest_id: grantor.current_manifest().manifest_id,
    };
    let manifest_id = recipient.current_manifest().manifest_id;
    let mut keys = Vec::new();
    for entry in served_devices(recipient) {
        if holding.contains(&(entry.device_id, entry.device_generation)) {
            continue;
        }
        let aad = CompactKeyGrantAad {
            version: WireVersion::new(),
            epoch_id,
            grantor_account_id: sealer.account_id,
            grantor_device_id: sealer.device_id,
            grantor_device_generation: sealer.device_generation,
            grantor_manifest_id: sealer.manifest_id,
            target_account_id: recipient.account_id(),
            target_device_id: entry.device_id,
            target_device_generation: entry.device_generation,
            target_manifest_id: manifest_id,
            target_encryption_key_id: derive_encryption_key_id(&entry.encryption_public_key),
            recipient_membership_operation_id,
        };
        let sealed = hub_crypto::seal_compact_key_grant(
            entry.encryption_public_key,
            &aad,
            epoch_key,
            None,
            &mut entropy,
        )?;
        keys.push(SealedEpochKey {
            epoch_id,
            entry: KeyBundleEntry {
                target_account_id: recipient.account_id(),
                recipient_membership_operation_id,
                target_manifest_id: manifest_id,
                device: sealed,
            },
        });
    }
    Ok(keys)
}

/// The `IndexMeta` rows' prefix of the readers a bundle-sealed epoch
/// skipped for want of their authority: `BUNDLE_SKIPPED ++ epoch ++ account`.
const BUNDLE_SKIPPED: &[u8] = b"hub.bundle-skipped.v1";

/// Review R4/R5: records, on the sealer, that the bundle-sealed epoch
/// `epoch_id` sealed nothing to `accounts`, whose authority it did not hold:
/// they stay owed a reseal ([`skipped_owed`]) until a seal reaches them.
/// Local only; a row for an epoch never committed is never read.
pub(super) fn note_skipped(
    store: &Store,
    epoch_id: ChannelKeyEpochId,
    accounts: &[AccountId],
) -> Result<(), ScopedRoomError> {
    if accounts.is_empty() {
        return Ok(());
    }
    let mut delta = hub_store::RoomScopedIndexDelta::default();
    for account in accounts {
        let mut row = BUNDLE_SKIPPED.to_vec();
        row.extend_from_slice(epoch_id.as_bytes());
        row.extend_from_slice(account.as_bytes());
        delta.put(hub_store::RoomScopedIndexTable::IndexMeta, &row, &[]);
    }
    store.commit_room_scoped_index(&delta)?;
    Ok(())
}

/// The readers [`note_skipped`] recorded for `epoch_id` that no counted
/// seal of it reaches yet: owed a reseal, as a bundle's causal standing
/// alone would count them holders.
pub(super) fn skipped_owed(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> Result<BTreeSet<AccountId>, ScopedRoomError> {
    let mut start = BUNDLE_SKIPPED.to_vec();
    start.extend_from_slice(epoch_id.as_bytes());
    let mut end = start.clone();
    end.extend_from_slice(&[u8::MAX; 32]);
    let base = start.len();
    let rows = store.room_scoped_index_range(
        hub_store::RoomScopedIndexTable::IndexMeta,
        &start,
        &end,
        usize::MAX,
    )?;
    if rows.is_empty() {
        return Ok(BTreeSet::new());
    }
    let sealed: BTreeSet<AccountId> = index::counted_key_holders(store, state, epoch_id)?
        .into_iter()
        .map(|(account, _, _)| account)
        .collect();
    Ok(rows
        .into_iter()
        .filter_map(|(row, _)| <[u8; 32]>::try_from(row.get(base..)?).ok())
        .map(AccountId::from_bytes)
        .filter(|account| !sealed.contains(account))
        .collect())
}

/// Whether a key refresh may rotate the channel (review R2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rotation {
    /// A manager's send or sweep: it may rotate.
    Allowed,
    /// A member's `KeyWanted`: it only seals.
    Never,
}

/// The epoch whose sealing decides who holds `epoch`'s key: the Space root
/// carrier an audience-bound channel epoch derives from, else `epoch`.
fn sealing_epoch<'a>(
    state: &'a GovernanceState,
    epoch: &'a ScopedChannelKeyEpoch,
) -> &'a ScopedChannelKeyEpoch {
    epoch
        .audience
        .and_then(|binding| state.channel_key_epoch_by_id(binding.channel, binding.epoch))
        .unwrap_or(epoch)
}

/// The readers of `channel` a bundle -- `sealing`, `epoch`'s own or its
/// Space root -- owes `epoch`'s key: its standing's `owed` and the readers
/// skipped when it was assembled, save one an inline seal already reached
/// (a join's grant, a reseal), which holds the key and is never sealed again.
fn bundle_owed(
    app: &crate::HubApp,
    state: &GovernanceState,
    channel: RoomChannelId,
    epoch: &ScopedChannelKeyEpoch,
    sealing: &ScopedChannelKeyEpoch,
    owed: BTreeSet<AccountId>,
) -> Result<Vec<(AccountId, RoomOperationId)>, ScopedRoomError> {
    let mut owed = served(
        &*governance::marks(app, state.room_id())?,
        state,
        channel,
        owed.into_iter()
            .chain(skipped_owed(app.store(), state, sealing.epoch_id)?),
    );
    if !owed.is_empty() {
        let sealed = epoch_holders(app.store(), state, epoch.epoch_id)?;
        owed.retain(|(account, _)| !sealed.contains(account));
    }
    Ok(owed)
}

pub(super) fn epoch_refresh_with_bundles(
    app: &std::sync::Arc<crate::HubApp>,
    state: &GovernanceState,
    channel: RoomChannelId,
) -> Result<EpochRefresh, ScopedRoomError> {
    let Some(epoch) = state.channel_key_epoch(channel) else {
        return Ok(EpochRefresh::Fresh);
    };
    if epoch
        .audience
        .is_some_and(|b| !state.audience_active(b.root_id, b.audience_id))
    {
        return Ok(EpochRefresh::Rotate);
    }
    // A public channel's key derives from the Space root it is bound to:
    // that root's sealing, not the channel's own inline announcement,
    // decides who holds it.
    let sealing = sealing_epoch(state, epoch);
    if super::key_bundle::epoch_sealing(app, state, sealing)? == EpochSealing::Inline {
        return epoch_refresh(app, state, channel);
    }
    let Some(standing) = governance::bundle_epoch_standing(app, state.room_id(), sealing.epoch_id)?
    else {
        return Err(ScopedRoomError::Pending { missing: 1 });
    };
    // A signed loss of a holder's own standing proves rotation. A device
    // revocation does not count there: whether the device held the bundle
    // is the exact exposure's question, and a reader holding only its own
    // part cannot answer it, so its `Pending` holds the channel.
    if standing.exposed {
        return Ok(EpochRefresh::Rotate);
    }
    if super::key_bundle::current_device_exposure(app, state, channel)?.is_some() {
        return Ok(EpochRefresh::Rotate);
    }
    let owed = bundle_owed(app, state, channel, epoch, sealing, standing.owed)?;
    Ok(if owed.is_empty() {
        EpochRefresh::Fresh
    } else {
        EpochRefresh::Reseal(owed)
    })
}

/// Who lacks one epoch's key, read once however many readers are asked: the
/// history reseal and the sweep ask about every reader of every epoch.
pub(super) enum EpochKeyHolders {
    /// Inline grants: the accounts some counted grant of the epoch targets.
    Inline(BTreeSet<AccountId>),
    /// A verified bundle -- the epoch's own, or the Space root's it is bound
    /// to: its ORIGINAL governance standing decides each reader, save one an
    /// inline seal already reached (the accounts beside it).
    Bundle(ChannelKeyEpochId, BTreeSet<AccountId>),
}

impl EpochKeyHolders {
    /// One ORIGINAL read and, for inline grants, one holder range read.
    pub(super) fn read(
        app: &crate::HubApp,
        state: &GovernanceState,
        epoch: &ScopedChannelKeyEpoch,
    ) -> Result<Self, ScopedRoomError> {
        let sealing = sealing_epoch(state, epoch);
        let holders = epoch_holders(app.store(), state, epoch.epoch_id)?;
        Ok(
            match super::key_bundle::epoch_sealing(app, state, sealing)? {
                EpochSealing::Inline => Self::Inline(holders),
                EpochSealing::Bundle => Self::Bundle(sealing.epoch_id, holders),
            },
        )
    }

    /// Whether `account` lacks the epoch's key. Resolves no authority: a
    /// reader whose manifest this device does not hold yet is still owed, and
    /// sealing skips it until it does.
    pub(super) fn lacks(
        &self,
        app: &crate::HubApp,
        room_id: RoomId,
        account: AccountId,
    ) -> Result<bool, ScopedRoomError> {
        match self {
            Self::Inline(holders) => Ok(!holders.contains(&account)),
            Self::Bundle(epoch_id, sealed) => Ok(!sealed.contains(&account)
                && governance::bundle_reader_owed(app, room_id, *epoch_id, account)?
                    .ok_or(ScopedRoomError::Pending { missing: 1 })?),
        }
    }
}

/// Whether the one `account` lacks `epoch_id`'s key: a role delta's question,
/// answered from that account's served devices alone, with no holder scan.
pub(super) fn reader_needs_epoch_key(
    app: &std::sync::Arc<crate::HubApp>,
    state: &GovernanceState,
    channel: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
    account: AccountId,
) -> Result<bool, ScopedRoomError> {
    let Some(epoch) = state.channel_key_epoch_by_id(channel, epoch_id) else {
        return Ok(false);
    };
    if !governance::served_reader(
        &*governance::marks(app, state.room_id())?,
        state,
        channel,
        account,
    ) {
        return Ok(false);
    }
    // A bundle -- the epoch's own or its Space root's -- holds every reader
    // its standing does not owe; one it owes may still hold an inline seal,
    // which the device check below finds.
    let sealing = sealing_epoch(state, epoch);
    if super::key_bundle::epoch_sealing(app, state, sealing)? == EpochSealing::Bundle
        && !governance::bundle_reader_owed(app, state.room_id(), sealing.epoch_id, account)?
            .ok_or(ScopedRoomError::Pending { missing: 1 })?
    {
        return Ok(false);
    }
    let authority = match app
        .scoped_rooms()
        .resolve_authority(state.room_id(), account)
    {
        Ok(authority) => authority,
        // This account remains owed/deferred. A missing manifest is never
        // evidence that it holds a key, and must not stop other readers'
        // sends; seal_retained_epochs already skips this unavailable target.
        Err(ScopedRoomError::AuthorityUnavailable { .. }) => return Ok(true),
        Err(other) => return Err(other),
    };
    for device in served_devices(&authority) {
        #[cfg(test)]
        note_key_refresh_read();
        if index::counted_account_device_holds(
            app.store(),
            state,
            epoch_id,
            account,
            device.device_id,
            device.device_generation,
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn unsealed_readers_with_bundles(
    app: &crate::HubApp,
    state: &GovernanceState,
    channel: RoomChannelId,
) -> Result<Vec<(AccountId, RoomOperationId)>, ScopedRoomError> {
    let Some(epoch) = state.channel_key_epoch(channel) else {
        return Ok(Vec::new());
    };
    let sealing = sealing_epoch(state, epoch);
    if super::key_bundle::epoch_sealing(app, state, sealing)? == EpochSealing::Inline {
        return unsealed_readers(app, state, channel);
    }
    let Some(standing) = governance::bundle_epoch_standing(app, state.room_id(), sealing.epoch_id)?
    else {
        return Err(ScopedRoomError::Pending { missing: 1 });
    };
    bundle_owed(app, state, channel, epoch, sealing, standing.owed)
}

pub(super) fn history_lacking_with_bundles(
    app: &std::sync::Arc<crate::HubApp>,
    state: &GovernanceState,
    channel: RoomChannelId,
    recipients: &[(AccountId, RoomOperationId)],
) -> Result<bool, ScopedRoomError> {
    if recipients.is_empty() || state.channel_key_epochs(channel).nth(1).is_none() {
        return Ok(false);
    }
    for epoch in state.channel_key_epochs(channel) {
        let holders = EpochKeyHolders::read(app, state, epoch)?;
        for (account, _) in recipients {
            if holders.lacks(app, state.room_id(), *account)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
thread_local! {
    /// Test-only: runs after a pay's unlocked exposure pass found nothing and
    /// before it clears the row, so a test can author a loss in between.
    static BEFORE_OWED_ROTATION_CLEAR: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

#[cfg(test)]
pub(super) fn set_before_owed_rotation_clear_for_test(hook: Option<Box<dyn FnOnce()>>) {
    BEFORE_OWED_ROTATION_CLEAR.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
fn run_before_owed_rotation_clear_for_test() {
    let hook = BEFORE_OWED_ROTATION_CLEAR.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: the store reads the key refresh made on this thread -- an
    /// epoch ORIGINAL, an epoch's holder rows or one device's holder rows.
    static KEY_REFRESH_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn note_key_refresh_read() {
    KEY_REFRESH_READS.with(|reads| reads.set(reads.get() + 1));
}

#[cfg(test)]
pub(super) fn key_refresh_reads() -> usize {
    KEY_REFRESH_READS.with(std::cell::Cell::get)
}

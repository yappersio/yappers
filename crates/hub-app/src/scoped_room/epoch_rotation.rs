//! Channel key epochs and their rotation when a member loses access (ADR
//! 0055 owner decision 20, plan slice S32).
//!
//! [`ScopedRoomUseCases::author_channel_epoch`] authors a channel's next
//! epoch: its first (`INITIAL`) for a channel that has none, else a
//! successor of its current one (`MEMBERSHIP_CHANGED`), under a fresh
//! random key the announcement commits to, sealed to every current device
//! of every current member holding effective access to the channel, as
//! writer-lane `KEYS_SEALED_V2` operations in the author's own lane of the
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
//! announces an epoch for any reason, and one rotates in three places (a
//! remaining reader lends the same rotation to a loss; see ROOM-D01 below):
//!
//! - **A loss.** A loss batch authored by a `manage_channels` holder rotates
//!   every channel it reads that the loss leaves exposed -- and any an
//!   earlier, unrotated loss left exposed -- in the same atomic batch as the
//!   revocation and its channel cutoff records, each channel's rotation
//!   chained right after its record when it has one, but only when the
//!   line's current epoch is older than ten minutes (`super::denial`). A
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
//!   `manage_channels` holder, or by any remaining reader under ROOM-D01,
//!   before anything is encrypted. So the first time such a device writes in
//!   a channel after it admitted a loss there, the loss is rotated away
//!   first -- after the device records, in that channel, every loss whose
//!   author could not (see `super::denial`, "Channels the author cannot
//!   see"). The hook sits in the send path rather than the session runtime
//!   because only the send path is sure to run before this device encrypts
//!   anything new, under the one lock that also keeps an admission from
//!   landing in between; a runtime hook would race the send it has to
//!   precede.
//!
//! ROOM-D01 adds a fourth author: any remaining current reader of a channel,
//! not only a `manage_channels` holder, may announce the epoch that answers a
//! loss which ended another reader's access. It uses the same
//! `CHANNEL_KEY_EPOCH` announcement, key grants and seals, and names no new
//! field: the loss it answers lies in the announcement's own causal past or
//! its anchor's Space heads, and the evaluator refuses a non-manager's
//! announcement that answers no loss the replaced epoch already had
//! (`hub_room::governance`'s `epoch_answers_loss`). The send path defers
//! every reader rotation: a reader that sees the channel exposed writes under
//! the epoch it already has and leaves one local owed rotation for the room's
//! watcher, due after a short stable spread and never before the ten-minute
//! coalescing window ends ([`non_manager_rotation_due`],
//! [`ScopedRoomUseCases::owe_non_manager_rotation`]). The earliest watcher
//! rotates; a burst of readers therefore does not author one alternative
//! epoch each, and the existing conflict rule still settles any that race.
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
//!   account that lacks it, and a retained epoch only when the account holds
//!   it on no active device -- after a seed recovery that revoked every old
//!   device, say, when the account reads the channel's whole history.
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
        RoomScopedDenialKind, RoomScopedJoinPolicy,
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
    if state
        .permission_of(local_account_id)
        .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS))
    {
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
/// state, so every device storing the same decides the same.
pub(super) fn epoch_refresh(
    store: &Store,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<EpochRefresh, ScopedRoomError> {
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
            && !(bound && left_open_space_by_choice(state, *account_id))
    });
    if exposed {
        return Ok(EpochRefresh::Rotate);
    }
    let unsealed = readers_without_key(state, channel_id, &holders);
    Ok(if unsealed.is_empty() {
        EpochRefresh::Fresh
    } else {
        EpochRefresh::Reseal(unsealed)
    })
}

/// ROOM-D01: whether a remaining reader holding no `manage_channels` may
/// author the rotation now -- the channel's current epoch was announced more
/// than the same ten-minute coalescing window [`super::denial`] gives a
/// manager's loss batch. Inside the window the send leaves an owed rotation
/// instead, so losses arriving together share one rotation and one device
/// cannot author a run of alternatives.
pub(super) fn non_manager_rotation_due(
    state: &GovernanceState,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> bool {
    rotation_window_elapsed(
        state
            .channel_key_epoch(channel_id)
            .and_then(|current| state.created_at(current.operation_id)),
        now_ms,
    )
}

/// [`non_manager_rotation_due`]'s pure decision: an unknown creation time --
/// a current epoch that arrived through a checkpoint or a stub -- counts as
/// due, so a pruned epoch never blocks the reader path for ever.
pub(super) fn rotation_window_elapsed(created_at_ms: Option<u64>, now_ms: u64) -> bool {
    created_at_ms.is_none_or(|created| {
        now_ms.saturating_sub(created) > super::denial::IN_BATCH_ROTATION_WINDOW_MS
    })
}

/// P-KEY-BUNDLE D2: whether `account` is out of an OPEN Space only by its own
/// leaves: it is no member, at least one denial names it, and every denial
/// naming it is a voluntary leave. Such an account does not expose the Space root.
pub(super) fn left_open_space_by_choice(state: &GovernanceState, account: AccountId) -> bool {
    if state.join_policy() != RoomScopedJoinPolicy::OPEN || state.membership(account).is_some() {
        return false;
    }
    let mut denials = state.denials_of(account).peekable();
    denials.peek().is_some()
        && denials.all(|(_, denial)| denial.kind == RoomScopedDenialKind::MEMBER_LEFT)
}

/// Every current member with effective access to `channel_id` in `state`
/// that no sealed key of the channel's current epoch that counts targets,
/// each under the membership incarnation it writes under (ADR 0055 plan
/// slice S34d): whom a new access grant's batch, or a join's issuer, seals
/// that epoch to. Empty for a channel with no epoch yet.
pub(super) fn unsealed_readers(
    store: &Store,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<Vec<(AccountId, RoomOperationId)>, ScopedRoomError> {
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return Ok(Vec::new());
    };
    let holders = epoch_holders(store, state, current.epoch_id)?;
    Ok(readers_without_key(state, channel_id, &holders))
}

/// Every current member of `state` that reads `channel_id`'s whole retained
/// history, every admitted epoch of it, each under the membership
/// incarnation it reads the channel under (ADR 0055 owner decision 32, plan
/// slice S35; see [`reads_whole_history`]): the owner, every effective Admin
/// and every member whose history there is `ALL_RETAINED`
/// ([`ScopedRoomUseCases::seal_retained_epochs`]).
pub(super) fn history_readers(
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Vec<(AccountId, RoomOperationId)> {
    state
        .members()
        .filter(|(account_id, _)| reads_whole_history(state, *account_id, channel_id))
        .filter_map(|(account_id, _)| {
            let membership = state.channel_lane_basis(channel_id, account_id)?;
            Some((account_id, membership))
        })
        .collect()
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
/// not read the channel or lacks nothing. Reads no key.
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
    state
        .channel_key_epochs(channel_id)
        .filter(|epoch| {
            let holding = holders.devices(epoch.epoch_id, account_id);
            !devices.active.iter().all(|key| holding.contains(key))
                && (own
                    || epoch.epoch_id == current.epoch_id
                    || (whole_history && devices.active.iter().all(|key| !holding.contains(key))))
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
/// `holders`, under the membership incarnation it writes under.
fn readers_without_key(
    state: &GovernanceState,
    channel_id: RoomChannelId,
    holders: &BTreeSet<AccountId>,
) -> Vec<(AccountId, RoomOperationId)> {
    state
        .members()
        .filter(|(account_id, _)| !holders.contains(account_id))
        .filter_map(|(account_id, _)| {
            let membership = state.channel_lane_basis(channel_id, account_id)?;
            Some((account_id, membership))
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
        let mut holders: BTreeMap<(ChannelKeyEpochId, AccountId), BTreeSet<(DeviceId, u32)>> =
            BTreeMap::new();
        for epoch in state.channel_key_epochs(channel_id) {
            for (account_id, device_id, generation) in
                index::counted_key_holders(store, state, epoch.epoch_id)?
            {
                holders
                    .entry((epoch.epoch_id, account_id))
                    .or_default()
                    .insert((device_id, generation));
            }
        }
        Ok(Self {
            holders,
            none: BTreeSet::new(),
        })
    }

    /// A reader only needs its own bounded device set; other accounts' holder rows are irrelevant.
    pub(super) fn own(
        store: &Store,
        state: &GovernanceState,
        channel: RoomChannelId,
        author: &AcceptedRoomAccountAuthority,
    ) -> Result<Self, ScopedRoomError> {
        let mut holders = BTreeMap::new();
        let account = author.account_id();
        for epoch in state.channel_key_epochs(channel) {
            let issuer = state.channel_key_epoch_issuer(epoch.epoch_id);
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
                        && (grantor == account
                            // ROOM-D01: the epoch's announcer's own seals count.
                            || Some(grantor) == issuer
                            || state.permission_of(grantor).is_some_and(|held| {
                                held.contains(RoomPermissions::MANAGE_CHANNELS)
                            }))
                        && !super::key_wanted::is_disowned(
                            store,
                            epoch.epoch_id,
                            device.device_id,
                            device.device_generation,
                            seal,
                        )?
                    {
                        holders
                            .entry((epoch.epoch_id, account))
                            .or_insert_with(BTreeSet::new)
                            .insert((device.device_id, device.device_generation));
                    }
                }
            }
        }
        Ok(Self {
            holders,
            none: BTreeSet::new(),
        })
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

impl ScopedRoomUseCases {
    /// Authors `channel_id`'s next epoch (see the module doc) as `author`'s
    /// `device`: its first, reason `INITIAL`, when `state` holds none, else
    /// the successor of its current one, reason `MEMBERSHIP_CHANGED`, one
    /// number higher. The announcement commits to the fresh key
    /// ([`derive_channel_epoch_key_commitment`], ADR 0055 plan slice S46a),
    /// which is sealed to every current device of every member holding
    /// effective access in `state`, under the membership incarnation it
    /// writes under, the author's own included, as `KEYS_SEALED_V2` operations
    /// in the author's own lane of the channel
    /// ([`authoring::author_keys_sealed_operations`]); a member whose
    /// authority this device cannot resolve is sealed nothing now, and
    /// [`Self::refresh_channel_epoch`] seals the epoch to it once this device
    /// can.
    ///
    /// `context` holds every uncommitted operation of the same batch, the
    /// ones this epoch rests on among them, in dependency order -- a denial
    /// and its cutoff records in this channel -- and `state` must be the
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
        let room_id = state.room_id();
        let account_id = author.account_id();
        let channel = authoring::channel_scope(room_id, channel_id);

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
        let epoch_body = ChannelKeyEpochIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            epoch,
            issuer_account_id: account_id,
            issuer_device_id: device.device_id(),
            issuer_device_generation: device.generation(),
            nonce,
        };
        let epoch_id = derive_channel_key_epoch_id(&epoch_body)?;
        // The independently gated bundle prototype retains its existing per-channel contract.
        let audience = if bundles {
            None
        } else {
            self.prepare_audience_epoch(device, state, &epoch_body, context, true, now_ms)?
        };
        let epoch_key = match &audience {
            Some(material) => material.key.channel_key(&material.root, &epoch_body)?,
            None => ChannelEpochKey::generate(&mut entropy)?,
        };
        let mut action = ChannelKeyEpochAnnouncementAction {
            version: WireVersion::new(),
            epoch: epoch_body,
            reason,
            previous_epoch_id,
            key_commitment: derive_channel_epoch_key_commitment(epoch_id, &epoch_key),
            ext: Default::default(),
        };
        if let Some(material) = &audience {
            action.ext.audience = Some(material.binding);
            action.ext.history = material.channel_history(&epoch_body)?;
            let control = RoomScopedControlAction::channel_key_epoch(&action)?;
            let mut batch = context.to_vec();
            batch.extend(material.operations.clone());
            let announcement =
                governance::sign(&self.app, device, channel, author, &control, &batch, now_ms)?;
            let mut operations = material.operations.clone();
            operations.push(announcement);
            return Ok(AuthoredChannelEpoch {
                operations,
                epoch_id,
                epoch_key,
            });
        }

        let mut grants = Vec::new();
        let mut missing_authority = None;
        for (member_account_id, _) in state.members() {
            let Some(membership) = state.channel_lane_basis(channel_id, member_account_id) else {
                continue;
            };
            let member = match self.resolve_authority(room_id, member_account_id) {
                Ok(member) => member,
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
                    missing_authority = Some(member_account_id);
                    continue;
                }
                Err(other) => return Err(other),
            };
            grants.extend(match &audience {
                Some(material) => super::audience_keys::seal_root_to_account(
                    device, author, state, material, &member, membership,
                )?,
                None => seal_epoch_to_account(
                    device, author, epoch_id, &epoch_key, &member, membership,
                )?,
            });
        }

        if bundles && let Some(account_id) = missing_authority {
            return Err(ScopedRoomError::AuthorityUnavailable {
                room_id,
                account_id,
            });
        }
        if bundles && grants.len() > 64 {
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
                grants.into_iter().map(|grant| grant.entry).collect(),
            )
            .map_err(|_| ScopedRoomError::Rejected(hub_room::ScopedRejectReason::InvalidPayload))?;
            action.ext.key_bundle = Some(bundle.commitment().map_err(|_| {
                ScopedRoomError::Rejected(hub_room::ScopedRejectReason::InvalidPayload)
            })?);
            let control = RoomScopedControlAction::channel_key_epoch(&action)?;
            let announcement = governance::sign(
                &self.app, device, channel, author, &control, context, now_ms,
            )?;
            // Derived HPKE ciphertext custody, never governance authority.
            self.app.store().put_room_scoped_key_bundle(
                room_id,
                channel_id,
                &bundle,
                u64::from(epoch),
            )?;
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
            &self.app,
            device,
            author,
            state,
            channel_id,
            &batch,
            grants,
            now_ms,
            audience.as_ref().map(|a| a.root.root_id),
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

    /// The send path's rotation hook (see the module doc): before `device`
    /// encrypts anything new in `channel_id`, a channel whose current epoch
    /// reached an account without access gets a new epoch, and one whose
    /// current epoch a member with access holds no key for gets that key
    /// sealed to it -- either committed in its own batch, before the caller
    /// reads the channel's current epoch. Then every retained epoch a reader
    /// of the channel's whole history lacks is sealed to it
    /// ([`Self::reseal_channel_history`], ADR 0055 plan slice S35), in a
    /// batch of its own. First, every loss whose author could not record it
    /// in the channel gets its record there (ADR 0055 plan slices S33b and
    /// S34a, [`Self::complete_loss_records`]), in a batch of its own.
    ///
    /// A local account without `manage_channels` takes the ROOM-D01 path
    /// instead ([`Self::refresh_non_manager_channel_epoch`]): a channel it
    /// reads that a loss left exposed is left to the room's watcher through
    /// one local owed rotation, and the send writes under the epoch it already
    /// has. Neither path does anything for a deleted channel or Space (ADR
    /// 0055 plan slice S41c). The caller holds the room lock, so nothing is
    /// admitted between this refresh and the write it precedes.
    pub(super) fn refresh_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let mut state = governance::state(&self.app, room_id)?;
        let manages_channels = state
            .permission_of(self.local_account_id()?)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        let deleted = state.is_archived() || state.is_channel_archived(channel_id);
        if deleted {
            return Ok(());
        }
        if !manages_channels {
            return self.refresh_non_manager_channel_epoch(device, &state, channel_id, now_ms);
        }
        // P-SPACE-SCALE SS5: a channel found complete under this governance and these seals
        // costs nothing more.
        let runtime = &self.app.scoped_room_runtime;
        if runtime.channel_keys_complete(room_id, channel_id, &state) {
            return Ok(());
        }
        // A record this device cannot write leaves the channel waiting for
        // another device's, never the send it precedes (P-SPACE-AUTHZ slice
        // AZ0).
        let losses_complete =
            match self.complete_loss_records(device, room_id, channel_id, None, now_ms) {
                Ok(changed) => {
                    if changed {
                        state = governance::state(&self.app, room_id)?;
                    }
                    true
                }
                Err(error) => {
                    tracing::warn!(room = ?room_id, channel = ?channel_id, %error,
                    "scoped epoch refresh: the channel's loss records could not be written");
                    false
                }
            };
        let seal_generation = runtime.seal_generation(room_id);
        let mut fresh = true;
        match epoch_refresh_with_bundles(&self.app, &state, channel_id)? {
            EpochRefresh::Fresh => {}
            EpochRefresh::Rotate => {
                fresh = false;
                self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
                state = governance::state(&self.app, room_id)?;
            }
            EpochRefresh::Reseal(recipients) => {
                fresh = false;
                self.reseal_channel_epoch(device, &state, channel_id, recipients, now_ms)?;
                state = governance::state(&self.app, room_id)?;
            }
        }
        let history_complete = self.reseal_channel_history(device, &state, channel_id, now_ms)?;
        if losses_complete && fresh && history_complete {
            runtime.note_channel_keys_complete(room_id, channel_id, &state, seal_generation);
        }
        Ok(())
    }

    /// ROOM-D01: [`Self::refresh_channel_epoch`] for a remaining reader
    /// holding no `manage_channels`. A channel its governance shows exposed
    /// leaves one local owed rotation ([`Self::owe_non_manager_rotation`])
    /// and the send writes under the epoch it already has; the room's watcher
    /// pays the row after a short stable spread, never before the ten-minute
    /// coalescing window ends. A row already present for the line short-
    /// circuits the scan, so a burst of sends pays the exposure read once. A
    /// channel found unexposed is cached under the current governance and
    /// seal generation (`ScopedRoomRuntime::channel_exposure_fresh`), so its
    /// later sends cost no key scan. Loss records and reseals stay a
    /// manager's; the rotation's own seals count under its author
    /// ([`GovernanceState::channel_key_epoch_issuer`]). A read that fails
    /// leaves the channel to another reader's send or the watcher, never the
    /// send this refresh precedes.
    fn refresh_non_manager_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &std::sync::Arc<GovernanceState>,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = state.room_id();
        let line = state.channel_line(channel_id).unwrap_or(channel_id);
        if self
            .app
            .store()
            .room_scoped_owed_rotation(room_id, line)?
            .is_some()
        {
            return Ok(());
        }
        let runtime = &self.app.scoped_room_runtime;
        if runtime.channel_exposure_fresh(room_id, channel_id, state) {
            return Ok(());
        }
        let seal_generation = runtime.seal_generation(room_id);
        #[cfg(test)]
        note_exposure_scan();
        match epoch_refresh_with_bundles(&self.app, state, channel_id) {
            Ok(EpochRefresh::Rotate) => {
                if let Err(error) = self.owe_non_manager_rotation(device, state, channel_id, now_ms)
                {
                    tracing::warn!(
                        room = ?room_id,
                        channel = ?channel_id,
                        %error,
                        "scoped epoch refresh: a non-manager could not record the owed rotation"
                    );
                }
            }
            Ok(_) => {
                runtime.note_channel_exposure_fresh(room_id, channel_id, state, seal_generation)
            }
            Err(error) => {
                tracing::warn!(
                    room = ?room_id,
                    channel = ?channel_id,
                    %error,
                    "scoped epoch refresh: a non-manager could not read the channel's exposure"
                );
            }
        }
        Ok(())
    }

    /// ROOM-D01: records on this device that `channel_id`'s line is owed a
    /// reader rotation, due at the later of the ten-minute coalescing window's
    /// end and the short fixed delay plus this device's stable spread. Every
    /// non-manager rotation waits for it, so readers that saw the same loss
    /// write under the current epoch and only the earliest watcher rotates.
    /// One local row per line: a row already present keeps its earlier due
    /// time, exactly as a manager's loss batch leaves one.
    pub(super) fn owe_non_manager_rotation(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = state.room_id();
        let line = state.channel_line(channel_id).unwrap_or(channel_id);
        if self
            .app
            .store()
            .room_scoped_owed_rotation(room_id, line)?
            .is_some()
        {
            return Ok(());
        }
        let spread = super::sweep::owed_rotation_spread_ms(device.device_id(), room_id);
        let window_due = state
            .channel_key_epoch(channel_id)
            .and_then(|current| state.created_at(current.operation_id))
            .map(|created| {
                created
                    .saturating_add(super::denial::IN_BATCH_ROTATION_WINDOW_MS)
                    .saturating_add(spread)
            })
            .unwrap_or(0);
        let delay_due = now_ms
            .saturating_add(super::denial::OWED_ROTATION_DELAY_MS)
            .saturating_add(spread);
        let due_at_ms = window_due.max(delay_due);
        self.app
            .store()
            .record_room_scoped_owed_rotation(room_id, line, due_at_ms)?;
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
        let recipients = history_readers(state, channel_id);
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
    /// exposed is only cleared. ROOM-D01: a device whose account holds no
    /// `manage_channels` pays a row the same way, but only once the channel's
    /// current epoch is past the ten-minute coalescing window
    /// ([`non_manager_rotation_due`]); before then it leaves the row for a
    /// later pass. The first exposure pass runs without the room lock; the
    /// lock is taken only when a channel is exposed, and the state is read
    /// again under it. Every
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
        let local_account_id = self.local_account_id()?;
        let due = self
            .app
            .store()
            .room_scoped_owed_rotations_due(room_id, due_by_ms)?;
        let now_ms = super::session_runtime::current_time_ms().unwrap_or(due_by_ms);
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
            // The first exposure pass runs unlocked: in the ordinary case a
            // ranked sweep already rotated, and this pass only clears the row.
            let mut exposed = Vec::new();
            let mut failed = false;
            for channel_id in channels {
                let state = governance::state(&self.app, room_id)?;
                match epoch_refresh_with_bundles(&self.app, &state, channel_id) {
                    Ok(EpochRefresh::Rotate) => exposed.push(channel_id),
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
                #[cfg(test)]
                run_before_owed_rotation_clear_for_test();
                self.clear_owed_rotation(room_id, line, read)?;
                continue;
            }
            // Something is exposed: take the room lock and re-read the state
            // under it before authoring anything.
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
            let state = governance::state(&self.app, room_id)?;
            let manages_channels = state
                .permission_of(local_account_id)
                .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
            if state.is_archived() {
                self.clear_owed_rotation(room_id, line, read)?;
                continue;
            }
            let exposed: Vec<RoomChannelId> = exposed
                .into_iter()
                .filter(|channel_id| {
                    !state.is_channel_archived(*channel_id)
                        && state
                            .channel_lane_basis(*channel_id, local_account_id)
                            .is_some()
                })
                .collect();
            if exposed.is_empty() {
                self.clear_owed_rotation(room_id, line, read)?;
                continue;
            }
            for channel_id in &exposed {
                let state = governance::state(&self.app, room_id)?;
                if !manages_channels && !non_manager_rotation_due(&state, *channel_id, now_ms) {
                    // ROOM-D01: inside the coalescing window the row waits for
                    // a later pass, exactly as a manager's loss batch leaves it.
                    continue;
                }
                // A sibling's rotation already covered this channel: read it
                // again right before rotating, as a loss batch does.
                match epoch_refresh_with_bundles(&self.app, &state, *channel_id) {
                    Ok(EpochRefresh::Rotate) => {}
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
            if !still_exposed {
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
    /// targets; for another account the current epoch to each active device
    /// lacking it, and -- when the account reads the channel's whole history
    /// -- each retained epoch it holds on no active device. Nothing for an
    /// account that does not read the channel. `holders` are the channel's
    /// grants in `state`.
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
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)
    }

    /// The rotation a loss carries for one channel (see the module doc):
    /// `channel_id`'s next epoch when, with `context` -- every record of the
    /// batch, uncommitted, the loss and its cutoff records there among them,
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
/// [`authoring::author_keys_sealed_operations`] to carry as `KEYS_SEALED_V2`.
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
/// grantor is the `KEYS_SEALED_V2` operation's own author: `grantor`'s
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

pub(super) fn epoch_refresh_with_bundles(
    app: &std::sync::Arc<crate::HubApp>,
    state: &GovernanceState,
    channel: RoomChannelId,
) -> Result<EpochRefresh, ScopedRoomError> {
    let Some(epoch) = state.channel_key_epoch(channel) else {
        return Ok(EpochRefresh::Fresh);
    };
    if super::key_bundle::epoch_sealing(app, state, epoch)? == EpochSealing::Inline {
        return epoch_refresh(app.store(), state, channel);
    }
    let Some(standing) = governance::bundle_epoch_standing(app, state.room_id(), epoch.epoch_id)?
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
    let owed = standing
        .owed
        .into_iter()
        .filter_map(|account| {
            state
                .channel_lane_basis(channel, account)
                .map(|membership| (account, membership))
        })
        .collect::<Vec<_>>();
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
    /// A verified bundle: its ORIGINAL governance standing decides each reader.
    Bundle(ChannelKeyEpochId),
}

impl EpochKeyHolders {
    /// One ORIGINAL read and, for inline grants, one holder range read.
    pub(super) fn read(
        app: &crate::HubApp,
        state: &GovernanceState,
        epoch: &ScopedChannelKeyEpoch,
    ) -> Result<Self, ScopedRoomError> {
        Ok(match super::key_bundle::epoch_sealing(app, state, epoch)? {
            EpochSealing::Inline => {
                Self::Inline(epoch_holders(app.store(), state, epoch.epoch_id)?)
            }
            EpochSealing::Bundle => Self::Bundle(epoch.epoch_id),
        })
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
            Self::Bundle(epoch_id) => {
                governance::bundle_reader_owed(app, room_id, *epoch_id, account)?
                    .ok_or(ScopedRoomError::Pending { missing: 1 })
            }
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
    if super::key_bundle::epoch_sealing(app, state, epoch)? == EpochSealing::Bundle {
        return governance::bundle_reader_owed(app, state.room_id(), epoch_id, account)?
            .ok_or(ScopedRoomError::Pending { missing: 1 });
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
    if super::key_bundle::epoch_sealing(app, state, epoch)? == EpochSealing::Inline {
        return unsealed_readers(app.store(), state, channel);
    }
    let Some(standing) = governance::bundle_epoch_standing(app, state.room_id(), epoch.epoch_id)?
    else {
        return Err(ScopedRoomError::Pending { missing: 1 });
    };
    Ok(standing
        .owed
        .into_iter()
        .filter_map(|account| {
            state
                .channel_lane_basis(channel, account)
                .map(|membership| (account, membership))
        })
        .collect())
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

#[cfg(test)]
thread_local! {
    /// Test-only: the exposure scans a non-manager's send path ran on this
    /// thread (ROOM-D01's per-send cache).
    static EXPOSURE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_exposure_scan() {
    EXPOSURE_SCANS.with(|scans| scans.set(scans.get() + 1));
}

#[cfg(test)]
pub(super) fn exposure_scans() -> usize {
    EXPOSURE_SCANS.with(std::cell::Cell::get)
}

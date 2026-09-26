//! Channel key epochs and their rotation when a member loses access (ADR
//! 0055 owner decision 20, plan slice S32).
//!
//! [`ScopedRoomUseCases::author_channel_epoch`] authors a channel's next
//! epoch: its first (`INITIAL`) for a channel that has none, else a
//! successor of its current one (`MEMBERSHIP_CHANGED`), under a fresh
//! random key sealed to every current device of every current member
//! holding effective access to the channel, as `CHANNEL_KEY_EPOCH_SEALED`
//! operations chained right after the announcement. Every new channel
//! object is encrypted under the channel's current epoch and binds its id,
//! so what was written before a rotation stays readable to the devices that
//! hold that earlier epoch, and nothing written after it is readable to a
//! device that lost access, whatever ciphertext it obtains.
//!
//! # When a channel rotates
//!
//! A channel needs a new epoch exactly when its current one reached an
//! account that no longer holds effective access there: some admitted
//! sealed key of the epoch targets a device of such an account
//! ([`epoch_refresh`]). Only a `manage_channels` holder announces an epoch,
//! and one rotates in three places:
//!
//! - **Every loss.** A device authoring a kick, a ban, an unassignment, a
//!   role deletion or an Admin removal (`super::denial`, `super::roles`)
//!   that holds `manage_channels` rotates every channel it reads that the
//!   loss leaves exposed -- and any an earlier, unrotated loss left exposed
//!   -- in the same atomic batch as the revocation and its channel cutoff
//!   records, each channel's rotation chained right after its record when
//!   it has one; a revoke of a channel access grant
//!   ([`ScopedRoomUseCases::revoke_channel_access`], ADR 0055 plan slice
//!   S34d) does the same in its own channel.
//! - **The sweep.** A device that admits another device's loss sweeps the
//!   channels it touches a while later (`super::sweep`), rotating each one
//!   still exposed when it holds `manage_channels` there.
//! - **The send path, lazily.** A leave is authored by the leaver, which
//!   holds no `manage_channels` (the owner cannot leave), so nothing rotates
//!   with it, and neither does a kick or ban by a moderator whose roles give
//!   it `kick` or `ban` without `manage_channels` (ADR 0055 plan slice S33b).
//!   Instead every use case that encrypts new content in a channel
//!   -- a message, an edit, attachments -- first runs
//!   [`ScopedRoomUseCases::refresh_channel_epoch`] under the room lock, and
//!   on a `manage_channels` holder's device a channel its state shows
//!   exposed is rotated right there, before anything is encrypted. So the
//!   first time such a device writes in a channel after it admitted a loss
//!   there, the loss is rotated away first -- after the device records, in
//!   that channel, every loss whose author could not (see `super::denial`,
//!   "Channels the author cannot see"). The hook sits in the send path
//!   rather than the session runtime because only the send path is sure to
//!   run before this device encrypts anything new, under the one lock that
//!   also keeps an admission from landing in between; a runtime hook would
//!   race the send it has to precede.
//!
//! A deleted channel, and every channel of a deleted Space, never rotates or
//! reseals in any of the three (ADR 0055 plan slice S41c, owner decision
//! 71): nothing is ever encrypted there again.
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
//! `ALL_RETAINED` (`hub_room::ScopedSpaceState::channel_history`), as the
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
    bounded::BoundedBytes,
    channel_epoch_key_grant::{ChannelEpochKeyGrant, ChannelEpochKeyGrantAad},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    codec::encode_canonical_body,
    ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind, RoomScopedControlAction,
    },
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::{WireVersion, derive_encryption_key_id},
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::{AcceptedRoomAccountAuthority, ScopedChannelHistory, ScopedSpaceState};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, require_admit};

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

/// What `channel_id`'s current epoch needs in `state` -- a fold of the
/// Space and channel scopes -- before anything new is encrypted under it:
/// [`EpochRefresh::Rotate`] once any admitted sealed key of it targets an
/// account without effective access there
/// ([`hub_room::ScopedSpaceState::channel_lane_basis`]), else
/// [`EpochRefresh::Reseal`] for every current member with effective access
/// that no sealed key of it targets at all ([`unsealed_readers`]). Reads
/// only admitted state, so every device with the same state decides the
/// same.
pub(super) fn epoch_refresh(state: &ScopedSpaceState, channel_id: RoomChannelId) -> EpochRefresh {
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return EpochRefresh::Fresh;
    };
    let holders = epoch_holders(state, current.epoch_id);
    let exposed = holders
        .iter()
        .any(|account_id| state.channel_lane_basis(channel_id, *account_id).is_none());
    if exposed {
        return EpochRefresh::Rotate;
    }
    let unsealed = readers_without_key(state, channel_id, &holders);
    if unsealed.is_empty() {
        EpochRefresh::Fresh
    } else {
        EpochRefresh::Reseal(unsealed)
    }
}

/// Every current member with effective access to `channel_id` in `state`
/// that no admitted sealed key of the channel's current epoch targets, each
/// under the membership incarnation it writes under (ADR 0055 plan slice
/// S34d): whom a new access grant's batch, or a join's issuer, seals that
/// epoch to. Empty for a channel with no epoch yet.
pub(super) fn unsealed_readers(
    state: &ScopedSpaceState,
    channel_id: RoomChannelId,
) -> Vec<(AccountId, RoomOperationId)> {
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return Vec::new();
    };
    readers_without_key(state, channel_id, &epoch_holders(state, current.epoch_id))
}

/// Every current member of `state` that reads `channel_id`'s whole retained
/// history, every admitted epoch of it, each under the membership
/// incarnation it reads the channel under (ADR 0055 owner decision 32, plan
/// slice S35; see [`reads_whole_history`]): the owner, every effective Admin
/// and every member whose history there is `ALL_RETAINED`
/// ([`ScopedRoomUseCases::seal_retained_epochs`]).
pub(super) fn history_readers(
    state: &ScopedSpaceState,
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
/// `hub_room::ScopedSpaceState::channel_history`).
pub(super) fn reads_whole_history(
    state: &ScopedSpaceState,
    account_id: AccountId,
    channel_id: RoomChannelId,
) -> bool {
    state.channel_history(account_id, channel_id) == Some(ScopedChannelHistory::AllRetained)
}

/// Every account an admitted sealed key of `epoch_id` targets.
fn epoch_holders(state: &ScopedSpaceState, epoch_id: ChannelKeyEpochId) -> BTreeSet<AccountId> {
    state
        .channel_epoch_key_grants(epoch_id)
        .map(|grant| grant.unsigned.aad.target_account_id)
        .collect()
}

/// Every current member with effective access to `channel_id` outside
/// `holders`, under the membership incarnation it writes under.
fn readers_without_key(
    state: &ScopedSpaceState,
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
/// device holds for it -- the active ones of its current manifest, and every
/// one its governance knows but holds inactive, a revoked device above all.
pub(super) struct AccountDevices {
    pub(super) active: BTreeSet<(DeviceId, u32)>,
    pub(super) inactive: BTreeSet<(DeviceId, u32)>,
}

impl AccountDevices {
    pub(super) fn of(authority: &AcceptedRoomAccountAuthority) -> Self {
        let active: BTreeSet<(DeviceId, u32)> = authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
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
/// one channel on, by the admitted sealed keys of a state -- gathered in one
/// pass over the channel's grants, so a sweep checking many accounts reads
/// them once per channel.
pub(super) struct EpochDeviceHolders {
    holders: BTreeMap<(ChannelKeyEpochId, AccountId), BTreeSet<(DeviceId, u32)>>,
    none: BTreeSet<(DeviceId, u32)>,
}

impl EpochDeviceHolders {
    /// Every grant of every epoch of `channel_id` in `state`.
    pub(super) fn of(state: &ScopedSpaceState, channel_id: RoomChannelId) -> Self {
        let mut holders: BTreeMap<(ChannelKeyEpochId, AccountId), BTreeSet<(DeviceId, u32)>> =
            BTreeMap::new();
        for epoch in state.channel_key_epochs(channel_id) {
            for grant in state.channel_epoch_key_grants(epoch.epoch_id) {
                let aad = &grant.unsigned.aad;
                holders
                    .entry((epoch.epoch_id, aad.target_account_id))
                    .or_default()
                    .insert((aad.target_device_id, aad.target_device_generation));
            }
        }
        Self {
            holders,
            none: BTreeSet::new(),
        }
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
    state: &ScopedSpaceState,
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
    /// number higher. The fresh key is sealed to every current device of
    /// every member holding effective access in `state`, under the
    /// membership incarnation it writes under, the author's own included; a
    /// member whose authority this device cannot resolve is sealed nothing
    /// now, and [`Self::refresh_channel_epoch`] seals the epoch to it once
    /// this device can.
    ///
    /// `context` holds the uncommitted operations of the same batch this
    /// epoch rests on, in dependency order -- a denial and its cutoff records
    /// in this channel -- and `state` must be the fold of the Space and
    /// channel scopes with them ([`authoring::fetch_state_with`]). The
    /// announcement continues this device's chain in the channel scope
    /// after its last operation there ([`authoring::next_step_after`]). The
    /// caller commits [`AuthoredChannelEpoch::operations`] after `context`
    /// in one batch, then caches the key.
    pub(super) fn author_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        context: &[SignedRoomScopedOperation],
        now_ms: u64,
    ) -> Result<AuthoredChannelEpoch, ScopedRoomError> {
        let room_id = state.room_id();
        let account_id = author.account_id();
        let manifest_id = author.current_manifest().manifest_id;
        let channel = authoring::channel_scope(room_id, channel_id);
        let (author_seq, previous, causal_parents) =
            authoring::next_step_after(self.app.store(), channel, account_id, device, context)?;

        let mut entropy = OsEntropy;
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        // A successor of the last possible number keeps that number, which
        // the reducer refuses (`InvalidChannelKeyEpochContext`) below.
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
        let action = ChannelKeyEpochAnnouncementAction {
            version: WireVersion::new(),
            epoch: epoch_body,
            reason,
            previous_epoch_id,
        };
        let control = RoomScopedControlAction::channel_key_epoch(&action)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: channel,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority: authoring::channel_grant_authority(room_id, channel_id)?,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(encode_canonical_body(&control)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let announcement = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        require_admit(state, &announcement)?;

        let epoch_key = ChannelEpochKey::generate(&mut entropy)?;
        let mut grants = Vec::new();
        for (member_account_id, _) in state.members() {
            let Some(membership) = state.channel_lane_basis(channel_id, member_account_id) else {
                continue;
            };
            let member = match self.resolve_authority(room_id, member_account_id) {
                Ok(member) => member,
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => continue,
                Err(other) => return Err(other),
            };
            grants.extend(seal_epoch_to_account(
                device, author, epoch_id, &epoch_key, &member, membership,
            )?);
        }

        let mut batch = context.to_vec();
        batch.push(announcement.clone());
        let sealed = authoring::author_channel_key_epoch_sealed_operations(
            &self.app,
            device,
            room_id,
            channel_id,
            account_id,
            manifest_id,
            &batch,
            grants,
            now_ms,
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
    /// S34a, [`Self::complete_loss_records`]), in a batch of its own. Does
    /// nothing unless the local account holds `manage_channels`, since only
    /// such a holder announces or seals an epoch, nor for a deleted channel
    /// or Space (ADR 0055 plan slice S41c); for any other account it
    /// costs one state read. The caller holds the room lock, so nothing is
    /// admitted between this refresh and the write it precedes.
    pub(super) fn refresh_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let mut state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        let manages_channels = state
            .permission_of(self.local_account_id()?)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        let deleted = state.is_archived() || state.is_channel_archived(channel_id);
        if !manages_channels || deleted {
            return Ok(());
        }
        if self.complete_loss_records(device, room_id, channel_id, None, now_ms)? {
            state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        }
        match epoch_refresh(&state, channel_id) {
            EpochRefresh::Fresh => {}
            EpochRefresh::Rotate => {
                self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
                state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
            }
            EpochRefresh::Reseal(recipients) => {
                self.reseal_channel_epoch(device, &state, channel_id, recipients, now_ms)?;
                state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
            }
        }
        self.reseal_channel_history(device, &state, channel_id, now_ms)
    }

    /// [`Self::refresh_channel_epoch`]'s history reseal (ADR 0055 plan slice
    /// S35): every retained epoch of `channel_id` this device can open,
    /// sealed to every reader of the channel's whole history holding no key
    /// of it ([`history_readers`], [`Self::seal_retained_epochs`]) -- such as
    /// an epoch a join's issuer could not open -- and committed in its own
    /// batch. A channel that never rotated, whose one epoch the refresh
    /// itself reseals, costs nothing more, and one every such reader already
    /// holds every epoch of costs no authority and seals nothing.
    fn reseal_channel_history(
        &self,
        device: &DeviceKeyBundle,
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        if state.channel_key_epochs(channel_id).nth(1).is_none() {
            return Ok(());
        }
        let recipients = history_readers(state, channel_id);
        let lacking = state.channel_key_epochs(channel_id).any(|epoch| {
            let holders = epoch_holders(state, epoch.epoch_id);
            recipients
                .iter()
                .any(|(account_id, _)| !holders.contains(account_id))
        });
        if !lacking {
            return Ok(());
        }
        let room_id = state.room_id();
        let author = self.local_account_authority(room_id)?;
        let grants = self.seal_retained_epochs(device, &author, state, channel_id, &recipients)?;
        let sealed = authoring::author_channel_key_epoch_sealed_operations(
            &self.app,
            device,
            room_id,
            channel_id,
            author.account_id(),
            author.current_manifest().manifest_id,
            &[],
            grants,
            now_ms,
        )?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        // Like a reseal, a key sealed to a member shows nowhere by itself.
        self.commit_operations(room_id, sealed, Vec::new(), &authorities, Vec::new())
    }

    /// [`Self::refresh_channel_epoch`]'s and the sweep's rotation: authors
    /// `channel_id`'s next epoch against `state` and commits it in its own
    /// batch, then caches its key for the write that follows.
    pub(super) fn rotate_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &ScopedSpaceState,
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

    /// [`Self::refresh_channel_epoch`]'s reseal: seals `channel_id`'s
    /// current epoch to `recipients` -- members with effective access holding
    /// no key for it ([`Self::seal_current_epoch`]) -- and commits the seals
    /// in their own batch.
    fn reseal_channel_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        recipients: Vec<(AccountId, RoomOperationId)>,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = state.room_id();
        let author = self.local_account_authority(room_id)?;
        let grants = self.seal_current_epoch(device, &author, state, channel_id, &recipients)?;
        let sealed = authoring::author_channel_key_epoch_sealed_operations(
            &self.app,
            device,
            room_id,
            channel_id,
            author.account_id(),
            author.current_manifest().manifest_id,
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
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        recipients: &[(AccountId, RoomOperationId)],
    ) -> Result<Vec<ChannelEpochKeyGrant>, ScopedRoomError> {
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
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        recipients: &[(AccountId, RoomOperationId)],
    ) -> Result<Vec<ChannelEpochKeyGrant>, ScopedRoomError> {
        let room_id = state.room_id();
        // Resolved only once some epoch lacks a recipient, and once each: a
        // channel whose history already reached everyone costs no authority.
        let mut resolved: BTreeMap<AccountId, Option<Arc<AcceptedRoomAccountAuthority>>> =
            BTreeMap::new();
        let mut grants = Vec::new();
        for epoch in state.channel_key_epochs(channel_id) {
            let holders = epoch_holders(state, epoch.epoch_id);
            let missing: Vec<(AccountId, RoomOperationId)> = recipients
                .iter()
                .filter(|(account_id, _)| !holders.contains(account_id))
                .copied()
                .collect();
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
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        recipient: &AcceptedRoomAccountAuthority,
        holders: &EpochDeviceHolders,
    ) -> Result<Vec<ChannelEpochKeyGrant>, ScopedRoomError> {
        let room_id = state.room_id();
        let account_id = recipient.account_id();
        let Some(membership) = state.channel_lane_basis(channel_id, account_id) else {
            return Ok(Vec::new());
        };
        let Some(current) = state.channel_key_epoch(channel_id) else {
            return Ok(Vec::new());
        };
        let devices = AccountDevices::of(recipient);
        let own = account_id == author.account_id();
        let whole_history = reads_whole_history(state, account_id, channel_id);
        let mut grants = Vec::new();
        for epoch in state.channel_key_epochs(channel_id) {
            let holding = holders.devices(epoch.epoch_id, account_id);
            if devices.active.iter().all(|key| holding.contains(key)) {
                continue;
            }
            let wanted = own
                || epoch.epoch_id == current.epoch_id
                || (whole_history && devices.active.iter().all(|key| !holding.contains(key)));
            if !wanted {
                continue;
            }
            let Some(epoch_key) =
                self.resolve_channel_epoch_key(room_id, channel_id, device, epoch.epoch_id)?
            else {
                continue;
            };
            grants.extend(seal_epoch_to_devices(
                device,
                author,
                epoch.epoch_id,
                &epoch_key,
                recipient,
                membership,
                holding,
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

    /// The rotation a kick or ban carries for one channel (see the module
    /// doc): `channel_id`'s next epoch when, with `context` -- the denial
    /// and its cutoff records there, uncommitted -- the channel's current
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
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state_with(&self.app, room_id, &[space, channel], context)?;
        let deleted = state.is_archived() || state.is_channel_archived(channel_id);
        if deleted || epoch_refresh(&state, channel_id) != EpochRefresh::Rotate {
            return Ok(None);
        }
        self.author_channel_epoch(device, author, &state, channel_id, context, now_ms)
            .map(Some)
    }
}

/// `epoch_key` sealed as `grantor`'s `device` to every current device of
/// `recipient`, under its membership incarnation
/// `recipient_membership_operation_id` (ADR 0055 owner decisions 20, 26 and
/// 31): one [`ChannelEpochKeyGrant`] per device, for
/// [`authoring::author_channel_key_epoch_sealed_operations`] to carry.
pub(super) fn seal_epoch_to_account(
    device: &DeviceKeyBundle,
    grantor: &AcceptedRoomAccountAuthority,
    epoch_id: ChannelKeyEpochId,
    epoch_key: &ChannelEpochKey,
    recipient: &AcceptedRoomAccountAuthority,
    recipient_membership_operation_id: RoomOperationId,
) -> Result<Vec<ChannelEpochKeyGrant>, ScopedRoomError> {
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

/// [`seal_epoch_to_account`] to every current device of `recipient` but those
/// in `holding`, which hold the epoch already (ADR 0055 plan slice S37e).
pub(super) fn seal_epoch_to_devices(
    device: &DeviceKeyBundle,
    grantor: &AcceptedRoomAccountAuthority,
    epoch_id: ChannelKeyEpochId,
    epoch_key: &ChannelEpochKey,
    recipient: &AcceptedRoomAccountAuthority,
    recipient_membership_operation_id: RoomOperationId,
    holding: &BTreeSet<(DeviceId, u32)>,
) -> Result<Vec<ChannelEpochKeyGrant>, ScopedRoomError> {
    let mut entropy = OsEntropy;
    let manifest = recipient.current_manifest();
    let mut grants = Vec::new();
    for entry in manifest.id_body.active_devices.as_slice() {
        if holding.contains(&(entry.device_id, entry.device_generation)) {
            continue;
        }
        let aad = ChannelEpochKeyGrantAad {
            version: WireVersion::new(),
            epoch_id,
            grantor_account_id: grantor.account_id(),
            grantor_device_id: device.device_id(),
            grantor_device_generation: device.generation(),
            grantor_manifest_id: grantor.current_manifest().manifest_id,
            target_account_id: recipient.account_id(),
            target_device_id: entry.device_id,
            target_device_generation: entry.device_generation,
            target_manifest_id: manifest.manifest_id,
            target_encryption_key_id: derive_encryption_key_id(&entry.encryption_public_key),
            recipient_membership_operation_id,
            // ADR 0055 plan slice S27b2: the enclosing
            // `CHANNEL_KEY_EPOCH_SEALED` operation is itself deduplicated and
            // causally ordered, so this per-(grantor, target) sequence no
            // longer orders anything -- see
            // `ChannelEpochKeyGrantAad::validate_shape`, which only requires
            // it nonzero.
            grant_sequence: 1,
        };
        grants.push(hub_crypto::seal_channel_epoch_key_grant(
            device,
            entry.encryption_public_key,
            aad,
            epoch_key,
            &mut entropy,
        )?);
    }
    Ok(grants)
}

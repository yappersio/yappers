//! The account's Space directory, kept by this device (ADR 0055 plan slices
//! S37c and S37d, owner decisions 61, 62 and 67): the Spaces the local
//! account belongs to, as `SPACE_DIRECTORY_JOINED` and `SPACE_DIRECTORY_LEFT`
//! records in the account core that account sync carries to every device of
//! the account. The Space's own operations stay the only membership
//! authority; the directory is navigation data a device with no state of a
//! Space learns it from, and fetches it by (see `super::session_runtime`).
//!
//! # Upkeep
//!
//! [`ScopedRoomUseCases::reconcile_space_directory`] runs as the session
//! runtime starts and on every change of the local account's own membership:
//! for every Space this device's state shows the account a member of, under
//! an incarnation no directory record names, it records `JOINED`; for every
//! incarnation the directory lists live that this device's state shows a
//! leave, kick or ban ended, it records `LEFT` with that reason. It never
//! records a `JOINED` for an incarnation a `LEFT` already ended
//! ([`hub_viewbase::SpaceDirectoryReduction::has_left`]): a rejoin is a new
//! incarnation. Only an explicit rejoin of a Space the directory hides while
//! its governance still holds the account a member lists that incarnation
//! again, with a `JOINED` naming the `LEFT` it overrides
//! ([`ScopedRoomUseCases::record_explicit_rejoin`], or the upkeep once the
//! Space's state teaches the device the live incarnation): a directory `LEFT`
//! never outlives a live incarnation. A leave on
//! this device records its `LEFT` at once ([`ScopedRoomUseCases::record_space_left`],
//! from `super::denial`), with no runtime needed.
//!
//! The owner of a deleted Space cannot leave it, so the upkeep records its
//! `LEFT`, reason `LEFT`, as the owner's own act (P-SPACE-SCALE R-SPACE-4,
//! decision D6a), and never records a `JOINED` for it: it drops out of the
//! owner's directory, and the owner's devices end its sessions. A member
//! keeps a deleted Space, shown deleted, until it leaves by hand.
//!
//! # A LEFT from a sibling
//!
//! A `LEFT` another device of the account recorded hides the Space here,
//! whatever this device's own state still shows: the list leaves it out and
//! the session runtime ends its sessions and dials nobody for it
//! ([`space_hidden`]). Signed history and files stay for a rejoin to reuse.
//! LM-18 reclaims only local read positions and delivery hints of proven
//! LEFT-only rooms; a live or dropped-live rejoin vetoes that reclamation.
//!
//! # Needs sync
//!
//! A Space the directory lists under a live incarnation this device has not
//! admitted -- one it holds nothing of, one the account joined again on
//! another device after a leave or kick this device saw, or one whose
//! acceptance still waits here -- needs to be fetched from the account's
//! other devices or a member ([`space_needs_sync`]). It is never hidden,
//! the session runtime bootstraps it whether this device holds it or not,
//! and the Space list shows it as syncing until the incarnation is
//! admitted here. One the account waits to leave here
//! (`super::pending_leave`, 0.0.1 test #185) is fetched all the same, for
//! its leave to be signed, but shown nowhere.
//!
//! # Origin
//!
//! The local account's membership admitted here for the first time records
//! how this device came to hold the Space
//! (`hub_store::Store::record_room_scoped_room_origin`): created here
//! ([`ScopedRoomUseCases::create_space`]), joined here -- the membership is
//! this device's own acceptance -- or synced, the membership having been
//! made on another device of the account. A synced Space counts the
//! messages created before that first admission as read
//! (`super::projection`).
//!
//! The directory fold is read from the account view, and folded again only
//! when the view changed ([`ScopedRoomUseCases::space_directory`]), with the
//! account's cached authority, so a fold validates no governance again.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::{BoundedVec, LimitError},
    codec::{CanonicalWireError, encode_canonical_body},
    domain::{
        AccountOperationBody, AccountOperationPayload, OperationCausalParents,
        SpaceDirectoryBootstrap, SpaceDirectoryJoined, SpaceDirectoryLeft,
    },
    governance::{DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned},
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId},
    limits::SPACE_DIRECTORY_BOOTSTRAP_HINTS,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedDenialKind, SpaceKind,
        decode_room_scoped_control_action,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::{AccountOperationKind, DeviceOperationKind, SpaceDirectoryLeftReason, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_room::{GovernanceState, GovernanceView};
use hub_store::{
    RoomScopedRoomOrigin, RoomScopedRoomOriginRecord, SourceHead, SourceSelector, SourceStoreError,
    StoreError,
};
use hub_viewbase::SpaceDirectoryReduction;

use crate::{
    AccountCoreRecoveryError, HubApp, RebuildAccountViewError,
    account_view_publication::prepare_account_view_for_reading,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
    },
};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance};

#[cfg(test)]
#[path = "space_directory_tests.rs"]
mod tests;

/// How often authoring the directory's records retries a local source head
/// another write of the account core moved meanwhile, as profile authoring
/// does.
const MAX_SOURCE_HEAD_RETRIES: usize = 4;

#[cfg(test)]
thread_local! {
    static BEFORE_DIRECTORY_PUBLICATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// The directory fold [`ScopedRoomUseCases::space_directory`] caches, with
/// the evidence revision it folded and the id of the account view current
/// then, `None` while the account has none current.
pub(super) struct CachedSpaceDirectory {
    view_id: Option<[u8; 32]>,
    evidence_revision: u64,
    directory: Arc<SpaceDirectoryReduction>,
}

/// One directory record [`ScopedRoomUseCases::reconcile_space_directory`]
/// authors, by what it names: the Space, the membership incarnation, and
/// whether it ends it. The session runtime remembers the ones it authored,
/// so a record whose effect this device somehow does not read back is never
/// authored twice in one run.
pub(super) type DirectoryRecordKey = (RoomId, RoomOperationId, bool);

/// One live Space of a directory as a restored device needs it (rank 35): the incarnation,
/// the Space's kind, members to fetch it from and when the account joined it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecoverableSpace {
    pub(crate) room_id: RoomId,
    pub(crate) membership_operation_id: RoomOperationId,
    pub(crate) kind: SpaceKind,
    pub(crate) hints: Vec<(AccountId, IrohEndpointId)>,
    pub(crate) joined_at_ms: u64,
}

/// One Space a restored device learned: the room, the account's incarnation and members to
/// fetch it from (rank 35).
pub(crate) type RecoveredSpace = (RoomId, RoomOperationId, Vec<(AccountId, IrohEndpointId)>);

/// One record to author.
enum DirectoryRecord {
    Joined(SpaceDirectoryJoined),
    Left(SpaceDirectoryLeft),
}

impl DirectoryRecord {
    fn key(&self) -> DirectoryRecordKey {
        match self {
            Self::Joined(joined) => (joined.room_id, joined.membership_operation_id, false),
            Self::Left(left) => (left.room_id, left.membership_operation_id, true),
        }
    }

    fn payload(&self) -> Result<AccountOperationPayload, SpaceDirectoryError> {
        let (operation_kind, body) = match self {
            Self::Joined(joined) => (
                AccountOperationKind::SPACE_DIRECTORY_JOINED,
                encode_canonical_body(joined)?,
            ),
            Self::Left(left) => (
                AccountOperationKind::SPACE_DIRECTORY_LEFT,
                encode_canonical_body(left)?,
            ),
        };
        Ok(AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind,
            // The directory fold reads no causal parents (ADR 0055 owner
            // decision 61): it is commutative.
            causal_parents: OperationCausalParents::new(Vec::new())?,
            operation_body: AccountOperationBody::new(body)?,
        })
    }
}

/// Why the directory could not be kept.
#[derive(Debug, thiserror::Error)]
pub(super) enum SpaceDirectoryError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error("the local device is not active in the account's current manifest")]
    LocalDeviceInactive,
    #[error("the account core's local source moved too often while recording the directory")]
    ConcurrentSourceUpdates,
    #[error("the local source sequence is exhausted")]
    SourceSequenceExhausted,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    CoreAuthoring(#[from] crate::sync::AccountCoreAuthoringError),
    #[error(transparent)]
    Publication(Box<PublicationError>),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
    #[error("account-core recovery failed")]
    Recovery(#[source] Box<AccountCoreRecoveryError>),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

impl From<AccountCoreRecoveryError> for SpaceDirectoryError {
    fn from(error: AccountCoreRecoveryError) -> Self {
        Self::Recovery(Box::new(error))
    }
}

/// Whether the directory `directory` hides `state`'s Space from
/// `local_account_id` (see the module doc's "A LEFT from a sibling"): the
/// account's current incarnation there, by this device's state, is one a
/// `LEFT` record ended, and the Space needs no sync ([`space_needs_sync`]):
/// a rejoin on another device shows it again.
pub(super) fn space_hidden(
    directory: &SpaceDirectoryReduction,
    state: &GovernanceState,
    local_account_id: AccountId,
) -> bool {
    let room_id = state.room_id();
    state
        .membership(local_account_id)
        .is_some_and(|incarnation| directory.has_left(room_id, incarnation))
        && !space_needs_sync(directory, room_id, Some(state))
}

/// Whether `room_id` needs to be fetched (see the module doc's "Needs
/// sync"): `directory` lists it under a live incarnation `state`, this
/// device's governance of the room, has not admitted -- `None`, or one with
/// no genesis, admits nothing.
pub(super) fn space_needs_sync(
    directory: &SpaceDirectoryReduction,
    room_id: RoomId,
    state: Option<&GovernanceState>,
) -> bool {
    directory.entries().iter().any(|entry| {
        entry.room_id == room_id
            && !state.is_some_and(|state| state.is_admitted(entry.membership_operation_id))
    })
}

/// When `entries` holds an explicit rejoin's acceptance that the Space's
/// governance refused as `TargetAlreadyMember` while the account stayed live
/// there under `incarnation` (see
/// [`ScopedRoomUseCases::record_explicit_rejoin`]). A device that held
/// nothing of the Space learns that refusal only after its session syncs the
/// state, so the upkeep reads it from the directory record the rejoin
/// authored.
fn explicit_rejoin_at(
    state: &GovernanceState,
    entries: &[hub_core::view::SpaceDirectoryView],
    incarnation: RoomOperationId,
) -> Option<u64> {
    entries
        .iter()
        .filter(|entry| {
            entry.membership_operation_id != incarnation
                && state.ineffective_reason(entry.membership_operation_id)
                    == Some(hub_room::ScopedRejectReason::TargetAlreadyMember)
        })
        .map(|entry| entry.joined_at_ms)
        .max()
}

/// Whether this device's state shows the local account left or was removed
/// from `room_id`, or the directory hides the Space here ([`space_hidden`]):
/// a Space code of it joins nobody, and a hidden Space must look like one this
/// device never held (owner decision 2026-10-25). A Space this device holds
/// nothing of, or whose state or directory cannot be read, shows no departure.
pub(crate) fn departed_here(app: &HubApp, room_id: RoomId) -> bool {
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return false;
    };
    let Ok(state) = governance::state(app, room_id) else {
        return false;
    };
    if state.has_joined(local) && !state.is_member(local) {
        return true;
    }
    local_space_directory(app).is_ok_and(|directory| space_hidden(&directory, &state, local))
}

/// [`ScopedRoomUseCases::space_directory`] for a caller that holds only a
/// `&HubApp`: account sync, which tells the Space list when a synced record
/// changed the directory.
pub(crate) fn local_space_directory(
    app: &HubApp,
) -> Result<Arc<SpaceDirectoryReduction>, ScopedRoomError> {
    read_directory_with_reclaimer(app, |account, revision, rooms| {
        app.store()
            .reclaim_departed_room_hints(account, revision, rooms)
    })
}

#[cfg(test)]
thread_local! {
    /// The directory folds this thread ran, for the cost tests.
    static DIRECTORY_FOLDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times this thread folded the Space directory from evidence.
#[cfg(test)]
pub(super) fn directory_folds_for_test() -> u64 {
    DIRECTORY_FOLDS.get()
}

/// The reclaimer is per invocation, so tests can model an ancillary CAS miss
/// or store error without a global fault hook or affecting another app instance.
pub(super) fn read_directory_with_reclaimer(
    app: &HubApp,
    reclaim: impl FnOnce(AccountId, u64, &BTreeSet<RoomId>) -> Result<bool, hub_store::StoreError>,
) -> Result<Arc<SpaceDirectoryReduction>, ScopedRoomError> {
    let account_id = app.scoped_room_runtime.local_account_id(app.store())?;
    let store = app.store();
    let evidence_revision = store.account_views().evidence_revision(account_id)?;
    let view_id = store
        .account_views()
        .current_view(account_id)
        .map_err(|error| {
            tracing::warn!(?error, "scoped rooms: reading the account view failed");
            ScopedRoomError::SpaceDirectoryUnavailable
        })?
        .map(|view| view.state().header_hash);
    let cache = app.scoped_room_runtime.space_directory_cache();
    {
        let cached = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = cached.as_ref()
            && cached.view_id == view_id
            && cached.evidence_revision == evidence_revision
        {
            return Ok(Arc::clone(&cached.directory));
        }
    }
    #[cfg(test)]
    DIRECTORY_FOLDS.set(DIRECTORY_FOLDS.get() + 1);
    // The account's cached authority, when its governance is the stored
    // one, spares the fold validating it again. SW-23: a read, so a
    // relationship publication in flight never refuses it.
    let authority = app.cached_current_authority(account_id).ok().flatten();
    let prepared = prepare_account_view_for_reading(store, account_id, authority.as_deref())
        .map_err(|error| {
            tracing::warn!(?error, "scoped rooms: folding the Space directory failed");
            ScopedRoomError::SpaceDirectoryUnavailable
        })?;
    let directory = Arc::new(prepared.base.space_directory().clone());
    // Only a successful current-account fold supplies LEFT proof. No list-absence,
    // inaccessible-channel or transient read failure can reach this cleanup.
    let reclaimed = if view_id.is_some() {
        match reclaim(account_id, evidence_revision, &directory.departed_rooms()) {
            Ok(true) => true,
            Ok(false) => {
                tracing::debug!(account = ?account_id, "scoped rooms: hint cleanup deferred after concurrent evidence change");
                false
            }
            Err(error) => {
                tracing::warn!(account = ?account_id, ?error, "scoped rooms: hint cleanup failed; retaining directory and retrying later");
                false
            }
        }
    } else {
        false
    };
    if directory.dropped() > 0 {
        tracing::warn!(
            dropped = directory.dropped(),
            "scoped rooms: the Space directory lists more live Spaces than it keeps; the oldest \
             are left out"
        );
    }
    let mut cached = cache.lock().unwrap_or_else(PoisonError::into_inner);
    // The evidence revision moves with every write the fold reads (a
    // publication gate's included), so with or without a current checkpoint
    // it names the evidence folded here: a stale view folds once per
    // revision, not once per read. The checkpoint id stays in the key only
    // because LEFT cleanup needs one: the first read after a checkpoint is
    // published misses this entry and runs it. Deferred cleanup remains
    // uncached so a later read retries it.
    *cached = (reclaimed || view_id.is_none()).then(|| CachedSpaceDirectory {
        view_id,
        evidence_revision,
        directory: Arc::clone(&directory),
    });
    Ok(directory)
}

/// Rank 35: the local account's live Space directory as a device restored from the words
/// alone needs it (`crate::account_restore::spaces`): every live incarnation with the Space's
/// kind, its record's member hints and when it was joined. A Space this device holds nothing
/// of reads as a Space. One state read per listed Space; no per-member work.
pub(crate) fn recoverable_spaces(app: &HubApp) -> Result<Vec<RecoverableSpace>, ScopedRoomError> {
    let local_account_id = app.scoped_room_runtime.local_account_id(app.store())?;
    let directory = local_space_directory(app)?;
    Ok(directory
        .entries()
        .iter()
        .map(|entry| RecoverableSpace {
            room_id: entry.room_id,
            membership_operation_id: entry.membership_operation_id,
            kind: governance::state(app, entry.room_id)
                .ok()
                .and_then(|state| state.space_kind())
                .unwrap_or(SpaceKind::SPACE),
            hints: entry
                .bootstrap
                .as_slice()
                .iter()
                .copied()
                .filter(|(account_id, _)| *account_id != local_account_id)
                .collect(),
            joined_at_ms: entry.joined_at_ms,
        })
        .collect())
}

/// Whether `local_account_id` owns `state`'s Space and it is deleted: the
/// upkeep ends its directory entry (see the module doc).
fn owns_deleted_space(state: &GovernanceState, local_account_id: AccountId) -> bool {
    state.is_archived() && state.owner_account_id() == Some(local_account_id)
}

/// The local account's memberships of `room_id` the directory lists with `peer` among the
/// entry's bootstrap hints: a peer dialing for a Space this device holds nothing of brings
/// it history only when it is hinted there, and only a history holding one of these
/// (0.0.1 test #63).
pub(super) fn bootstrap_memberships(
    entries: &[hub_core::view::SpaceDirectoryView],
    room_id: RoomId,
    peer: AccountId,
) -> Vec<RoomOperationId> {
    entries
        .iter()
        .filter(|entry| {
            entry.room_id == room_id
                && entry
                    .bootstrap
                    .as_slice()
                    .iter()
                    .any(|(account_id, _)| *account_id == peer)
        })
        .map(|entry| entry.membership_operation_id)
        .collect()
}

/// The listed membership ids of `room_id`'s directory entries.
pub(super) fn listed_memberships(
    entries: &[hub_core::view::SpaceDirectoryView],
    room_id: RoomId,
) -> Vec<RoomOperationId> {
    entries
        .iter()
        .filter(|entry| entry.room_id == room_id)
        .map(|entry| entry.membership_operation_id)
        .collect()
}

/// Whether `directory` lists `room_id` under any live incarnation.
pub(super) fn directory_lists(directory: &SpaceDirectoryReduction, room_id: RoomId) -> bool {
    directory
        .entries()
        .iter()
        .any(|entry| entry.room_id == room_id)
}

/// Once per room/batch: only a current verified LEFT-only fold suppresses new
/// local hints. Missing authority/checkpoint or a concurrent write proves nothing.
pub(super) fn departure_is_proven(app: &HubApp, room_id: RoomId) -> bool {
    matches!(
        read_hint_admission(app, room_id),
        ReadHintAdmission::Departed
    )
}

/// A write admission also records the evidence revision behind its proof.
/// Checkpoint presence is part of the token: a same-revision rebuild may
/// make LEFT cleanup actionable before a paused hint writer resumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadHintAdmission {
    Current(hub_store::RoomScopedReadHintEvidence),
    Departed,
    Deferred,
}

pub(super) fn read_hint_admission(app: &HubApp, room_id: RoomId) -> ReadHintAdmission {
    let Ok(account) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return ReadHintAdmission::Deferred;
    };
    let store = app.store();
    let Ok(before) = store.room_scoped_read_hint_evidence(account) else {
        return ReadHintAdmission::Deferred;
    };
    let Ok(directory) = local_space_directory(app) else {
        return ReadHintAdmission::Deferred;
    };
    let current = store
        .room_scoped_read_hint_evidence(account)
        .is_ok_and(|after| before == after);
    if !current {
        ReadHintAdmission::Deferred
    } else if directory.is_departed(room_id) {
        ReadHintAdmission::Departed
    } else {
        ReadHintAdmission::Current(before)
    }
}

impl ScopedRoomUseCases {
    /// The local account's Space directory fold (ADR 0055 plan slice S37c):
    /// its live incarnations, and which ones a `LEFT` ended. Folded from the
    /// account core's evidence, and cached while the account's evidence
    /// revision and current checkpoint ID (or the lack of one) stay the same.
    /// Every evidence write moves the revision, so a stale view folds once
    /// per write, not once per read. Refused with
    /// [`ScopedRoomError::SpaceDirectoryUnavailable`] when the account view
    /// cannot be read or folded. `pub(crate)` for account sync, which tells
    /// the Space list when a synced record changed the directory.
    pub(crate) fn space_directory(&self) -> Result<Arc<SpaceDirectoryReduction>, ScopedRoomError> {
        local_space_directory(&self.app)
    }

    /// Brings the local account's Space directory in line with this device's
    /// Space states (see the module doc's "Upkeep"), as `device`, at
    /// `now_ms`: a `JOINED` for every membership no record names yet -- with
    /// up to four member device endpoints as hints, the member who invited
    /// the account and then `recent_peers` first -- and a `LEFT` for every
    /// live incarnation a denial ended here. `authored` holds the records
    /// this caller already authored, which are not authored again, and gains
    /// the ones authored now. The owner of a deleted Space records its `LEFT`
    /// and no `JOINED` (see the module doc). A Space whose state or hints
    /// cannot be read is logged and skipped, the others kept. Returns how
    /// many records it authored.
    pub(super) fn reconcile_space_directory(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
        recent_peers: impl Fn(RoomId) -> Vec<AccountId>,
        authored: &mut BTreeSet<DirectoryRecordKey>,
    ) -> Result<usize, SpaceDirectoryError> {
        let _ = self.local_account_id()?;
        let directory = self.space_directory()?;
        let mut rooms = self
            .app
            .store()
            .room_scoped_known_rooms()
            .map_err(ScopedRoomError::from)?;
        rooms.extend(directory.entries().iter().map(|entry| entry.room_id));
        self.reconcile_space_directory_for_rooms(device, now_ms, recent_peers, authored, rooms)
    }

    /// [`Self::reconcile_space_directory`] with no member hints, for tests outside this module.
    #[cfg(test)]
    pub(crate) fn reconcile_space_directory_for_test(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> usize {
        self.reconcile_space_directory(device, now_ms, |_| Vec::new(), &mut BTreeSet::new())
            .expect("the Space directory reconciles")
    }

    /// Reconciles only the supplied rooms after an event; startup retains the full scan.
    pub(super) fn reconcile_space_directory_for_rooms(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
        recent_peers: impl Fn(RoomId) -> Vec<AccountId>,
        authored: &mut BTreeSet<DirectoryRecordKey>,
        rooms: impl IntoIterator<Item = RoomId>,
    ) -> Result<usize, SpaceDirectoryError> {
        let local_account_id = self.local_account_id()?;
        let directory = self.space_directory()?;
        let rooms: BTreeSet<_> = rooms.into_iter().collect();
        let entries_for = |room: RoomId| {
            let entries = directory.entries();
            let first = entries.partition_point(|entry| entry.room_id < room);
            let last = entries.partition_point(|entry| entry.room_id <= room);
            &entries[first..last]
        };
        let mut lefts = Vec::new();
        for entry in rooms.iter().flat_map(|room| entries_for(*room)) {
            let room_id = entry.room_id;
            let incarnation = entry.membership_operation_id;
            let state = match self.space_state(room_id) {
                Some(state) => state,
                None => continue,
            };
            // An incarnation this device has not admitted ended nowhere it
            // knows of: the Space needs sync instead.
            if !state.is_admitted(incarnation) {
                continue;
            }
            let reason = if state.membership(local_account_id) == Some(incarnation) {
                // Still a member here: only the owner of a deleted Space
                // ends it.
                if !owns_deleted_space(&state, local_account_id) {
                    continue;
                }
                SpaceDirectoryLeftReason::LEFT
            } else {
                match self.incarnation_end(&state, incarnation) {
                    Ok(Some(reason)) => reason,
                    Ok(None) => continue,
                    Err(error) => {
                        tracing::warn!(
                            room = ?room_id,
                            ?error,
                            "scoped rooms: reading how a Space membership ended failed; \
                             skipping it"
                        );
                        continue;
                    }
                }
            };
            lefts.push(DirectoryRecord::Left(SpaceDirectoryLeft {
                version: WireVersion::new(),
                room_id,
                membership_operation_id: incarnation,
                reason,
                ext: Default::default(),
            }));
        }
        let mut joins = Vec::new();
        // 0.0.1 test #63: a live record that hints at nobody -- a Space the account created, or
        // joined before its first record could name a member -- is restated once with the
        // members known now, so a device restored after every other one is gone still has a
        // member to fetch the Space from. Never filtered by `authored`, whose key the first
        // record shares; it stops as soon as the restated record is read back.
        let mut restated = Vec::new();
        // After the record it restates, which the directory then selects as the latest.
        let mut restated_at = now_ms;
        for room_id in rooms {
            let Some(state) = self.space_state(room_id) else {
                continue;
            };
            let Some(incarnation) = state.membership(local_account_id) else {
                continue;
            };
            let live = entries_for(room_id)
                .iter()
                .find(|entry| entry.membership_operation_id == incarnation);
            if let Some(entry) = live
                && !owns_deleted_space(&state, local_account_id)
                && entry
                    .bootstrap
                    .as_slice()
                    .iter()
                    .all(|(account_id, _)| *account_id == local_account_id)
            {
                let bootstrap =
                    self.bootstrap_hints(&state, incarnation, &recent_peers(room_id))?;
                if !bootstrap.as_slice().is_empty() {
                    restated_at = restated_at.max(entry.joined_at_ms.saturating_add(1));
                    restated.push(DirectoryRecord::Joined(SpaceDirectoryJoined {
                        version: WireVersion::new(),
                        room_id,
                        membership_operation_id: incarnation,
                        bootstrap,
                        ext: Default::default(),
                    }));
                }
            }
            // An explicit rejoin whose acceptance the Space refused as
            // `TargetAlreadyMember` lists the live incarnation again over the
            // `LEFT` that hid it, once sync has taught this device that
            // incarnation (see `record_explicit_rejoin`). Only a `LEFT` the
            // acceptance had already seen is overridden.
            let rejoin_at = if live.is_none() && directory.has_left(room_id, incarnation) {
                explicit_rejoin_at(&state, entries_for(room_id), incarnation).filter(|rejoin_at| {
                    directory
                        .latest_left_at_ms(room_id, incarnation)
                        .is_some_and(|left_at| left_at < *rejoin_at)
                })
            } else {
                None
            };
            let relists_left = rejoin_at.and_then(|_| directory.latest_left(room_id, incarnation));
            // A record names it already -- live, dropped past the
            // directory's bound, or ended -- or it is the owner's deleted
            // Space.
            if live.is_some()
                || directory.is_dropped(room_id, incarnation)
                || (directory.has_left(room_id, incarnation) && relists_left.is_none())
                || owns_deleted_space(&state, local_account_id)
            {
                continue;
            }
            let bootstrap = self.bootstrap_hints(&state, incarnation, &recent_peers(room_id))?;
            joins.push(DirectoryRecord::Joined(SpaceDirectoryJoined {
                version: WireVersion::new(),
                room_id,
                membership_operation_id: incarnation,
                bootstrap,
                ext: hub_core::domain::SpaceDirectoryJoinedExt {
                    relists_left,
                    ..Default::default()
                },
            }));
        }
        let records: Vec<DirectoryRecord> = lefts
            .into_iter()
            .chain(joins)
            .filter(|record| !authored.contains(&record.key()))
            .collect();
        let keys: Vec<DirectoryRecordKey> = records.iter().map(DirectoryRecord::key).collect();
        let count = self.author_directory_records(device, &records, now_ms)?;
        authored.extend(keys);
        let restated = self.author_directory_records(device, &restated, restated_at)?;
        Ok(count + restated)
    }

    /// ADR 0055 plan slice S37c: the local account's own leave of `room_id`,
    /// ending `incarnation`, recorded in its Space directory at once as
    /// `device` -- the hook `super::denial`'s leave calls once its batch
    /// committed. The committed leave proves the incarnation ended even if
    /// its JOINED has not arrived or was dropped from the displayed directory.
    pub(super) fn record_space_left(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        incarnation: RoomOperationId,
        now_ms: u64,
    ) -> Result<(), SpaceDirectoryError> {
        let directory = self.space_directory()?;
        if directory.has_left(room_id, incarnation) {
            return Ok(());
        }
        let record = DirectoryRecord::Left(SpaceDirectoryLeft {
            version: WireVersion::new(),
            room_id,
            membership_operation_id: incarnation,
            reason: SpaceDirectoryLeftReason::LEFT,
            ext: Default::default(),
        });
        self.author_directory_records(device, &[record], now_ms)
            .map(|_| ())
    }

    /// 0.0.1 test #185: the owner's leave of its own Space, which an owner
    /// cannot sign (`super::pending_leave`): a `LEFT` for every incarnation
    /// of `state`'s Space the directory lists live, and for the account's
    /// current one there, recorded as `device` at `now_ms`, as the upkeep
    /// does for the owner's deleted Space. No device of the account fetches
    /// or shows the Space any more ([`space_hidden`]); its members are told
    /// nothing.
    pub(super) fn drop_space_from_directory(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = state.room_id();
        let directory = self.space_directory()?;
        let incarnations: BTreeSet<RoomOperationId> =
            listed_memberships(directory.entries(), room_id)
                .into_iter()
                .chain(state.membership(self.local_account_id()?))
                .filter(|incarnation| !directory.has_left(room_id, *incarnation))
                .collect();
        let records: Vec<DirectoryRecord> = incarnations
            .into_iter()
            .map(|membership_operation_id| {
                DirectoryRecord::Left(SpaceDirectoryLeft {
                    version: WireVersion::new(),
                    room_id,
                    membership_operation_id,
                    reason: SpaceDirectoryLeftReason::LEFT,
                    ext: Default::default(),
                })
            })
            .collect();
        let authored = self.author_directory_records(device, &records, now_ms);
        // The session runtime ends the Space's sessions and dials nobody for it.
        self.app.scoped_room_runtime.membership_changes().publish();
        authored.map(|_| ()).map_err(|error| match error {
            SpaceDirectoryError::Room(error) => error,
            error => {
                tracing::warn!(
                    room = ?room_id,
                    ?error,
                    "scoped rooms: dropping the owner's Space from the directory failed"
                );
                ScopedRoomError::SpaceDirectoryUnavailable
            }
        })
    }

    /// 0.0.1 test #75: tries `room_id`, a Space this device is still
    /// fetching, again now: its last attempt becomes now and the session
    /// runtime dials at once instead of waiting out its retries. A Space
    /// that needs no sync is left alone.
    pub fn retry_syncing_space(&self, room_id: RoomId) -> Result<(), ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let directory = self.space_directory()?;
        let state = governance::state(&self.app, room_id)?;
        if !space_needs_sync(&directory, room_id, Some(&state)) {
            return Ok(());
        }
        let runtime = &self.app.scoped_room_runtime;
        if let Some(now_ms) = super::session_runtime::current_time_ms() {
            runtime.note_bootstrap_retry(room_id, now_ms);
        }
        runtime.request_push_catchup();
        let _ = self.app.publish_state_invalidation(
            local_account_id,
            [crate::StateInvalidationScope::SpaceList],
        );
        Ok(())
    }

    /// Preserve an explicit rejoin before the hidden-directory guard sees its session:
    /// `acceptance`, the local account's acceptance of `ticket`, is kept for sync to deliver
    /// and listed live in the directory when the directory hides the Space here, or lists it
    /// only as left (0.0.1 test #186: a device that holds nothing of the Space, whose state
    /// would otherwise arrive hidden). Whether it recorded the rejoin.
    pub(super) fn record_explicit_rejoin(
        &self,
        device: &DeviceKeyBundle,
        ticket: &super::ScopedInviteTicket,
        acceptance: SignedRoomScopedOperation,
        now_ms: u64,
    ) -> Result<bool, SpaceDirectoryError> {
        let state = governance::state(&self.app, ticket.room_id)?;
        let directory = self.space_directory()?;
        if !space_hidden(&directory, &state, self.local_account_id()?)
            && !directory.is_departed(ticket.room_id)
        {
            return Ok(false);
        }
        let incarnation = acceptance.unsigned.operation_id;
        // An already-member answer does not retain the acceptance on the issuer.
        // Keep our signed intent through normal admission so sync can deliver it.
        let report = self.import_operations(
            ticket.room_id,
            vec![ticket.invite_operation.clone(), acceptance],
            Vec::new(),
        )?;
        let state = governance::state(&self.app, ticket.room_id)?;
        // An account the Space's governance still holds a member -- only the
        // directory recorded it as left -- founds no second incarnation (ADR
        // 0054 `TargetAlreadyMember`, deep audit 2026-11-12, H1): the live one
        // is listed again, since a directory LEFT never outlives a live
        // incarnation.
        let still_member = state.membership(self.local_account_id()?).filter(|_| {
            state.ineffective_reason(incarnation)
                == Some(hub_room::ScopedRejectReason::TargetAlreadyMember)
        });
        // The joined record names the left record it overrides, so every
        // device of the account lists the incarnation again.
        let mut relists_left = None;
        let incarnation = match still_member {
            Some(current) => {
                relists_left = self.space_directory()?.latest_left(ticket.room_id, current);
                current
            }
            None if !report.rejected.is_empty()
                || (state.is_admitted(incarnation) && !state.is_effective(incarnation)) =>
            {
                return Err(ScopedRoomError::SpaceDirectoryUnavailable.into());
            }
            None => incarnation,
        };
        drop(state);
        let bootstrap = ticket
            .issuer_endpoint_hint
            .as_ref()
            .map(|hint| {
                (
                    ticket.invite_operation.unsigned.id_body.author_account_id,
                    hint.iroh_endpoint_id(),
                )
            })
            .into_iter()
            .collect();
        // Pending membership still needs metadata sync; this navigation record
        // grants no Space permissions and leaves admission unchanged.
        self.author_directory_records(
            device,
            &[DirectoryRecord::Joined(SpaceDirectoryJoined {
                version: WireVersion::new(),
                room_id: ticket.room_id,
                membership_operation_id: incarnation,
                bootstrap: BoundedVec::new(bootstrap)?,
                ext: hub_core::domain::SpaceDirectoryJoinedExt {
                    relists_left,
                    ..Default::default()
                },
            })],
            now_ms,
        )?;
        Ok(true)
    }

    /// Rank 35, a friend's side of a restored account's SPACES ask: the Spaces of this
    /// account's live directory whose governance here holds both this account and `peer` as
    /// live members, each under the incarnation of `peer`. A Space `peer` is not a member of
    /// is never named. This device itself is the first hint, then other members, never `peer`.
    pub(crate) fn spaces_shared_with(
        &self,
        peer: AccountId,
    ) -> Result<Vec<RecoverableSpace>, ScopedRoomError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let local_account_id = identity.account_id();
        if peer == local_account_id {
            return Ok(Vec::new());
        }
        let directory = self.space_directory()?;
        let mut spaces = Vec::new();
        let mut seen = BTreeSet::new();
        for entry in directory.entries() {
            if !seen.insert(entry.room_id) {
                continue;
            }
            let Ok(state) = governance::state(&self.app, entry.room_id) else {
                continue;
            };
            let Some(incarnation) = state.membership(peer) else {
                continue;
            };
            if !state.is_member(peer) || !state.is_member(local_account_id) {
                continue;
            }
            let mut hints = vec![(local_account_id, identity.iroh_endpoint_id())];
            hints.extend(
                self.bootstrap_hints(&state, incarnation, &[])
                    .map(BoundedVec::into_inner)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(account_id, _)| *account_id != peer),
            );
            hints.truncate(SPACE_DIRECTORY_BOOTSTRAP_HINTS);
            spaces.push(RecoverableSpace {
                room_id: entry.room_id,
                membership_operation_id: incarnation,
                kind: state.space_kind().unwrap_or(SpaceKind::SPACE),
                hints,
                joined_at_ms: entry.joined_at_ms,
            });
        }
        Ok(spaces)
    }

    /// Rank 35: lists the Spaces a restored device learned (from its mailbox recovery record,
    /// a friend or the DHT) in the account's directory as `device` at `now_ms`, so the device
    /// fetches them as syncing Spaces under the account's existing membership. Idempotent:
    /// an incarnation a `LEFT` ended, one dropped past the directory's bound, or one this
    /// device's own state shows ended is skipped, and one the directory lists already is
    /// restated only when `hints` adds members its record does not hint at (a friend that
    /// shares the Space must be hinted to bring its history). Returns how many records it
    /// authored.
    pub(crate) fn record_recovered_spaces(
        &self,
        device: &DeviceKeyBundle,
        entries: &[RecoveredSpace],
        now_ms: u64,
    ) -> Result<usize, ScopedRoomError> {
        self.record_recovered_spaces_inner(device, entries, now_ms)
            .map_err(|error| match error {
                SpaceDirectoryError::Room(error) => error,
                error => {
                    tracing::warn!(?error, "scoped rooms: recording recovered Spaces failed");
                    ScopedRoomError::SpaceDirectoryUnavailable
                }
            })
    }

    fn record_recovered_spaces_inner(
        &self,
        device: &DeviceKeyBundle,
        entries: &[RecoveredSpace],
        now_ms: u64,
    ) -> Result<usize, SpaceDirectoryError> {
        let local_account_id = self.local_account_id()?;
        let directory = self.space_directory()?;
        let mut records = Vec::new();
        let mut at = now_ms;
        let mut keys = BTreeSet::new();
        for (room_id, incarnation, hints) in entries {
            let (room_id, incarnation) = (*room_id, *incarnation);
            if !keys.insert((room_id, incarnation))
                || directory.has_left(room_id, incarnation)
                || directory.is_dropped(room_id, incarnation)
            {
                continue;
            }
            if let Ok(state) = governance::state(&self.app, room_id)
                && state.is_admitted(incarnation)
                && state.membership(local_account_id) != Some(incarnation)
            {
                continue;
            }
            let live = directory.entries().iter().find(|entry| {
                entry.room_id == room_id && entry.membership_operation_id == incarnation
            });
            let mut chosen: BTreeMap<AccountId, IrohEndpointId> = BTreeMap::new();
            for (account_id, endpoint_id) in hints {
                if chosen.len() == SPACE_DIRECTORY_BOOTSTRAP_HINTS {
                    break;
                }
                if *account_id != local_account_id {
                    chosen.entry(*account_id).or_insert(*endpoint_id);
                }
            }
            if let Some(entry) = live {
                let known: BTreeSet<AccountId> = entry
                    .bootstrap
                    .as_slice()
                    .iter()
                    .map(|(account_id, _)| *account_id)
                    .collect();
                if chosen.keys().all(|account_id| known.contains(account_id)) {
                    continue;
                }
                for (account_id, endpoint_id) in entry.bootstrap.as_slice() {
                    if chosen.len() == SPACE_DIRECTORY_BOOTSTRAP_HINTS {
                        break;
                    }
                    if *account_id != local_account_id {
                        chosen.entry(*account_id).or_insert(*endpoint_id);
                    }
                }
                // After the record it restates, which the directory then selects.
                at = at.max(entry.joined_at_ms.saturating_add(1));
            }
            records.push(DirectoryRecord::Joined(SpaceDirectoryJoined {
                version: WireVersion::new(),
                room_id,
                membership_operation_id: incarnation,
                bootstrap: BoundedVec::new(chosen.into_iter().collect())?,
                ext: Default::default(),
            }));
        }
        let authored = self.author_directory_records(device, &records, at)?;
        if authored > 0 {
            self.app.scoped_room_runtime.membership_changes().publish();
        }
        Ok(authored)
    }

    /// ADR 0055 plan slice S37d: records how this device came to hold
    /// `room_id` (see the module doc's "Origin") once `admitted`, operations
    /// an admission just newly admitted there, holds the local account's
    /// membership: its Space's genesis, or its acceptance of an invite. Made
    /// by this device -- its own acceptance returning through the join
    /// exchange -- it was joined here; made by another device of the account,
    /// it was synced here, whether the directory lists it yet or not.
    pub(super) fn record_admitted_membership_origin(
        &self,
        room_id: RoomId,
        admitted: &[SignedRoomScopedOperation],
    ) {
        let Ok(Some(identity)) = self.app.store().local_identity() else {
            return;
        };
        let local_account_id = identity.account_id();
        let membership =
            admitted.iter().find(
                |operation| match decode_room_scoped_control_action(operation) {
                    Ok(DecodedRoomScopedControlAction::SpaceCreated(_)) => {
                        operation.unsigned.id_body.author_account_id == local_account_id
                    }
                    Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(action)) => {
                        action.target_account_id == local_account_id
                    }
                    _ => false,
                },
            );
        let Some(membership) = membership else {
            return;
        };
        let origin = if membership.unsigned.id_body.author_device_id == identity.device_id() {
            RoomScopedRoomOrigin::Joined
        } else {
            RoomScopedRoomOrigin::Synced
        };
        self.record_space_origin(room_id, origin);
    }

    /// Records `origin` as how this device came to hold `room_id`, at the
    /// wall clock. The first record is final
    /// (`hub_store::Store::record_room_scoped_room_origin`). Best-effort: what
    /// it follows has committed, and a Space with no record reads every
    /// message as unread, as before plan slice S37d.
    pub(super) fn record_space_origin(&self, room_id: RoomId, origin: RoomScopedRoomOrigin) {
        let Some(first_admitted_ms) = super::session_runtime::current_time_ms() else {
            return;
        };
        let record = RoomScopedRoomOriginRecord {
            origin,
            first_admitted_ms,
        };
        if let Err(error) = self
            .app
            .store()
            .record_room_scoped_room_origin(room_id, record)
        {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped rooms: recording a Space's origin failed"
            );
        }
    }

    /// `room_id`'s governance by this device, or `None` when it cannot be
    /// read (logged).
    fn space_state(&self, room_id: RoomId) -> Option<Arc<GovernanceState>> {
        match governance::state(&self.app, room_id) {
            Ok(state) => Some(state),
            Err(error) => {
                tracing::warn!(
                    room = ?room_id,
                    ?error,
                    "scoped rooms: reading a Space's state for the directory failed"
                );
                None
            }
        }
    }

    /// How the local account's `incarnation` ended by `state`, its Space's
    /// governance, if a denial this device admitted with effect ended it: its
    /// own leave, or a kick or ban. `None` while nothing here ended it.
    fn incarnation_end(
        &self,
        state: &GovernanceState,
        incarnation: RoomOperationId,
    ) -> Result<Option<SpaceDirectoryLeftReason>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let ended = state
            .incarnation_denials(local_account_id, incarnation)
            .filter_map(|denial_id| state.denial(denial_id))
            .find(|denial| denial.ended.contains(&incarnation));
        Ok(ended.map(|denial| {
            if denial.kind == RoomScopedDenialKind::MEMBER_LEFT {
                SpaceDirectoryLeftReason::LEFT
            } else {
                SpaceDirectoryLeftReason::REMOVED
            }
        }))
    }

    /// Up to [`SPACE_DIRECTORY_BOOTSTRAP_HINTS`] current members of `state`'s
    /// Space other than the local account, each with one device endpoint
    /// this device holds its authority for: the member whose invite
    /// `incarnation` accepted first, then `recent`, then the rest in account
    /// order. Hints only: a device that fetches the Space by one still
    /// verifies everything it receives. What cannot be read -- the
    /// acceptance, or one member's endpoints -- is left out.
    fn bootstrap_hints(
        &self,
        state: &GovernanceState,
        incarnation: RoomOperationId,
        recent: &[AccountId],
    ) -> Result<SpaceDirectoryBootstrap, LimitError> {
        let room_id = state.room_id();
        let Ok(local_account_id) = self.local_account_id() else {
            return BoundedVec::new(Vec::new());
        };
        let space = authoring::space_scope(room_id);
        let inviter = authoring::find_scope_operation(self.app.store(), space, incarnation)
            .ok()
            .flatten()
            .and_then(
                |acceptance| match decode_room_scoped_control_action(&acceptance) {
                    Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(action)) => {
                        state.invite(action.invite_operation_id)
                    }
                    _ => None,
                },
            )
            .map(|invite| invite.issuer_account_id);
        let mut order: Vec<AccountId> = inviter.into_iter().collect();
        order.extend(recent.iter().copied());
        order.extend(state.members().map(|(account_id, _)| account_id));
        let mut chosen: BTreeMap<AccountId, IrohEndpointId> = BTreeMap::new();
        for account_id in order {
            if chosen.len() == SPACE_DIRECTORY_BOOTSTRAP_HINTS {
                break;
            }
            if account_id == local_account_id
                || chosen.contains_key(&account_id)
                || !state.is_member(account_id)
            {
                continue;
            }
            match self.peer_active_endpoint_ids(room_id, account_id) {
                Ok(endpoints) => {
                    if let Some(endpoint_id) = endpoints.into_iter().next() {
                        chosen.insert(account_id, endpoint_id);
                    }
                }
                Err(error) => tracing::debug!(
                    room = ?room_id,
                    account = ?account_id,
                    ?error,
                    "scoped rooms: reading a member's endpoints for a hint failed"
                ),
            }
        }
        BoundedVec::new(chosen.into_iter().collect())
    }

    /// Signs `records` as `device` and publishes them into the account core,
    /// one after the other on this device's local source, then rebuilds the
    /// account view so the directory reads them. Each record is authored on a
    /// prepared, unpublished view, as profile authoring does, so a view
    /// publication that loses to another evidence write no longer fails the
    /// batch, and a source head such a write moved is retried. A batch can
    /// still fail midway after earlier records committed -- a relationship
    /// publication in flight, a fifth head conflict, a recovery, signing or
    /// publication error. That is safe: a rerun skips what committed. A
    /// partial batch is never `Ok`, since upkeep then marks all its records
    /// authored. Returns how many it published.
    fn author_directory_records(
        &self,
        device: &DeviceKeyBundle,
        records: &[DirectoryRecord],
        now_ms: u64,
    ) -> Result<usize, SpaceDirectoryError> {
        if records.is_empty() {
            return Ok(0);
        }
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let account_id = identity.account_id();
        let selector = SourceSelector {
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let actor = DocumentActor::new(device.device_id(), device.generation())?;
        let mut published = 0;
        let mut retries = 0;
        while published < records.len() {
            let prepared = self.app.prepare_rebuilt_account_view(account_id)?;
            let target = prepared.core_authoring_target()?;
            let descriptor = target.descriptor().clone();
            let reduction = &prepared.base;
            let manifest = &reduction.snapshot().id_body.manifest;
            let active = manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == device.device_id()
                        && entry.device_generation == device.generation()
                        && entry.signing_public_key == device.signing_key().public_key()
                });
            if !active {
                return Err(SpaceDirectoryError::LocalDeviceInactive);
            }
            let expected_head = self.app.store().local_sources().head(selector)?;
            let reduced_head = reduction
                .snapshot()
                .id_body
                .source_heads
                .as_slice()
                .iter()
                .find(|head| {
                    head.device_id == selector.device_id
                        && head.device_generation == selector.device_generation
                })
                .map(|head| SourceHead {
                    source_seq: head.source_seq,
                    operation_id: head.operation_id,
                });
            if reduced_head != expected_head {
                retries += 1;
                if retries > MAX_SOURCE_HEAD_RETRIES {
                    return Err(SpaceDirectoryError::ConcurrentSourceUpdates);
                }
                continue;
            }
            self.app
                .recover_local_account_core_target(identity, &target)?;
            let operation = sign_directory_record(
                device,
                manifest.manifest_id,
                &descriptor,
                expected_head,
                &records[published],
                now_ms,
            )?;
            let local = &operation;
            #[cfg(test)]
            if let Some(before) = BEFORE_DIRECTORY_PUBLICATION.with(|hook| hook.borrow_mut().take())
            {
                before();
            }
            match self.app.local_documents().publish_at_governance_frontier(
                local,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor.clone(),
                actor.clone(),
                DocumentLimits::production(),
            ) {
                Ok(_) => published += 1,
                // Idempotent append checks an occupied slot before checking its head.
                // A competing write must refresh the source before the next signature.
                Err(PublicationError::Source(ref error))
                    if matches!(error, SourceStoreError::HeadConflict { .. })
                        || (matches!(error, SourceStoreError::DuplicateOperation)
                            && self.app.store().local_sources().head(selector)?
                                != expected_head) =>
                {
                    retries += 1;
                    if retries > MAX_SOURCE_HEAD_RETRIES {
                        return Err(SpaceDirectoryError::ConcurrentSourceUpdates);
                    }
                }
                Err(error) => return Err(SpaceDirectoryError::Publication(Box::new(error))),
            }
        }
        // Every record of the batch is committed, so a view rebuild that still fails here is
        // logged, not reported: the records' writes dropped the stored view, and its next
        // reader rebuilds it.
        if let Err(error) = crate::account_view_publication::retry_view_publication(|| {
            self.app.rebuild_account_view(account_id)
        }) {
            tracing::warn!(
                account = ?account_id,
                ?error,
                "scoped rooms: directory records committed; view rebuild deferred"
            );
        }
        // Apply local departure cleanup before returning; sibling imports and restart
        // catch-up apply the same proof at their next directory read.
        if let Err(error) = self.space_directory() {
            tracing::warn!(account = ?account_id, ?error, "scoped rooms: directory records committed; hint cleanup deferred");
        }
        self.app.notify_account_projection_changed(account_id);
        let _ = self
            .app
            .publish_state_invalidation(account_id, [crate::StateInvalidationScope::SpaceList]);
        // Rank 35: the recovery record and path 3 carry the directory; one batched republish.
        crate::account_restore::spaces::directory_changed(&self.app);
        Ok(published)
    }
}

/// One directory record signed as `device`'s next operation on its local
/// account-core source after `expected_head`, under `manifest_id`.
fn sign_directory_record(
    device: &DeviceKeyBundle,
    manifest_id: hub_core::ids::ManifestId,
    descriptor: &AccountDocumentDescriptor,
    expected_head: Option<SourceHead>,
    record: &DirectoryRecord,
    now_ms: u64,
) -> Result<SignedOp, SpaceDirectoryError> {
    let source_seq = match expected_head {
        Some(head) => head
            .source_seq
            .checked_add(1)
            .ok_or(SpaceDirectoryError::SourceSequenceExhausted)?,
        None => 1,
    };
    let payload = record.payload()?;
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id: expected_head.map(|head| head.operation_id),
        created_at_ms: now_ms,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload)?)?,
    };
    Ok(device.sign_operation(SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: hub_core::governance::derive_operation_id(&id_body)?,
        id_body,
    })?)
}

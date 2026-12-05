//! Governance checkpoints this device writes and attests
//! (P-SPACE-CHECKPOINTS sections 3 and 6, slice SC4).
//!
//! **When.** A checkpoint of the Space is due once
//! `GOVERNANCE_CHECKPOINT_DUE_RECORDS` records, or
//! `GOVERNANCE_CHECKPOINT_DUE_BYTES` of them, lie above its newest effective
//! one, counted from what the evaluator holds, never a clock
//! ([`governance::checkpoint_due`]). Every member may write it: a checkpoint
//! is no new authority, and every device recomputes it. So that usually one
//! writes, the members are ranked by `BLAKE3("hub.checkpoint-rank.v1" ||
//! trigger || room || account)`, the trigger being the checkpoint the next
//! one follows (the genesis for the first), and a member waits its rank's
//! steps before writing (`super::sweep::rank_wait`); one that sees another's
//! checkpoint arrive meanwhile finds none due. Two written at once both have
//! effect, and the one covering more is the newest.
//!
//! Since slice SC5 each channel's authority scope is checkpointed the same
//! way, by its readers ranked among themselves, its first checkpoint
//! following the channel's creation: its governance reaches only them.
//!
//! **What.** [`ScopedRoomUseCases::author_checkpoints`] signs each record
//! through [`governance::sign`], which fills in the commitments of the causal
//! past the record will have, as every device recomputes them.
//!
//! **Attestations.** A device that holds a checkpoint of another account with
//! effect and recomputes the same roots -- a verdict says nothing about the
//! roots, each user checks them (ADR 0068) -- signs an attestation of it
//! ([`ScopedRoomUseCases::attest_checkpoint`]) and keeps it with up to
//! `CHECKPOINT_ATTESTATIONS_KEPT` in all per checkpoint
//! ([`ScopedRoomUseCases::keep_attestation`]). A session's opening sends the
//! peer those of the newest checkpoint, so they spread with the sessions and
//! a joiner meets them on its first one; a receiver keeps one only once its
//! signature, its author's standing as a member and the checkpoint's own
//! verdict and state root here hold. Nothing is stored for every member.

use std::{
    collections::BTreeMap,
    sync::{Arc, PoisonError},
    time::Duration,
};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance_checkpoint::{CheckpointAttestationUnsigned, SignedCheckpointAttestation},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    limits::CHECKPOINT_ATTESTATIONS_KEPT,
    room_scoped_control::{RoomGovernanceCheckpointAction, RoomScopedControlAction},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::GovernanceState;
use hub_store::{RoomScopedIndexDelta, RoomScopedIndexTable as Table, gov_attestations_key};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance, sweep::rank_wait};

const CHECKPOINT_RANK_CONTEXT: &str = "hub.checkpoint-rank.v1";

/// `account`'s rank among `candidates` for writing the checkpoint that
/// follows `trigger` (see the module documentation): how many of them hash
/// lower.
fn checkpoint_rank(
    candidates: impl IntoIterator<Item = AccountId>,
    room_id: RoomId,
    trigger: [u8; 32],
    account: AccountId,
) -> u32 {
    let hash = |account: AccountId| {
        let mut hasher = blake3::Hasher::new_derive_key(CHECKPOINT_RANK_CONTEXT);
        hasher.update(&trigger);
        hasher.update(room_id.as_bytes());
        hasher.update(account.as_bytes());
        *hasher.finalize().as_bytes()
    };
    let own = hash(account);
    let lower = candidates
        .into_iter()
        .filter(|candidate| *candidate != account && hash(*candidate) < own)
        .count();
    u32::try_from(lower).unwrap_or(u32::MAX)
}

/// The governance scopes of `room_id` the local account `account` may write
/// a checkpoint of (slice SC5): the Space's, and each channel it reads that
/// is not deleted, with the record a scope's first checkpoint follows -- the
/// genesis, or the channel's creation.
fn writable_scopes(
    state: &GovernanceState,
    account: AccountId,
) -> Vec<(Option<RoomChannelId>, Option<RoomOperationId>)> {
    let mut scopes = vec![(None, state.genesis_operation_id())];
    scopes.extend(
        state
            .channels()
            .filter(|(channel_id, channel)| {
                channel.archived.is_none() && state.channel_access(account, *channel_id).is_some()
            })
            .map(|(channel_id, channel)| (Some(channel_id), Some(channel.operation_id))),
    );
    scopes
}

/// The key range of `checkpoint`'s attestations in `room_id`.
fn attestation_range(room_id: RoomId, checkpoint: RoomOperationId) -> ([u8; 128], [u8; 128]) {
    let zero_account = AccountId::from_bytes([0; 32]);
    let max_account = AccountId::from_bytes([u8::MAX; 32]);
    (
        gov_attestations_key(
            room_id,
            checkpoint,
            zero_account,
            DeviceId::from_bytes([0; 32]),
        ),
        gov_attestations_key(
            room_id,
            checkpoint,
            max_account,
            DeviceId::from_bytes([u8::MAX; 32]),
        ),
    )
}

impl ScopedRoomUseCases {
    /// How long this device waits before writing the first of `room_id`'s
    /// due checkpoints -- the Space's and those of the channels it reads --
    /// by its rank among the Space's members, or the channel's readers;
    /// `None` when none is due or the local account is no member there.
    pub(super) fn checkpoint_wait(
        &self,
        room_id: RoomId,
    ) -> Result<Option<Duration>, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(account_id) {
            return Ok(None);
        }
        let mut wait: Option<Duration> = None;
        for (channel, first) in writable_scopes(&state, account_id) {
            let Some(previous) =
                governance::checkpoint_due(&self.app, room_id, channel, account_id)?
            else {
                continue;
            };
            let Some(trigger) = previous.or(first) else {
                continue;
            };
            let rank = match channel {
                Some(channel_id) => checkpoint_rank(
                    state.channel_readers(channel_id),
                    room_id,
                    trigger.into_bytes(),
                    account_id,
                ),
                None => checkpoint_rank(
                    state.members().map(|(member, _)| member),
                    room_id,
                    trigger.into_bytes(),
                    account_id,
                ),
            };
            let scope_wait = rank_wait(rank, account_id.as_bytes());
            wait = Some(wait.map_or(scope_wait, |earlier| earlier.min(scope_wait)));
        }
        Ok(wait)
    }

    /// Writes, as `device`, every checkpoint of `room_id` that is due in a
    /// scope the local account may write one of (see the module
    /// documentation), each in its own batch: the ones written.
    pub(super) fn author_checkpoints(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let author = self.local_account_authority(room_id)?;
        let account_id = author.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let mut written = Vec::new();
        for (channel, _) in writable_scopes(&state, account_id) {
            let Some(previous) =
                governance::checkpoint_due(&self.app, room_id, channel, account_id)?
            else {
                continue;
            };
            let scope = match channel {
                Some(channel_id) => authoring::channel_scope(room_id, channel_id),
                None => authoring::space_scope(room_id),
            };
            // The commitments are filled in as the record is signed, from the
            // causal past it gets there.
            let placeholder = RoomGovernanceCheckpointAction {
                version: WireVersion::new(),
                rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION,
                previous,
                covered_chains: 1,
                covered_root: [0; 32],
                state_rows: 1,
                state_root: [0; 32],
                stub_count: 0,
                stub_root: [0; 32],
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::governance_checkpoint(&placeholder)?;
            let signed =
                governance::sign(&self.app, device, scope, &author, &control, &[], now_ms)?;
            written.push(signed.unsigned.operation_id);
            let mut authorities = BTreeMap::new();
            authorities.insert((room_id, account_id), Arc::clone(&author));
            self.commit_one(room_id, signed, Vec::new(), &authorities, Vec::new())?;
        }
        Ok(written)
    }

    /// Signs and keeps this device's attestation of `checkpoint`, a
    /// checkpoint of another account with effect here whose roots this
    /// device recomputed and found equal; `None` for any other record, for
    /// one not recomputed yet, and for one this device attested already.
    pub(super) fn attest_checkpoint(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        checkpoint: RoomOperationId,
    ) -> Result<Option<SignedCheckpointAttestation>, ScopedRoomError> {
        let Some(state_root) = governance::verified_checkpoint(&self.app, room_id, checkpoint)?
        else {
            return Ok(None);
        };
        let account_id = self.local_account_id()?;
        let key = gov_attestations_key(room_id, checkpoint, account_id, device.device_id());
        let store = self.app.store();
        if store
            .room_scoped_index_get(Table::GovAttestations, &key)?
            .is_some()
        {
            return Ok(None);
        }
        let attestation = device.sign_checkpoint_attestation(CheckpointAttestationUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id,
            checkpoint_operation_id: checkpoint,
            state_root,
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        })?;
        let mut delta = RoomScopedIndexDelta::for_room(room_id);
        delta.put(
            Table::GovAttestations,
            &key,
            &encode_canonical_body(&attestation)?,
        );
        store.commit_room_scoped_index(&delta)?;
        Ok(Some(attestation))
    }

    /// Keeps `attestation`, a peer's, once it holds (see the module
    /// documentation) and fewer than `CHECKPOINT_ATTESTATIONS_KEPT` of its
    /// checkpoint are kept: whether it was kept.
    pub(super) fn keep_attestation(
        &self,
        room_id: RoomId,
        attestation: &SignedCheckpointAttestation,
    ) -> Result<bool, ScopedRoomError> {
        let unsigned = attestation.unsigned.clone();
        if unsigned.room_id != room_id {
            return Ok(false);
        }
        let checkpoint = unsigned.checkpoint_operation_id;
        let verified = governance::verified_checkpoint(&self.app, room_id, checkpoint)?;
        if verified != Some(unsigned.state_root) {
            return Ok(false);
        }
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(unsigned.account_id) {
            return Ok(false);
        }
        let Ok(authority) = self.resolve_authority(room_id, unsigned.account_id) else {
            return Ok(false);
        };
        let signed = authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == unsigned.device_id
                    && entry.device_generation == unsigned.device_generation
            })
            .is_some_and(|entry| {
                hub_crypto::verify_checkpoint_attestation_signature(
                    entry.signing_public_key,
                    attestation,
                )
                .is_ok()
            });
        if !signed {
            return Ok(false);
        }
        let store = self.app.store();
        let (start, end) = attestation_range(room_id, checkpoint);
        let kept = store.room_scoped_index_range(
            Table::GovAttestations,
            &start,
            &end,
            CHECKPOINT_ATTESTATIONS_KEPT,
        )?;
        let key =
            gov_attestations_key(room_id, checkpoint, unsigned.account_id, unsigned.device_id);
        if kept.len() >= CHECKPOINT_ATTESTATIONS_KEPT
            || kept.iter().any(|(stored, _)| stored.as_slice() == key)
        {
            return Ok(false);
        }
        let mut delta = RoomScopedIndexDelta::for_room(room_id);
        delta.put(
            Table::GovAttestations,
            &key,
            &encode_canonical_body(attestation)?,
        );
        store.commit_room_scoped_index(&delta)?;
        Ok(true)
    }

    /// The attestations this device keeps of `room_id`'s newest checkpoint,
    /// ascending by attester: what a session's opening sends.
    pub(super) fn newest_attestations(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<SignedCheckpointAttestation>, ScopedRoomError> {
        let Some((checkpoint, _)) = governance::newest_checkpoint(&self.app, room_id)? else {
            return Ok(Vec::new());
        };
        let (start, end) = attestation_range(room_id, checkpoint);
        Ok(self
            .app
            .store()
            .room_scoped_index_range(
                Table::GovAttestations,
                &start,
                &end,
                CHECKPOINT_ATTESTATIONS_KEPT,
            )?
            .into_iter()
            .filter_map(|(_, value)| decode_canonical_body(&value).ok())
            .collect())
    }
}

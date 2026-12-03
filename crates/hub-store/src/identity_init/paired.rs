use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, IrohEndpointId},
    limits::{
        DEVICE_MANIFEST_BODY_BYTES, PAIRING_AUTHORIZATION_PROPOSAL_BYTES,
        PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES,
    },
    manifest::{DeviceManifest, DeviceRouteEnvelope},
    pairing::{PairingAuthorizationProposal, PairingPreAuthorizationTranscript},
    wire::{Ed25519PublicKey, PairingTranscriptDigest, X25519PublicKey},
};
use hub_crypto::{VaultRecord, VaultRecordKind, verify_pairing_authorization_proposal};
use serde::{Deserialize, Serialize};

use crate::{
    Store, StoreError, StoreResult,
    durable_fs::{MoveFileMode, move_file, sync_parent},
};

use super::marker;

const JOURNAL_FILE: &str = "paired-identity.pending";
#[cfg(test)]
mod target_tests;
const JOURNAL_TEMP_FILE: &str = "paired-identity.pending.tmp";
const JOURNAL_MAGIC: &[u8; 8] = b"HUBPAIR\0";
/// bound: object -- the size of one item; nothing accumulates.
const MAX_VAULT_RECORD_BYTES: usize = 16 * 1024;
/// bound: object -- the size of one item; nothing accumulates.
pub(super) const MAX_JOURNAL_BYTES: usize = MAX_VAULT_RECORD_BYTES
    + PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES
    + PAIRING_AUTHORIZATION_PROPOSAL_BYTES
    + DEVICE_MANIFEST_BODY_BYTES
    + 64;

fn read_optional(path: &Path) -> StoreResult<Option<Vec<u8>>> {
    super::read_optional_with_limit(path, MAX_JOURNAL_BYTES)
}

pub(super) fn has_pending(store: &Store) -> StoreResult<bool> {
    Ok(read_optional(&store.data_dir().join(JOURNAL_FILE))?.is_some())
}

#[derive(Clone, Debug)]
pub struct PairedIdentity {
    device_vault: VaultRecord,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    verified_approver_manifest: Option<DeviceManifest>,
}

impl PairedIdentity {
    pub fn new(
        device_vault: VaultRecord,
        transcript: PairingPreAuthorizationTranscript,
        proposal: PairingAuthorizationProposal,
    ) -> StoreResult<Self> {
        if device_vault.kind() != VaultRecordKind::Device
            || device_vault.account_id() != proposal.requested_account_id
            || verify_pairing_authorization_proposal(&proposal, &transcript).is_err()
        {
            return Err(StoreError::IdentityInitCorrupt(
                "paired identity vault, transcript, or proposal is invalid",
            ));
        }
        Ok(Self {
            device_vault,
            transcript,
            proposal,
            verified_approver_manifest: None,
        })
    }

    pub fn new_with_verified_approver_manifest(
        device_vault: VaultRecord,
        transcript: PairingPreAuthorizationTranscript,
        proposal: PairingAuthorizationProposal,
        verified_approver_manifest: DeviceManifest,
    ) -> StoreResult<Self> {
        let mut paired = Self::new(device_vault, transcript, proposal)?;
        if verified_approver_manifest.validate_integrity().is_err()
            || verified_approver_manifest.id_body.account_id != paired.account_id()
            || verified_approver_manifest.manifest_id
                != paired.transcript.challenge.approver_manifest_id
        {
            return Err(StoreError::IdentityInitCorrupt(
                "paired identity verified manifest does not match transcript",
            ));
        }
        paired.verified_approver_manifest = Some(verified_approver_manifest);
        Ok(paired)
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.device_vault.account_id()
    }

    pub const fn device_vault(&self) -> &VaultRecord {
        &self.device_vault
    }

    #[must_use]
    pub const fn device_id(&self) -> DeviceId {
        self.proposal.initiator_device_id
    }

    #[must_use]
    pub const fn device_generation(&self) -> u32 {
        self.proposal.proposed_device_generation
    }

    #[must_use]
    pub const fn iroh_endpoint_id(&self) -> IrohEndpointId {
        self.proposal.stable_device_proof.unsigned.iroh_endpoint_id
    }

    #[must_use]
    pub const fn signing_public_key(&self) -> Ed25519PublicKey {
        self.proposal.signing_public_key
    }

    #[must_use]
    pub const fn encryption_public_key(&self) -> X25519PublicKey {
        self.proposal.encryption_public_key
    }

    #[must_use]
    pub const fn transcript_digest(&self) -> PairingTranscriptDigest {
        self.proposal.transcript_digest
    }

    #[must_use]
    pub const fn initial_route(&self) -> Option<&DeviceRouteEnvelope> {
        self.proposal.initial_route.as_ref()
    }

    #[must_use]
    pub const fn transcript(&self) -> &PairingPreAuthorizationTranscript {
        &self.transcript
    }

    #[must_use]
    pub const fn proposal(&self) -> &PairingAuthorizationProposal {
        &self.proposal
    }

    #[must_use]
    pub const fn verified_approver_manifest(&self) -> Option<&DeviceManifest> {
        self.verified_approver_manifest.as_ref()
    }

    #[must_use]
    pub fn matches_authorization(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        proposal: &PairingAuthorizationProposal,
    ) -> bool {
        &self.transcript == transcript && &self.proposal == proposal
    }
}

impl Store {
    /// The staged paired identity, if any. A pure read: it runs without `account_backup_guard`
    /// (the desktop's status reads, background invalidation) while the pairing writer may hold
    /// its synced, unpublished temporary journal under that guard. A temporary file a crash
    /// left behind is removed at startup and by the guarded staging and discard paths.
    pub fn pending_paired_identity(&self) -> StoreResult<Option<PairedIdentity>> {
        read_optional(&self.data_dir().join(JOURNAL_FILE))?
            .map(|encoded| decode(&encoded))
            .transpose()
    }

    pub fn stage_paired_identity(&self, paired: &PairedIdentity) -> StoreResult<()> {
        self.stage_paired_identity_with(paired, || {})
    }

    /// [`Self::stage_paired_identity`]; `temp_synced` runs once the journal's temporary file
    /// is written and synced, before it is published (tests hold the writer there).
    pub(super) fn stage_paired_identity_with(
        &self,
        paired: &PairedIdentity,
        temp_synced: impl FnOnce(),
    ) -> StoreResult<()> {
        let _backup_guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::account_backup::ensure_absent(self)?;
        if self.pending_account_restore()?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        if self.data_dir().join(super::JOURNAL_FILE).exists() {
            return Err(StoreError::IdentityInitConflict);
        }
        if let Some(existing) = marker::load(self)? {
            let prepared = prepare_ready(self, paired)?.ok_or(StoreError::IdentityInitCorrupt(
                "paired bootstrap is not ready",
            ))?;
            return if existing == prepared {
                super::ensure_vault(self, &paired.device_vault)
            } else {
                Err(StoreError::IdentityInitConflict)
            };
        }
        super::pairing_attempt::require_bound(self, paired)?;
        let journal_path = self.data_dir().join(JOURNAL_FILE);
        let encoded = encode(paired)?;
        if let Some(existing) = read_optional(&journal_path)? {
            if existing != encoded {
                return Err(StoreError::IdentityInitConflict);
            }
            super::ensure_vault(self, &paired.device_vault)?;
            return recover_pending(self);
        }
        if self.vault().has_any_records()? {
            return Err(StoreError::IdentityInitConflict);
        }
        stage(self.data_dir(), &encoded, temp_synced)?;
        super::ensure_vault(self, &paired.device_vault)?;
        recover_pending(self)
    }

    pub fn finalize_paired_identity(
        &self,
        session_id: hub_core::ids::PairingSessionId,
    ) -> StoreResult<super::LocalIdentity> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.pending_account_restore()?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        if let Some(identity) = marker::load(self)? {
            if self
                .pairing_bootstraps()
                .get(identity.account_id())
                .map_err(|_| StoreError::IdentityInitCorrupt("invalid active pairing bootstrap"))?
                .is_some_and(|bootstrap| {
                    bootstrap.bundle.session_id == session_id && bootstrap.ready.is_some()
                })
            {
                return Ok(identity);
            }
            return Err(StoreError::IdentityInitConflict);
        }
        super::pairing_attempt::require_active(self, session_id)?;
        recover_pending(self)?;
        self.local_identity()?
            .ok_or(StoreError::IdentityInitCorrupt(
                "paired local identity is not ready",
            ))
    }

    pub fn install_paired_identity(
        &self,
        paired: &PairedIdentity,
    ) -> StoreResult<super::LocalIdentity> {
        self.stage_paired_identity(paired)?;
        self.finalize_paired_identity(paired.transcript().offer.session_id)
    }
}

pub(super) fn recover_pending(store: &Store) -> StoreResult<()> {
    remove_stale_temp(store.data_dir())?;
    let path = store.data_dir().join(JOURNAL_FILE);
    let Some(encoded) = read_optional(&path)? else {
        return Ok(());
    };
    if store.data_dir().join(super::JOURNAL_FILE).exists() {
        return Err(StoreError::IdentityInitConflict);
    }
    let paired = decode(&encoded)?;
    if super::pairing_attempt::is_discarding(store)? {
        return Ok(());
    }
    super::pairing_attempt::require_bound(store, &paired)?;
    super::ensure_vault(store, &paired.device_vault)?;
    let Some(identity) = prepare_ready(store, &paired)? else {
        return Ok(());
    };
    marker::ensure(store, &identity)?;
    remove_journal(store.data_dir())?;
    super::pairing_attempt::clear_activated(store, &paired)
}

fn prepare_ready(
    store: &Store,
    paired: &PairedIdentity,
) -> StoreResult<Option<super::LocalIdentity>> {
    let account_id = paired.device_vault.account_id();
    let Some(bootstrap) = store
        .pairing_bootstraps()
        .get(account_id)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired bootstrap is invalid"))?
    else {
        return Ok(None);
    };
    let Some(ready) = bootstrap.ready else {
        return Ok(None);
    };
    if bootstrap.bundle.session_id != paired.transcript().offer.session_id
        || bootstrap.bundle.transcript_digest != paired.transcript_digest()
    {
        return Err(StoreError::IdentityInitConflict);
    }
    let manifest_id = ready.ready_manifest_id;
    let manifest = store
        .manifests()
        .get_trusted(account_id, manifest_id)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired manifest is invalid"))?
        .ok_or(StoreError::IdentityInitCorrupt(
            "paired manifest is missing",
        ))?;
    let identity = super::LocalIdentity::from_paired_bootstrap(&bootstrap, &manifest)?;
    if identity.device_id() != paired.device_id()
        || identity.device_generation() != paired.device_generation()
        || identity.iroh_endpoint_id() != paired.iroh_endpoint_id()
    {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity selector does not match ready authority",
        ));
    }
    Ok(Some(identity))
}

fn stage(data_dir: &Path, encoded: &[u8], temp_synced: impl FnOnce()) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_FILE);
    if let Some(existing) = read_optional(&path)? {
        return if existing == encoded {
            Ok(())
        } else {
            Err(StoreError::IdentityInitConflict)
        };
    }
    remove_stale_temp(data_dir)?;
    let temp = data_dir.join(JOURNAL_TEMP_FILE);
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|source| super::identity_io("create paired marker", &temp, source))?;
    file.write_all(&super::seal_identity_file(data_dir, JOURNAL_FILE, encoded)?)
        .map_err(|source| super::identity_io("write paired marker", &temp, source))?;
    file.sync_all()
        .map_err(|source| super::identity_io("sync paired marker", &temp, source))?;
    temp_synced();
    move_file(&temp, &path, MoveFileMode::PublishNew)
        .map_err(|source| super::identity_io("publish paired marker", &path, source))?;
    sync_parent(data_dir)
        .map_err(|source| super::identity_io("sync paired identity directory", data_dir, source))
}

pub(super) fn encode(paired: &PairedIdentity) -> StoreResult<Vec<u8>> {
    let device_vault = paired
        .device_vault
        .encode()
        .map_err(StoreError::VaultCodec)?;
    let transcript = encode_canonical_body(&paired.transcript)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired transcript encoding failed"))?;
    let proposal = encode_canonical_body(&paired.proposal)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired proposal encoding failed"))?;
    let verified_approver_manifest = paired
        .verified_approver_manifest
        .as_ref()
        .map(encode_canonical_body)
        .transpose()
        .map_err(|_| StoreError::IdentityInitCorrupt("paired verified manifest encoding failed"))?;
    if device_vault.len() > MAX_VAULT_RECORD_BYTES
        || transcript.len() > PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES
        || proposal.len() > PAIRING_AUTHORIZATION_PROPOSAL_BYTES
        || verified_approver_manifest
            .as_ref()
            .is_some_and(|manifest| manifest.len() > DEVICE_MANIFEST_BODY_BYTES)
    {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal field exceeds its limit",
        ));
    }
    let wire = PairedIdentityWire {
        version: 1,
        device_vault,
        transcript,
        proposal,
        verified_approver_manifest,
    };
    let body = postcard::to_allocvec(&wire)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired identity encoding failed"))?;
    let mut encoded = Vec::with_capacity(JOURNAL_MAGIC.len() + body.len());
    encoded.extend_from_slice(JOURNAL_MAGIC);
    encoded.extend_from_slice(&body);
    if encoded.len() > MAX_JOURNAL_BYTES {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal exceeds its limit",
        ));
    }
    Ok(encoded)
}

pub(super) fn decode(encoded: &[u8]) -> StoreResult<PairedIdentity> {
    if encoded.len() > MAX_JOURNAL_BYTES || !encoded.starts_with(JOURNAL_MAGIC) {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal header is invalid",
        ));
    }
    let (wire, trailing) =
        postcard::take_from_bytes::<PairedIdentityWire>(&encoded[JOURNAL_MAGIC.len()..])
            .map_err(|_| StoreError::IdentityInitCorrupt("paired identity decoding failed"))?;
    if wire.version > 1 {
        return Err(StoreError::NeedsNewerApp("the paired identity journal"));
    }
    if wire.version != 1
        || !trailing.is_empty()
        || wire.device_vault.len() > MAX_VAULT_RECORD_BYTES
        || wire.transcript.len() > PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES
        || wire.proposal.len() > PAIRING_AUTHORIZATION_PROPOSAL_BYTES
        || wire
            .verified_approver_manifest
            .as_ref()
            .is_some_and(|manifest| manifest.len() > DEVICE_MANIFEST_BODY_BYTES)
    {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal fields are invalid",
        ));
    }
    if postcard::to_allocvec(&wire)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired identity encoding failed"))?
        != encoded[JOURNAL_MAGIC.len()..]
    {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal is not canonical",
        ));
    }
    let device_vault = VaultRecord::decode(&wire.device_vault).map_err(StoreError::VaultCodec)?;
    let transcript = decode_canonical_body(&wire.transcript).map_err(|error| {
        super::canonical_identity_error(error, "paired transcript decoding failed")
    })?;
    let proposal = decode_canonical_body(&wire.proposal).map_err(|error| {
        super::canonical_identity_error(error, "paired proposal decoding failed")
    })?;
    match wire.verified_approver_manifest {
        Some(manifest) => PairedIdentity::new_with_verified_approver_manifest(
            device_vault,
            transcript,
            proposal,
            decode_canonical_body(&manifest).map_err(|error| {
                super::canonical_identity_error(error, "paired verified manifest decoding failed")
            })?,
        ),
        None => PairedIdentity::new(device_vault, transcript, proposal),
    }
}

fn remove_stale_temp(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_TEMP_FILE);
    match fs::remove_file(&path) {
        Ok(()) => sync_parent(data_dir)
            .map_err(|source| super::identity_io("remove paired temp", &path, source)),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(super::identity_io("remove paired temp", &path, source)),
    }
}

fn remove_journal(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_FILE);
    fs::remove_file(&path)
        .map_err(|source| super::identity_io("remove paired journal", &path, source))?;
    sync_parent(data_dir)
        .map_err(|source| super::identity_io("sync paired identity directory", data_dir, source))
}

#[derive(Serialize, Deserialize)]
struct PairedIdentityWire {
    version: u16,
    device_vault: Vec<u8>,
    transcript: Vec<u8>,
    proposal: Vec<u8>,
    verified_approver_manifest: Option<Vec<u8>>,
}

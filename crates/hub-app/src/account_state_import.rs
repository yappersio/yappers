//! P-ACCOUNT-BACKUP: adopting an encrypted account backup file into the open account.
//!
//! The file must verify as this account's root-signed backup and decrypt under the unlocked
//! root. Adoption only merges ORIGINAL signed records -- account-document operations and own
//! relationship-lane events -- whose signatures verify under authority this device already
//! holds, through the same idempotent paths sibling sync uses. Newer local evidence therefore
//! always stands, and a backup never creates a device authorization, a contact acceptance or a
//! Space membership. Records without verifiable evidence here stay out and are counted.
//!
//! A pending row in the Store journal keeps the exact file from before the first merge until
//! the caller has installed the preferences too, so a crash at any point resumes from the same
//! bytes. Preferences carry no signature: they apply only from a file no older than the newest
//! backup this device knows (comparable apps restore settings from the newest backup only).
use crate::{
    HubApp, StateInvalidationScope,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits},
};
use hub_core::{
    account_backup::{AccountBackupVersion, MAX_ACCOUNT_BACKUP_BYTES, decode_account_backup},
    account_state_export::{
        ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportOwnLane, ExportPreferences,
    },
    codec::{CanonicalWireError, decode_canonical_body},
    governance::SignedOp,
    ids::{AccountId, DocumentId, RelationshipEventId},
    relationship::SignedRelationshipEvent,
    wire::DocumentKind,
};
use hub_crypto::{RootVaultSession, account_backup::verify_account_backup};
use hub_store::{LocalIdentity, OwnAccountBackupSignedFloor, PendingAccountBackupAdoption};
use hub_viewbase::{
    CompleteGovernance, DocumentCatalog, ManifestCatalog, RelationshipLaneSelector,
};
use std::{collections::BTreeMap, io::Read, path::Path};

/// How a backup's signed version compares with the newest one this device knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountBackupVersionRelation {
    NoKnownFloor,
    Current,
    Newer,
    Older,
    /// Same version, different ciphertext: never adopted.
    Conflict,
}

/// What one adoption merged. Counts of the backup's own contents first, then what joined the
/// local evidence and what stayed out for want of verifiable evidence on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBackupAdoption {
    pub owner: AccountId,
    pub version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    pub relation: AccountBackupVersionRelation,
    pub contacts: usize,
    pub blocks: usize,
    pub spaces: usize,
    pub account_records_merged: usize,
    pub account_records_left: usize,
    pub lanes_merged: usize,
    pub lanes_left: usize,
    /// The backup's preferences, unless it is older than the newest known backup.
    pub preferences: Option<ExportPreferences>,
}

#[derive(Debug, thiserror::Error)]
pub enum AccountBackupImportError {
    #[error("backup waiting for unlock")]
    WaitingForUnlock,
    #[error("no account is open on this device")]
    NoAccount,
    #[error("account backup owner does not match the local account")]
    OwnerMismatch,
    #[error("account backup exceeds the encoded blob limit")]
    TooLarge,
    #[error("account backup file changed during read")]
    Changed,
    #[error("account backup payload format is unsupported")]
    Unsupported,
    #[error("account backup payload is malformed")]
    Malformed,
    #[error("account backup conflicts with the known backup of the same version")]
    Conflict,
    #[error(transparent)]
    Crypto(#[from] hub_crypto::account_backup::AccountBackupCryptoError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Version(#[from] hub_store::OwnAccountBackupVersionError),
    #[error(transparent)]
    Journal(#[from] hub_store::AccountBackupAdoptionError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Opens the exact file and admits its length before allocating. The bounded read also catches
/// a file that grows or shrinks while it is read.
pub fn read_account_backup_file(path: &Path) -> Result<Vec<u8>, AccountBackupImportError> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    if length > MAX_ACCOUNT_BACKUP_BYTES as u64 {
        return Err(AccountBackupImportError::TooLarge);
    }
    let bytes = read_exact_admitted_blob(&mut file, length as usize)?;
    if file.metadata()?.len() != length {
        return Err(AccountBackupImportError::Changed);
    }
    Ok(bytes)
}

impl HubApp {
    /// The adoption a crash or restart interrupted, if any; resume it with its blob.
    pub fn pending_account_backup_adoption(
        &self,
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupImportError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        Ok(self
            .store()
            .account_backup_adoptions()
            .pending(identity.account_id())?)
    }

    /// During a recovery-word restore, before any root is unlocked: keeps a backup file of the
    /// restoring account in the journal. Only its root signature is checked now; it is
    /// decrypted and adopted once the restore installed the account and the root unlocks.
    /// The person picked this file, so it replaces any held copy, older or newer (the
    /// explicit manual-import contract); a newer copy a friend serves later still wins.
    pub fn stage_account_backup_for_restore(
        &self,
        blob: &[u8],
    ) -> Result<PendingAccountBackupAdoption, AccountBackupImportError> {
        let account = self.restoring_backup_owner(blob)?;
        Ok(self
            .store()
            .account_backup_adoptions()
            .begin(account, blob)?)
    }

    /// A copy a friend served while this device restores: kept for adoption unless the journal
    /// already holds the same or a higher version, as the newest valid copy wins. Several
    /// friends answer at once: the Store compares and replaces in one write transaction, so the
    /// order the offers commit in never matters. Returns whether it was kept.
    pub(crate) fn offer_retrieved_backup_for_restore(
        &self,
        blob: &[u8],
    ) -> Result<bool, AccountBackupImportError> {
        self.offer_retrieved_backup_for_restore_with(blob, || {})
    }

    /// [`Self::offer_retrieved_backup_for_restore`]; `before_commit` runs after the offer's
    /// checks, right before its journal write (tests hold concurrent offers there).
    fn offer_retrieved_backup_for_restore_with(
        &self,
        blob: &[u8],
        before_commit: impl FnOnce(),
    ) -> Result<bool, AccountBackupImportError> {
        let account = self.restoring_backup_owner(blob)?;
        before_commit();
        Ok(self
            .store()
            .account_backup_adoptions()
            .offer(account, blob)?
            .journaled())
    }

    /// The installed or restoring account, which must own `blob`.
    fn restoring_backup_owner(&self, blob: &[u8]) -> Result<AccountId, AccountBackupImportError> {
        if blob.len() > MAX_ACCOUNT_BACKUP_BYTES {
            return Err(AccountBackupImportError::TooLarge);
        }
        let account = match self.store().local_identity()? {
            Some(identity) => identity.account_id(),
            None => {
                self.store()
                    .pending_account_restore()?
                    .ok_or(AccountBackupImportError::NoAccount)?
                    .account_id
            }
        };
        let parts = decode_account_backup(blob).map_err(|_| AccountBackupImportError::Malformed)?;
        if parts.envelope.unsigned.metadata.owner != account {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        Ok(account)
    }

    /// Verifies, decrypts and adopts `blob` (see the module doc). The journal row stays until
    /// [`Self::finish_account_backup_adoption`], after the caller installed the preferences.
    pub fn adopt_account_backup(
        &self,
        root: Option<&RootVaultSession>,
        blob: &[u8],
    ) -> Result<AccountBackupAdoption, AccountBackupImportError> {
        let root = root.ok_or(AccountBackupImportError::WaitingForUnlock)?;
        if blob.len() > MAX_ACCOUNT_BACKUP_BYTES {
            return Err(AccountBackupImportError::TooLarge);
        }
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?;
        let owner = identity.account_id();
        if root.root().account_id() != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        let _operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let verified = verify_account_backup(blob, owner)?;
        let unsigned = &verified.envelope().unsigned;
        if unsigned.metadata.payload_schema != ACCOUNT_STATE_EXPORT_SCHEMA {
            return Err(AccountBackupImportError::Unsupported);
        }
        let plaintext = root.open_account_backup(blob)?;
        let snapshot: AccountStateExport =
            decode_canonical_body(&plaintext).map_err(|error| match error {
                CanonicalWireError::Unknown(_) => AccountBackupImportError::Unsupported,
                CanonicalWireError::BodyTooLarge { .. } => AccountBackupImportError::TooLarge,
                _ => AccountBackupImportError::Malformed,
            })?;
        drop(plaintext);
        if snapshot.owner != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        let version = unsigned.metadata.backup_version;
        let ciphertext_hash = unsigned.ciphertext_hash;
        let floor = self
            .store()
            .own_account_backup_versions()
            .state(owner)?
            .signed_floor;
        let relation = version_relation(floor, version, ciphertext_hash);
        if relation == AccountBackupVersionRelation::Conflict {
            return Err(AccountBackupImportError::Conflict);
        }
        if relation != AccountBackupVersionRelation::Older {
            // The highest verified version known: this device's next export reserves above it.
            self.store()
                .own_account_backup_versions()
                .observe_signed_floor(owner, &verified)?;
        }
        self.store().account_backup_adoptions().begin(owner, blob)?;
        let evidence = self.backup_adoption_evidence(owner);
        let (account_records_merged, account_records_left) =
            self.merge_backup_account_records(identity, &snapshot, evidence.as_ref());
        let (lanes_merged, lanes_left) = match evidence.as_ref() {
            Some(evidence) => self.merge_backup_own_lanes(owner, &snapshot, evidence),
            None => (0, snapshot.own_lanes.as_slice().len()),
        };
        self.rebuild_account_view(owner)?;
        let _ = self.publish_state_invalidation(
            owner,
            [
                StateInvalidationScope::AccountProjection,
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::NetworkRoutes,
            ],
        );
        Ok(AccountBackupAdoption {
            owner,
            version,
            ciphertext_hash,
            relation,
            contacts: snapshot.contacts.as_slice().len(),
            blocks: snapshot.blocks.as_slice().len(),
            spaces: snapshot.spaces.as_slice().len(),
            account_records_merged,
            account_records_left,
            lanes_merged,
            lanes_left,
            preferences: (relation != AccountBackupVersionRelation::Older)
                .then_some(snapshot.preferences),
        })
    }

    /// Ends the adoption of the file with `ciphertext_hash` once its preferences are installed.
    pub fn finish_account_backup_adoption(
        &self,
        ciphertext_hash: [u8; 32],
    ) -> Result<bool, AccountBackupImportError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?;
        Ok(self
            .store()
            .account_backup_adoptions()
            .finish(identity.account_id(), ciphertext_hash)?)
    }

    /// Governance and the manifests it validates, as this device holds them now.
    fn backup_adoption_evidence(&self, owner: AccountId) -> Option<AdoptionEvidence> {
        let prepared = self.prepare_rebuilt_account_view(owner).ok()?;
        let governance =
            hub_viewbase::validate_complete_governance(owner, prepared.evidence.governance())
                .ok()?;
        let mut manifests = ManifestCatalog::new();
        for manifest in prepared.evidence.manifests() {
            // A manifest this device cannot validate verifies nothing; the rest still do.
            let _ = manifests.validate_and_insert(manifest, prepared.evidence.governance());
        }
        Some(AdoptionEvidence {
            governance,
            manifests,
            core_generation: prepared.core_target_generation(),
        })
    }

    /// Merges each verified carried operation as sibling sync would. Every account-core
    /// operation goes into one container: the newer of the generation the backup's applied
    /// checkpoint opened and the one this device writes to. A rotated container carries the
    /// original operations of its earlier generations (AL6 B1), so a backup taken after any
    /// rotation restores whole, and that generation is never one this device detached, as a
    /// device detaches only below the generation it applies. Which generations are cores is
    /// derived from the account; the backup's own list only names the applied one's number.
    /// Another account document is recreated only at its first generation.
    fn merge_backup_account_records(
        &self,
        identity: LocalIdentity,
        snapshot: &AccountStateExport,
        evidence: Option<&AdoptionEvidence>,
    ) -> (usize, usize) {
        let owner = identity.account_id();
        let carried = snapshot.account_carry.as_slice();
        let (Some(evidence), Ok(actor)) = (
            evidence,
            DocumentActor::new(identity.device_id(), identity.device_generation()),
        ) else {
            return (0, carried.len());
        };
        let mut left = 0;
        let mut verified = Vec::with_capacity(carried.len());
        for operation in carried {
            if evidence.verifies_operation(owner, operation) {
                verified.push(operation);
            } else {
                left += 1;
            }
        }
        let generation =
            backup_core_generation(owner, snapshot, &verified).max(evidence.core_generation);
        let Ok(core) = AccountDocumentDescriptor::account_core_generation(owner, generation) else {
            return (0, carried.len());
        };
        let Ok(cores) = DocumentCatalog::new(owner, std::slice::from_ref(&core.body)) else {
            return (0, carried.len());
        };
        let mut origins = BTreeMap::new();
        for body in snapshot.origin_descriptors.as_slice() {
            if let Ok(descriptor) = AccountDocumentDescriptor::new(owner, body.clone()) {
                origins.insert(descriptor.document_id, descriptor);
            }
        }
        let mut core_operations = Vec::new();
        let mut by_document = BTreeMap::<DocumentId, Vec<SignedOp>>::new();
        for operation in verified {
            let document_id = operation.unsigned.id_body.document_id;
            if cores
                .descriptor(document_id)
                .is_some_and(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
            {
                core_operations.push(operation.clone());
            } else {
                by_document
                    .entry(document_id)
                    .or_default()
                    .push(operation.clone());
            }
        }
        let mut merged = 0;
        let mut merges = vec![(core, core_operations)];
        for (document_id, operations) in by_document {
            match origins
                .get(&document_id)
                .filter(|descriptor| descriptor.body.generation == 1)
            {
                Some(descriptor) => merges.push((descriptor.clone(), operations)),
                None => left += operations.len(),
            }
        }
        for (descriptor, operations) in merges {
            if operations.is_empty() {
                continue;
            }
            match self.local_documents().merge_carried_operations(
                descriptor,
                actor.clone(),
                DocumentLimits::production(),
                &operations,
            ) {
                Ok(merge) => {
                    merged += merge.inserted;
                    left += merge.refused;
                }
                Err(_) => left += operations.len(),
            }
        }
        (merged, left)
    }

    /// Appends each own lane the local evidence verifies, unioned with the lane as stored.
    fn merge_backup_own_lanes(
        &self,
        owner: AccountId,
        snapshot: &AccountStateExport,
        evidence: &AdoptionEvidence,
    ) -> (usize, usize) {
        let mut merged = 0;
        let mut left = 0;
        for lane in snapshot.own_lanes.as_slice() {
            match self.merge_backup_own_lane(owner, lane, evidence) {
                Some(true) => merged += 1,
                Some(false) => {}
                None => left += 1,
            }
        }
        (merged, left)
    }

    /// Some(whether events were added), or None when the lane stays as it is here: its events
    /// disagree with the stored ones, or the local evidence does not verify the backup's head.
    fn merge_backup_own_lane(
        &self,
        owner: AccountId,
        lane: &ExportOwnLane,
        evidence: &AdoptionEvidence,
    ) -> Option<bool> {
        let selector = RelationshipLaneSelector {
            event_account: owner,
            peer_account: lane.head.peer_account,
            device_id: lane.head.device_id,
            device_generation: lane.head.device_generation,
        };
        let mut events = BTreeMap::<RelationshipEventId, SignedRelationshipEvent>::new();
        if let Some(stored) = self
            .store()
            .relationships()
            .load_lane(owner, selector)
            .ok()?
        {
            for event in stored.events {
                events.insert(event.unsigned.event_id, event);
            }
        }
        for event in lane.events.as_slice() {
            match events.get(&event.unsigned.event_id) {
                Some(stored) if stored != event => return None,
                Some(_) => {}
                None => {
                    events.insert(event.unsigned.event_id, event.clone());
                }
            }
        }
        let mut events = events.into_values().collect::<Vec<_>>();
        events.sort_by_key(|event| event.unsigned.id_body.lane_seq);
        let reduced = hub_viewbase::reduce_relationship_lane(hub_viewbase::RelationshipLaneInput {
            selector,
            governance: &evidence.governance,
            events: &events,
            freeze_openings: lane.freeze_openings.as_slice(),
            manifests: &evidence.manifests,
            quarantine: hub_viewbase::RelationshipLaneQuarantine::default(),
        })
        .ok()?;
        if !reduced
            .accepted()
            .iter()
            .any(|event| event.unsigned.event_id == lane.head.event_id)
        {
            return None;
        }
        let outcome = self
            .store()
            .relationships()
            .append_verified_lane(owner, &reduced)
            .ok()?;
        Some(outcome.inserted_events > 0)
    }
}

struct AdoptionEvidence {
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
    /// The account-core generation this device writes to.
    core_generation: u32,
}

impl AdoptionEvidence {
    /// The author's manifest is one this device validated, and the signature verifies.
    fn verifies_operation(&self, owner: AccountId, operation: &SignedOp) -> bool {
        let body = &operation.unsigned.id_body;
        body.account_id == owner
            && self
                .manifests
                .active_device(
                    owner,
                    body.author_manifest_id,
                    body.author_device_id,
                    body.author_device_generation,
                )
                .is_some_and(|author| {
                    hub_crypto::verify_device_operation(author.signing_public_key, operation)
                        .is_ok()
                })
    }
}

/// The account-core generation the backup's applied checkpoint opened, when that checkpoint is
/// among the `verified` records: the generation the backup lists whose document, derived from
/// the account, holds it. One for a backup from before any rotation.
fn backup_core_generation(
    owner: AccountId,
    snapshot: &AccountStateExport,
    verified: &[&SignedOp],
) -> u32 {
    let Some(document_id) = snapshot.applied_checkpoint.and_then(|checkpoint| {
        verified
            .iter()
            .find(|operation| operation.unsigned.operation_id == checkpoint)
            .map(|operation| operation.unsigned.id_body.document_id)
    }) else {
        return 1;
    };
    snapshot
        .origin_descriptors
        .as_slice()
        .iter()
        .filter(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
        .filter_map(|body| {
            AccountDocumentDescriptor::account_core_generation(owner, body.generation).ok()
        })
        .find(|descriptor| descriptor.document_id == document_id)
        .map_or(1, |descriptor| descriptor.body.generation)
}

fn version_relation(
    floor: Option<OwnAccountBackupSignedFloor>,
    version: AccountBackupVersion,
    ciphertext_hash: [u8; 32],
) -> AccountBackupVersionRelation {
    match floor {
        None => AccountBackupVersionRelation::NoKnownFloor,
        Some(floor) if version < floor.version => AccountBackupVersionRelation::Older,
        Some(floor) if version > floor.version => AccountBackupVersionRelation::Newer,
        Some(floor) if floor.ciphertext_hash != ciphertext_hash => {
            AccountBackupVersionRelation::Conflict
        }
        Some(_) => AccountBackupVersionRelation::Current,
    }
}

fn read_exact_admitted_blob(
    reader: &mut impl Read,
    length: usize,
) -> Result<Vec<u8>, AccountBackupImportError> {
    if length > MAX_ACCOUNT_BACKUP_BYTES {
        return Err(AccountBackupImportError::TooLarge);
    }
    let mut bytes = vec![0; length];
    match reader.read_exact(&mut bytes) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(AccountBackupImportError::Changed);
        }
        Err(error) => return Err(error.into()),
    }
    let mut extra = [0_u8; 1];
    if reader.read(&mut extra)? != 0 {
        return Err(if length == MAX_ACCOUNT_BACKUP_BYTES {
            AccountBackupImportError::TooLarge
        } else {
            AccountBackupImportError::Changed
        });
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "account_state_import_tests.rs"]
mod tests;

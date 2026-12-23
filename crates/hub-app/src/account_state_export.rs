//! Local account-state export: the sealed backup file. Adoption is `account_state_import`;
//! the copies friends keep are `account_backup_buddies`.
use crate::{DeviceAuthorityStatus, HubApp};
use hub_core::{
    account_state_export::{
        ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportBlock, ExportContactName,
        ExportContactReachability, ExportIgnore, ExportPreferences, ExportRelationship,
    },
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    wire::WireVersion,
};
use hub_crypto::{EntropySource, RootVaultSession, account_backup::verify_account_backup};
use hub_store::{LocalIdentity, OwnAccountBackupVersionError};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::Path,
};
use zeroize::Zeroizing;
pub(crate) mod budget;
mod history;
pub(crate) use history::HISTORY_PART_ROW_BYTES;

/// A partial file never raises the recovery floor and requires a new destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountStateExportSaveOutcome {
    Saved,
    PromotedDurabilityUnconfirmed,
    PartialSaved { durable: bool },
}
pub struct PendingAccountStateExport {
    bytes: Vec<u8>,
    /// The sealed DM-history parts a file export carries after the state part.
    history: Vec<Vec<u8>>,
    binding: hub_store::OwnAccountBackupExportBinding,
    partial: bool,
    awaits_friends_only: bool,
}
impl PendingAccountStateExport {
    /// The state part: the whole copy backup buddies hold, never more than one part.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Whether the export budget omitted recoverable state.
    pub fn is_partial(&self) -> bool {
        self.partial
    }
    /// Whether it holds all this device has. The only thing an otherwise complete copy may lack
    /// is the signed friendship of a restored friend that has not answered since: this device
    /// never had it, so waiting for it would end the backups to friends for good.
    pub fn holds_all_known(&self) -> bool {
        !self.partial || self.awaits_friends_only
    }
    /// The sealed history parts, in file order; empty for a buddy-only backup.
    pub fn history_parts(&self) -> &[Vec<u8>] {
        &self.history
    }
    /// The whole file: the state part, then every history part.
    pub fn file_bytes(&self) -> Vec<u8> {
        let mut file = self.bytes.clone();
        for part in &self.history {
            file.extend_from_slice(part);
        }
        file
    }
    /// Expensive Crypto verification, file write and sync. No native operations
    /// guard is needed; output is a staged file, never Saved or adopted.
    pub fn stage(
        &self,
        app: &HubApp,
        destination: &Path,
    ) -> Result<StagedAccountStateExport, AccountStateExportError> {
        let identity = app
            .store()
            .local_identity()?
            .ok_or(AccountStateExportError::Authority)?;
        app.require_export_authority(identity)?;
        let verified = verify_account_backup(&self.bytes, identity.account_id())?;
        if !self.partial {
            let unsigned = &verified.envelope().unsigned;
            let expected = hub_store::OwnAccountBackupSignedFloor {
                version: unsigned.metadata.backup_version,
                ciphertext_hash: unsigned.ciphertext_hash,
            };
            if app
                .store()
                .own_account_backup_versions()
                .state(identity.account_id())?
                .signed_floor
                != Some(expected)
            {
                return Err(AccountStateExportError::Stale);
            }
        }
        let admitted =
            hub_store::admit_account_export_destination(app.store().data_dir(), destination)?;
        let destination = admitted.path();
        if self.partial && destination.try_exists()? {
            return Err(AccountStateExportError::Incomplete);
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        staged.write_all(&self.bytes)?;
        for part in &self.history {
            staged.write_all(part)?;
        }
        staged.as_file().sync_all()?;
        let staged_path = staged.into_temp_path();
        let versions = app.store().own_account_backup_versions();
        let prepared = if self.partial {
            versions.prepare_partial_export_promotion(&self.binding, &verified)?
        } else {
            versions.prepare_export_promotion(&self.binding, &verified)?
        };
        Ok(StagedAccountStateExport {
            prepared,
            admitted,
            staged_path,
            partial: self.partial,
        })
    }
    /// Synchronous convenience API; native callers stage, then promote briefly.
    pub fn save(
        &self,
        app: &HubApp,
        destination: &Path,
    ) -> Result<AccountStateExportSaveOutcome, AccountStateExportError> {
        self.stage(app, destination)?.promote(app)
    }
}
/// Opaque synchronized ciphertext staging. Dropping it never changes the previous
/// export. No large hashing, encryption, source reduction or full-file write runs
/// in promote; the Store's captured authority/identity/floor guard remains final.
pub struct StagedAccountStateExport {
    prepared: hub_store::OwnAccountBackupPreparedPromotion,
    admitted: hub_store::AdmittedAccountExportDestination,
    staged_path: tempfile::TempPath,
    partial: bool,
}
impl StagedAccountStateExport {
    pub fn promote(
        self,
        app: &HubApp,
    ) -> Result<AccountStateExportSaveOutcome, AccountStateExportError> {
        // The Store's short identity/floor writer is sufficient. Taking App's
        // backup-operation mutex here could queue a native guard behind another
        // export's encryption/full-file staging and recreate the long lock.
        let partial = self.partial;
        let durable = app
            .store()
            .own_account_backup_versions()
            .promote_prepared_export(&self.prepared, || {
                self.admitted
                    .revalidate(app.store().data_dir())
                    .map_err(|error| {
                        std::io::Error::new(std::io::ErrorKind::PermissionDenied, error)
                    })?;
                if partial {
                    hub_store::durable_account_export_publish_new(
                        self.staged_path,
                        self.admitted.path(),
                    )
                } else {
                    hub_store::durable_account_export_replace(
                        &self.staged_path,
                        self.admitted.path(),
                    )
                }
            })?;
        Ok(if partial {
            AccountStateExportSaveOutcome::PartialSaved { durable }
        } else if durable {
            AccountStateExportSaveOutcome::Saved
        } else {
            AccountStateExportSaveOutcome::PromotedDurabilityUnconfirmed
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountStateExportError {
    #[error(transparent)]
    Destination(#[from] hub_store::AccountExportDestinationError),
    #[error("backup waiting for unlock")]
    WaitingForUnlock,
    #[error("account backup authority or identity does not match")]
    Authority,
    #[error("account backup source changed; retry with a fresh snapshot")]
    Stale,
    #[error("account backup evidence is incomplete")]
    Incomplete,
    #[error("account backup exceeds the encoded blob limit")]
    TooLarge,
    #[error("account backup snapshot is invalid")]
    Snapshot,
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Version(#[from] OwnAccountBackupVersionError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::account_backup::AccountBackupCryptoError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
impl HubApp {
    /// [`Self::export_account_state`] for a backup FILE: the state part, then the account's own
    /// DM history in parts sealed under the same version (decision 2026-12-05). `device`
    /// opens the history rows it holds.
    pub fn export_account_backup_file(
        &self,
        root: Option<&RootVaultSession>,
        device: &hub_crypto::DeviceKeyBundle,
        preferences: ExportPreferences,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingAccountStateExport, AccountStateExportError> {
        self.export_account_backup_file_in_parts(
            root,
            device,
            preferences,
            HISTORY_PART_ROW_BYTES,
            entropy,
        )
    }

    /// [`Self::export_account_backup_file`] with the rows one history part takes at most.
    pub(crate) fn export_account_backup_file_in_parts(
        &self,
        root: Option<&RootVaultSession>,
        device: &hub_crypto::DeviceKeyBundle,
        preferences: ExportPreferences,
        part_row_bytes: usize,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingAccountStateExport, AccountStateExportError> {
        self.seal_export(
            root,
            Some((device, part_row_bytes)),
            preferences,
            false,
            entropy,
        )
    }

    /// The optional Space display-name document is derivable from the Space list.
    /// If unavailable, count the missing document before fitting or sealing the snapshot.
    pub fn export_desktop_backup(
        &self,
        root: &RootVaultSession,
        device: Option<&hub_crypto::DeviceKeyBundle>,
        preferences: ExportPreferences,
        space_names_missing: bool,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingAccountStateExport, AccountStateExportError> {
        self.seal_export(
            Some(root),
            device.map(|device| (device, HISTORY_PART_ROW_BYTES)),
            preferences,
            space_names_missing,
            entropy,
        )
    }

    /// An unlocked root is mandatory; no automatic password/platform unlock is performed.
    /// Preferences must be captured by their desktop owner, with no missing-data defaults.
    /// This is the state part alone, the copy backup buddies hold; a file export adds the
    /// history ([`Self::export_account_backup_file`]).
    pub fn export_account_state(
        &self,
        root: Option<&RootVaultSession>,
        preferences: ExportPreferences,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingAccountStateExport, AccountStateExportError> {
        self.seal_export(root, None, preferences, false, entropy)
    }

    fn seal_export(
        &self,
        root: Option<&RootVaultSession>,
        history_source: Option<(&hub_crypto::DeviceKeyBundle, usize)>,
        preferences: ExportPreferences,
        space_names_missing: bool,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingAccountStateExport, AccountStateExportError> {
        let root = root.ok_or(AccountStateExportError::WaitingForUnlock)?;
        let operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountStateExportError::Authority)?;
        if root.root().account_id() != identity.account_id() {
            return Err(AccountStateExportError::Authority);
        }
        let binding = self
            .store()
            .own_account_backup_versions()
            .prepare_export_binding(identity)?;
        let revision = binding.evidence_revision();
        self.require_export_authority(identity)?;
        let prepared = self
            .prepare_rebuilt_account_view(identity.account_id())
            .map_err(|_| AccountStateExportError::Incomplete)?;
        let body = &prepared.checkpoint.checkpoint().snapshot.id_body;
        let mut pending_friends = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store()
                .pending_backup_friends(identity.account_id(), after, 512)
                .map_err(|_| AccountStateExportError::Incomplete)?;
            let Some(last) = page.last() else { break };
            let next = last.contact.peer_account;
            if after.is_some_and(|prev| prev >= next) {
                return Err(AccountStateExportError::Incomplete);
            }
            after = Some(next);
            pending_friends.extend(page);
        }
        // Someone else's unanswered request lives in its own window, not the friend list
        // (never brick): the export carries the friend list alone, so it always fits.
        let mut contacts: HashMap<_, hub_core::account_state_export::ExportContact> = body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| {
                !(contact.state == hub_core::wire::ContactState::PENDING
                    && contact
                        .requested
                        .as_ref()
                        .is_some_and(|request| request.event_account != identity.account_id()))
            })
            .map(|contact| (contact.peer_account, contact.into()))
            .collect();
        for row in &pending_friends {
            let contact = contacts
                .entry(row.contact.peer_account)
                .or_insert_with(|| row.contact.clone());
            if contact.state == hub_core::wire::ContactState::PENDING
                && row.contact.state == hub_core::wire::ContactState::ACCEPTED
            {
                *contact = row.contact.clone();
            }
        }
        // BKP-03: each ignore with the signed time of its policy, so a restored device keeps it
        // in force. An ignore a restored backup carried here goes on, newest first while the
        // list has room, until a request of its own replaces it.
        let mut omitted_metadata = u32::from(space_names_missing);
        let mut ignored_at = HashMap::new();
        for pair in &prepared.relationships {
            if let Some(contact) = pair.contact()
                && contact.state == hub_core::wire::ContactState::IGNORED
            {
                if let Some(at) = pair.ignored_at_ms() {
                    ignored_at.insert(contact.peer_account, at);
                } else {
                    omitted_metadata += 1;
                }
            }
        }
        let recovery = self
            .store()
            .backup_recovery_rows(identity.account_id())
            .map_err(|_| AccountStateExportError::Incomplete)?;
        let mut restored = recovery.ignores;
        budget::radix_order(&mut restored, |(peer, at)| {
            budget::peer_priority(*peer, *at)
        });
        for (peer, at) in restored {
            let full = contacts.len() >= hub_core::limits::MAX_RELATIONSHIP_ROWS;
            if let std::collections::hash_map::Entry::Vacant(entry) = contacts.entry(peer) {
                if full {
                    omitted_metadata = omitted_metadata
                        .checked_add(1)
                        .ok_or(AccountStateExportError::Incomplete)?;
                    continue;
                }
                entry.insert(hub_core::account_state_export::ExportContact {
                    peer_account: peer,
                    state: hub_core::wire::ContactState::IGNORED,
                    request_id: None,
                });
                ignored_at.insert(peer, at);
            }
        }
        let mut ignores: Vec<_> = ignored_at
            .into_iter()
            .map(|(account_id, ignored_at_ms)| ExportIgnore {
                account_id,
                ignored_at_ms,
            })
            .collect();
        budget::radix_order(&mut ignores, |ignore| *ignore.account_id.as_bytes());
        // BKP-03: this account's own signed buddy statements, so a restored device lists its
        // buddies before any of them is reachable.
        let statements = self
            .store()
            .backup_buddies()
            .standings(identity.account_id())
            .map_err(|_| AccountStateExportError::Incomplete)?
            .into_iter()
            .filter_map(|(_, standing)| standing.own)
            .collect::<Vec<_>>();
        let statement_count = statements.len();
        let buddy_trust = budget::own_statements(statements);
        let omitted_statements = u32::try_from(statement_count - buddy_trust.len())
            .map_err(|_| AccountStateExportError::Incomplete)?;
        omitted_metadata = omitted_metadata
            .checked_add(omitted_statements)
            .ok_or(AccountStateExportError::Incomplete)?;
        let accepted: HashSet<_> = contacts
            .values()
            .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect();
        let peer_evidence: HashMap<_, _> = prepared
            .evidence
            .peer_governance()
            .iter()
            .map(|peer| (peer.peer_account, peer))
            .collect();
        let mut relationships = Vec::new();
        for document in prepared.evidence.documents() {
            let Some(descriptor) = &document.descriptor.relationship else {
                continue;
            };
            if !accepted.contains(&descriptor.peer_account) {
                continue;
            }
            let mut saved =
                hub_viewbase::RelationshipDocument::load(descriptor.clone(), &document.bytes)
                    .map_err(|_| AccountStateExportError::Incomplete)?;
            let peer = peer_evidence.get(&descriptor.peer_account).copied();
            relationships.push(ExportRelationship {
                descriptor: descriptor.clone(),
                records: BoundedVec::new(
                    saved
                        .records()
                        .map_err(|_| AccountStateExportError::Incomplete)?,
                )
                .map_err(|_| AccountStateExportError::Snapshot)?,
                peer_governance: BoundedVec::new(
                    peer.map_or_else(Vec::new, |peer| peer.operations.clone()),
                )
                .map_err(|_| AccountStateExportError::Snapshot)?,
                peer_manifests: BoundedVec::new(
                    peer.map_or_else(Vec::new, |peer| peer.manifests.clone()),
                )
                .map_err(|_| AccountStateExportError::Snapshot)?,
            });
        }
        // R-H1: a pair an adoption could not merge rides along as the copy held it, until a
        // later adoption merges it. A pair with a document on this device is its own.
        let documented: HashSet<_> = prepared
            .evidence
            .documents()
            .iter()
            .filter_map(|document| document.descriptor.relationship.as_ref())
            .map(|descriptor| descriptor.peer_account)
            .collect();
        for parked in recovery.parked {
            if !documented.contains(&parked.descriptor.peer_account) {
                relationships.push(parked);
            }
        }
        let mut signed_activity = HashMap::new();
        let mut carried = HashSet::new();
        for pair in &relationships {
            for record in pair.records.as_slice() {
                record
                    .validate_for_descriptor(&pair.descriptor)
                    .map_err(|_| AccountStateExportError::Incomplete)?;
                if record.record_kind == hub_core::relationship_publication::RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
                    let event = hub_core::codec::decode_canonical_body::<hub_core::relationship::SignedRelationshipEvent>(
                        record.value.as_slice(),
                    ).map_err(|_| AccountStateExportError::Incomplete)?;
                    event.validate_integrity().map_err(|_| AccountStateExportError::Incomplete)?;
                    if event.unsigned.id_body.event_kind == hub_core::wire::RelationshipEventKind::CONTACT_ACCEPTED {
                        carried.insert(pair.descriptor.peer_account);
                    }
                    let last = signed_activity.entry(pair.descriptor.peer_account).or_insert(0);
                    *last = (*last).max(event.unsigned.id_body.created_at_ms);
                }
            }
        }
        // A restored friend can remain silent indefinitely. Keep the contact and
        // its retry material, and count the missing signed relationship separately.
        let uncovered = u32::try_from(accepted.difference(&carried).count())
            .map_err(|_| AccountStateExportError::Incomplete)?;
        let awaited: HashSet<_> = pending_friends
            .iter()
            .map(|row| row.contact.peer_account)
            .collect();
        let awaited_uncovered = accepted
            .difference(&carried)
            .all(|peer| awaited.contains(peer))
            .then_some(uncovered);
        let applied_checkpoint = prepared
            .applied_checkpoint
            .as_ref()
            .map(|checkpoint| checkpoint.operation_id());
        // Rule H (AP-5): a restored device must re-validate the applied checkpoint, so every
        // covered head operation rides in the carry, also a proof-only or frozen-out one.
        let head_ids: HashSet<_> = prepared
            .applied_checkpoint
            .as_ref()
            .map(|checkpoint| {
                checkpoint
                    .checkpoint()
                    .covered
                    .as_slice()
                    .iter()
                    .map(|head| head.operation_id)
                    .collect()
            })
            .unwrap_or_default();
        let mut carry = HashMap::new();
        for source in &prepared.sources {
            for accepted in source.accepted() {
                let operation = accepted.operation();
                if head_ids.contains(&operation.unsigned.operation_id)
                    || !prepared
                        .applied_checkpoint
                        .as_ref()
                        .is_some_and(|checkpoint| checkpoint.prunes(operation))
                {
                    carry.insert(operation.unsigned.operation_id, operation.clone());
                }
            }
        }
        if prepared.applied_checkpoint.is_some() {
            for operation in prepared
                .applied_container_operations()
                .map_err(|_| AccountStateExportError::Incomplete)?
            {
                if head_ids.contains(&operation.unsigned.operation_id) {
                    carry
                        .entry(operation.unsigned.operation_id)
                        .or_insert(operation);
                }
            }
        }
        let mut origin_map = HashMap::new();
        for body in prepared.document_catalog.descriptors() {
            let id = hub_core::governance::derive_document_id(body)
                .map_err(|_| AccountStateExportError::Incomplete)?;
            origin_map.insert(id, body.clone());
        }
        for descriptor in prepared
            .evidence
            .origin_descriptors()
            .iter()
            .cloned()
            .chain(
                prepared
                    .evidence
                    .documents()
                    .iter()
                    .filter_map(|document| document.descriptor.account.clone()),
            )
        {
            let id = hub_core::governance::derive_document_id(&descriptor)
                .map_err(|_| AccountStateExportError::Incomplete)?;
            origin_map.insert(id, descriptor);
        }
        let mut origins = origin_map.into_iter().collect::<Vec<_>>();
        budget::radix_order(&mut origins, |(id, _)| *id.as_bytes());
        let origin_descriptors: Vec<_> = origins.into_iter().map(|(_, body)| body).collect();
        let catalog =
            hub_viewbase::DocumentCatalog::new(identity.account_id(), &origin_descriptors)
                .map_err(|_| AccountStateExportError::Incomplete)?;
        // Applied checkpoint records can be carried in a rotated account document rather
        // than accepted above the covered source head. Preserve original extracted bytes.
        if let Some(id) = applied_checkpoint
            && !carry.contains_key(&id)
        {
            for document in prepared
                .evidence
                .documents()
                .iter()
                .filter(|document| document.descriptor.account.is_some())
            {
                let descriptor = crate::sync::AccountDocumentDescriptor::new(
                    identity.account_id(),
                    document.descriptor.account.clone().unwrap(),
                )
                .map_err(|_| AccountStateExportError::Incomplete)?;
                let (extracted, _) =
                    hub_viewbase::account_document::extract_saved_account_document_with_catalog(
                        &descriptor,
                        &document.bytes,
                        crate::sync::DocumentLimits::production(),
                        &catalog,
                    )
                    .map_err(|_| AccountStateExportError::Incomplete)?;
                if let Some(operation) = extracted
                    .operations
                    .into_iter()
                    .find(|op| op.unsigned.operation_id == id)
                {
                    let op_body = &operation.unsigned.id_body;
                    let manifest = prepared
                        .evidence
                        .manifests()
                        .iter()
                        .find(|manifest| manifest.manifest_id == op_body.author_manifest_id)
                        .ok_or(AccountStateExportError::Incomplete)?;
                    let author = manifest
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .find(|device| {
                            device.device_id == op_body.author_device_id
                                && device.device_generation == op_body.author_device_generation
                        })
                        .ok_or(AccountStateExportError::Incomplete)?;
                    hub_crypto::verify_device_operation(author.signing_public_key, &operation)
                        .map_err(|_| AccountStateExportError::Incomplete)?;
                    carry.insert(id, operation);
                    break;
                }
            }
        }
        let photo = match &body.profile {
            Some(profile) => self
                .profile_avatar_reference_for_operation(identity.account_id(), profile.operation_id)
                .map_err(|_| AccountStateExportError::Incomplete)?
                .ok_or(AccountStateExportError::Incomplete)?,
            None => None,
        };
        let mut contact_reachability = HashMap::new();
        for contact in body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contacts.contains_key(&contact.peer_account))
        {
            let endpoints = match peer_evidence
                .get(&contact.peer_account)
                .filter(|peer| peer.frontier.is_some())
            {
                Some(peer) => current_peer_endpoints(peer.peer_account, &peer.operations)?,
                None => Vec::new(),
            };
            contact_reachability.insert(
                contact.peer_account,
                ExportContactReachability {
                    account_id: contact.peer_account,
                    endpoints: BoundedVec::new(endpoints)
                        .map_err(|_| AccountStateExportError::Snapshot)?,
                },
            );
        }
        for row in &pending_friends {
            if contact_reachability
                .get(&row.contact.peer_account)
                .is_some_and(|route| !route.endpoints.is_empty())
            {
                continue;
            }
            let mut endpoints: Vec<_> = row
                .requests
                .as_slice()
                .iter()
                .map(|request| request.unsigned.service_endpoint_id)
                .collect();
            budget::radix_order(&mut endpoints, |id| *id.as_bytes());
            endpoints.dedup();
            contact_reachability.insert(
                row.contact.peer_account,
                ExportContactReachability {
                    account_id: row.contact.peer_account,
                    endpoints: BoundedVec::new(endpoints)
                        .map_err(|_| AccountStateExportError::Snapshot)?,
                },
            );
        }
        let mut contact_reachability: Vec<_> = contact_reachability.into_values().collect();
        budget::radix_order(&mut contact_reachability, |route| {
            *route.account_id.as_bytes()
        });
        // #181: the names the friend list shows now (card, request, or an earlier backup's),
        // so a restored list shows them before any card arrives.
        let projected = self
            .project_account_from_checkpoint(
                identity.account_id(),
                0,
                Some(prepared.checkpoint.checkpoint()),
            )
            .map(|view| view.contacts);
        let mut contact_names = Vec::new();
        let projected = projected.unwrap_or_else(|_| {
            omitted_metadata += 1; // the optional contact-name projection
            Default::default()
        });
        for contact in projected {
            if !contacts.contains_key(&contact.account_id) {
                continue;
            }
            if let Some(profile) = contact.profile
                && !profile.display_name.is_empty()
            {
                if let Ok(display_name) = BoundedString::new(profile.display_name) {
                    contact_names.push(ExportContactName {
                        account_id: contact.account_id,
                        display_name,
                    });
                } else {
                    omitted_metadata += 1;
                }
            }
        }
        budget::radix_order(&mut contact_names, |name| *name.account_id.as_bytes());
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let mut activity = HashMap::new();
        for relationship in &relationships {
            let peer = relationship.descriptor.peer_account;
            let last = self
                .store()
                .message_archive()
                .newest_shown_created_at(identity.account_id(), peer, now)
                .map_err(|_| AccountStateExportError::Incomplete)?
                .unwrap_or_else(|| signed_activity.get(&peer).copied().unwrap_or(0).min(now));
            activity.insert(peer, last);
        }
        let excess_relationships = u32::try_from(
            relationships
                .len()
                .saturating_sub(hub_core::account_state_export::MAX_EXPORT_RELATIONSHIPS),
        )
        .map_err(|_| AccountStateExportError::Incomplete)?;
        if excess_relationships > 0 {
            budget::prioritize_relationships(&mut relationships, &activity);
            relationships.truncate(hub_core::account_state_export::MAX_EXPORT_RELATIONSHIPS);
        }
        let omitted_relationships = uncovered
            .checked_add(excess_relationships)
            .ok_or(AccountStateExportError::Incomplete)?;
        let mut contacts: Vec<_> = contacts.into_values().collect();
        budget::radix_order(&mut contacts, |contact| *contact.peer_account.as_bytes());
        let mut carry: Vec<_> = carry.into_values().collect();
        budget::radix_order(&mut carry, |op| *op.unsigned.operation_id.as_bytes());
        let mut snapshot = AccountStateExport {
            version: WireVersion::new(),
            owner: identity.account_id(),
            profile: body.profile.clone(),
            photo,
            contacts: BoundedVec::new(contacts).map_err(|_| AccountStateExportError::Incomplete)?,
            contact_reachability: BoundedVec::new(contact_reachability)
                .map_err(|_| AccountStateExportError::Snapshot)?,
            spaces: body.space_directory.clone(),
            blocks: BoundedVec::new(
                prepared
                    .checkpoint
                    .blocks()
                    .iter()
                    .map(|(account_id, operation_id)| ExportBlock {
                        account_id: *account_id,
                        operation_id: *operation_id,
                    })
                    .collect(),
            )
            .map_err(|_| AccountStateExportError::Snapshot)?,
            preferences,
            relationships: BoundedVec::new(relationships)
                .map_err(|_| AccountStateExportError::Snapshot)?,
            account_carry: BoundedVec::new(carry).map_err(|_| AccountStateExportError::Snapshot)?,
            applied_checkpoint,
            omitted: hub_core::account_state_export::ExportOmissions {
                metadata: omitted_metadata,
                ..Default::default()
            },
            origin_descriptors: BoundedVec::new(origin_descriptors)
                .map_err(|_| AccountStateExportError::Snapshot)?,
            ext: hub_core::account_state_export::AccountStateExportExt {
                created_at_ms: Some(hub_core::time::unix_now_ms_saturating()),
                omitted_relationships: (omitted_relationships > 0).then_some(omitted_relationships),
                contact_names: (!contact_names.is_empty())
                    .then(|| BoundedVec::new(contact_names))
                    .transpose()
                    .map_err(|_| AccountStateExportError::Snapshot)?,
                ignores: (!ignores.is_empty())
                    .then(|| BoundedVec::new(ignores))
                    .transpose()
                    .map_err(|_| AccountStateExportError::Snapshot)?,
                buddy_trust: (!buddy_trust.is_empty())
                    .then(|| BoundedVec::new(buddy_trust))
                    .transpose()
                    .map_err(|_| AccountStateExportError::Snapshot)?,
                ..Default::default()
            },
        };
        budget::fit(&mut snapshot, &activity)?;
        let partial = snapshot.omitted != Default::default()
            || snapshot
                .ext
                .omitted_relationships
                .is_some_and(|count| count != 0);
        let awaits_friends_only = snapshot.omitted == Default::default()
            && awaited_uncovered.is_some_and(|count| {
                count > 0 && snapshot.ext.omitted_relationships == Some(count)
            });
        // Canonical encoder measures before allocating its large output; plaintext is zeroized.
        let plaintext = Zeroizing::new(encode_canonical_body(&snapshot).map_err(
            |error| match error {
                hub_core::codec::CanonicalWireError::BodyTooLarge { .. } => {
                    AccountStateExportError::TooLarge
                }
                _ => AccountStateExportError::Snapshot,
            },
        )?);
        if self
            .store()
            .account_views()
            .evidence_revision(identity.account_id())?
            != revision
            || self.store().local_identity()? != Some(identity)
        {
            return Err(AccountStateExportError::Stale);
        }
        self.require_export_authority(identity)?;
        // #58/#59 lineage: the newest backup this device's state builds on (one it adopted or
        // sealed; a copy merely offered during a restore never counts). A fresh start only
        // when the person chose it: a restored device that went on without its backup
        // ("Skip backup", confirmed) and adopted none since.
        let skipped = identity.kind() == hub_store::LocalIdentityKind::Restored
            && crate::account_restore::backup_search::chose_fresh_start(self);
        let based_on = self
            .store()
            .own_account_backup_versions()
            .export_predecessor(identity, skipped)?;
        let fresh_start = (based_on.is_none() && skipped).then_some(());
        let min_counter = if fresh_start.is_some() {
            hub_core::time::unix_now_ms_saturating()
        } else {
            0
        };
        let version = self
            .store()
            .own_account_backup_versions()
            .reserve_export(&binding, min_counter)?;
        let ext = hub_core::account_backup::AccountBackupExt {
            author_device_generation: Some(identity.device_generation()),
            based_on,
            fresh_start,
            ..Default::default()
        };
        let bytes = root.seal_account_backup_with(
            version,
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &plaintext,
            ext,
            entropy,
        )?;
        let verified = verify_account_backup(&bytes, identity.account_id())?;
        // A file with an unreadable history page never reaches the signed floor.
        // Release the snapshot lock before scanning history. The final CAS still
        // rejects newer seals or changes to the captured account evidence.
        drop(operation);
        let history = if let Some((device, part_row_bytes)) = history_source {
            history::seal_history_parts(
                self,
                root,
                device,
                identity.account_id(),
                version,
                &verified.envelope().unsigned.ext,
                part_row_bytes,
                entropy,
            )?
        } else {
            Vec::new()
        };
        // CAS catches authority/source/frontier changes during sealing in one short writer.
        if !partial {
            self.store()
                .own_account_backup_versions()
                .observe_export_signed_floor(&binding, &verified)?;
            // RT-12: the recovery record names the newest backup; this one republishes it.
            self.signal_mailbox_work(identity.account_id());
        }
        Ok(PendingAccountStateExport {
            bytes,
            history,
            binding,
            partial,
            awaits_friends_only,
        })
    }
    fn require_export_authority(
        &self,
        identity: LocalIdentity,
    ) -> Result<(), AccountStateExportError> {
        let devices = self
            .devices()
            .list_readonly()
            .map_err(|_| AccountStateExportError::Authority)?;
        if devices.account_id != identity.account_id()
            || !devices.devices.iter().any(|device| {
                device.is_local
                    && device.device_id == identity.device_id()
                    && device.device_generation == identity.device_generation()
                    && device.status == DeviceAuthorityStatus::Active
            })
        {
            return Err(AccountStateExportError::Authority);
        }
        Ok(())
    }
}

fn current_peer_endpoints(
    account: hub_core::ids::AccountId,
    operations: &[hub_core::governance::GovernanceEnvelope],
) -> Result<Vec<hub_core::ids::IrohEndpointId>, AccountStateExportError> {
    let complete = hub_viewbase::validate_complete_governance(account, operations)
        .map_err(|_| AccountStateExportError::Incomplete)?;
    let authority = complete
        .authority_snapshot()
        .map_err(|_| AccountStateExportError::Incomplete)?;
    let mut endpoints: Vec<_> = authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .map(|device| device.iroh_endpoint_id)
        .collect();
    budget::radix_order(&mut endpoints, |id| *id.as_bytes());
    endpoints.dedup();
    Ok(endpoints)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InitialVaultProtector;
    use hub_core::{bounded::BoundedString, codec::decode_canonical_body};
    use hub_crypto::{OsEntropy, VaultPassword, VaultRecordKind};
    use hub_store::VaultKey;
    fn prefs() -> ExportPreferences {
        ExportPreferences {
            language: BoundedString::new("tr".to_owned()).unwrap(),
            theme: BoundedString::new("dark".to_owned()).unwrap(),
            requests_with_code: Some(true),
            requests_from_spaces: Some(false),
            protect_trusted_friends: None,
            nicknames: BoundedVec::new(Vec::new()).unwrap(),
            spaces: BoundedVec::new(Vec::new()).unwrap(),
            desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
            ext: hub_core::codec::OpaqueExtensions::default(),
        }
    }

    #[test]
    fn export_003_no_silent_replacement() {
        let profile = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(profile.path())).unwrap();
        let password = VaultPassword::new("test-export-partial");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let owner = app.store().local_identity().unwrap().unwrap().account_id();
        let root = app
            .store()
            .vault()
            .unlock_root_password(VaultKey::new(owner, VaultRecordKind::Root), &password, 1)
            .unwrap();
        let complete = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        app.keep_own_backup_for_buddies(complete.bytes(), 1)
            .unwrap();
        let versions = app.store().own_account_backup_versions();
        let before = versions.state(owner).unwrap();
        let mut large = prefs();
        large.desktop_documents = BoundedVec::new(
            (0..32)
                .map(
                    |n| hub_core::account_state_export::ExportPreferenceDocument {
                        key: BoundedString::new(format!("doc-{n:02}")).unwrap(),
                        value: BoundedString::new("x".repeat(512 * 1024)).unwrap(),
                    },
                )
                .collect(),
        )
        .unwrap();
        let pending = app
            .export_account_state(Some(&root), large, &mut OsEntropy)
            .unwrap();
        let snapshot: AccountStateExport =
            decode_canonical_body(&root.open_account_backup(pending.bytes()).unwrap()).unwrap();
        assert_eq!(snapshot.omitted.preferences, 32);
        assert_eq!(
            versions.state(owner).unwrap().newest_known(),
            before.newest_known()
        );
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("backup");
        std::fs::write(&destination, b"complete copy").unwrap();
        assert!(matches!(
            pending.stage(&app, &destination),
            Err(AccountStateExportError::Incomplete)
        ));
        assert_eq!(std::fs::read(destination).unwrap(), b"complete copy");
        let cancelled = dir.path().join("cancelled");
        drop(pending.stage(&app, &cancelled).unwrap());
        assert!(!cancelled.exists());
        assert_eq!(
            versions.state(owner).unwrap().signed_floor,
            before.signed_floor
        );
        let raced = dir.path().join("raced");
        let staged = pending.stage(&app, &raced).unwrap();
        std::fs::write(&raced, b"another complete copy").unwrap();
        assert!(staged.promote(&app).is_err());
        assert_eq!(std::fs::read(raced).unwrap(), b"another complete copy");
        // This is the exact value published as RecoveryMetadata.ext.newest_backup.
        assert_eq!(
            versions.state(owner).unwrap().newest_known(),
            before.newest_known()
        );
        let new_path = dir.path().join("partial");
        pending.save(&app, &new_path).unwrap();
        assert_eq!(std::fs::read(new_path).unwrap(), pending.file_bytes());
        let after = versions.state(owner).unwrap();
        assert_eq!(after.newest_known(), before.newest_known());
        assert_eq!(after.adopted_floor, before.adopted_floor);
        assert!(after.reserved_counter > before.reserved_counter);
        assert_eq!(
            app.store()
                .backup_buddies()
                .held_file(owner)
                .unwrap()
                .unwrap()
                .1,
            complete.bytes()
        );
        drop(app);
        let app = HubApp::open(Some(profile.path())).unwrap();
        assert_eq!(
            app.store()
                .own_account_backup_versions()
                .state(owner)
                .unwrap()
                .newest_known(),
            before.newest_known()
        );
    }

    #[test]
    fn export_003_no_silent_replacement_with_silent_restored_friends() {
        let profile = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(profile.path())).unwrap();
        let password = VaultPassword::new("test-export-silent");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let owner = app.store().local_identity().unwrap().unwrap().account_id();
        let root = app
            .store()
            .vault()
            .unlock_root_password(VaultKey::new(owner, VaultRecordKind::Root), &password, 1)
            .unwrap();
        let complete = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        app.keep_own_backup_for_buddies(complete.bytes(), 1)
            .unwrap();
        let before = app
            .store()
            .own_account_backup_versions()
            .state(owner)
            .unwrap();
        for marker in [9, 3, 7] {
            app.store()
                .put_pending_backup_friend(
                    owner,
                    &hub_store::PendingBackupFriend {
                        contact: hub_core::account_state_export::ExportContact {
                            peer_account: hub_core::ids::AccountId::from_bytes([marker; 32]),
                            state: hub_core::wire::ContactState::ACCEPTED,
                            request_id: None,
                        },
                        requests: Default::default(),
                        retry_at_ms: 0,
                    },
                )
                .unwrap();
        }
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let pending = app
            .export_account_backup_file(Some(&root), &device, prefs(), &mut OsEntropy)
            .unwrap();
        let snapshot: AccountStateExport =
            decode_canonical_body(&root.open_account_backup(pending.bytes()).unwrap()).unwrap();
        assert_eq!(snapshot.ext.omitted_relationships, Some(3));
        assert_eq!(
            snapshot
                .contacts
                .as_slice()
                .iter()
                .map(|contact| contact.peer_account.as_bytes()[0])
                .collect::<Vec<_>>(),
            [3, 7, 9]
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("friends.yabk");
        pending.save(&app, &file).unwrap();
        assert_eq!(std::fs::read(file).unwrap(), pending.file_bytes());
        assert_eq!(
            app.store()
                .own_account_backup_versions()
                .state(owner)
                .unwrap()
                .newest_known(),
            before.newest_known()
        );
        assert_eq!(
            app.store()
                .backup_buddies()
                .held_file(owner)
                .unwrap()
                .unwrap()
                .1,
            complete.bytes()
        );
    }

    #[test]
    fn export_003_later_restore_can_apply_the_last_complete_friend_copy() {
        let dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let password = VaultPassword::new("test-export-followup");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let owner = app.store().local_identity().unwrap().unwrap().account_id();
        let root = app
            .store()
            .vault()
            .unlock_root_password(VaultKey::new(owner, VaultRecordKind::Root), &password, 1)
            .unwrap();
        let complete = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        app.keep_own_backup_for_buddies(complete.bytes(), 1)
            .unwrap();
        let partial = app
            .export_desktop_backup(&root, None, prefs(), true, &mut OsEntropy)
            .unwrap();
        assert!(partial.is_partial());
        let out = tempfile::tempdir().unwrap();
        let raced = out.path().join("raced");
        let staged = partial.stage(&app, &raced).unwrap();
        std::fs::write(&raced, complete.bytes()).unwrap();
        assert!(staged.promote(&app).is_err());
        let versions = app.store().own_account_backup_versions();
        let advertised = versions.state(owner).unwrap().newest_known().unwrap();
        let saved = partial.save(&app, &out.path().join("partial")).unwrap();
        assert!(matches!(
            saved,
            AccountStateExportSaveOutcome::PartialSaved { .. }
        ));
        assert_eq!(
            versions.state(owner).unwrap().newest_known(),
            Some(advertised)
        );

        let fresh = tempfile::tempdir().unwrap();
        let restored = HubApp::open(Some(fresh.path())).unwrap();
        restored
            .import_account(
                &root.backup_words(),
                InitialVaultProtector::Password(&password),
            )
            .unwrap();
        let journal = restored.store().account_backup_adoptions();
        let restore = journal.restore_identity(owner).unwrap();
        journal.raise_restore_anchor(restore, advertised).unwrap();
        restored
            .store()
            .write_restore_backup_search_window(hub_store::RestoreBackupSearchWindow {
                opened_ms: 1,
                until_ms: 100,
                skipped: false,
                started_empty: false,
            })
            .unwrap();
        let (_, friend) = app
            .store()
            .backup_buddies()
            .held_file(owner)
            .unwrap()
            .unwrap();
        let review = journal
            .review_decision(
                owner,
                &friend,
                &[],
                hub_store::BackupDecisionMode::Restore {
                    source: hub_store::RestoreAttemptSource::Friend,
                    defer: false,
                },
                hub_store::BackupDecisionIntent::Current,
                hub_store::BackupSettingsDisposition::ApplyReviewed,
            )
            .unwrap();
        assert_eq!(advertised, review.version());
        journal.begin_reviewed(&review, &friend, &[], 2).unwrap();
        assert_eq!(
            journal.resume_decision(owner).unwrap().unwrap().settings,
            hub_store::BackupSettingsDisposition::ApplyReviewed
        );
    }

    #[test]
    fn export_003_no_silent_replacement_on_unreadable_dm() {
        let profile = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(profile.path())).unwrap();
        let password = VaultPassword::new("test-export-hold");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let owner = app.store().local_identity().unwrap().unwrap().account_id();
        let root = app
            .store()
            .vault()
            .unlock_root_password(VaultKey::new(owner, VaultRecordKind::Root), &password, 1)
            .unwrap();
        use hub_core::direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage};
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let wrong = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let complete = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        app.keep_own_backup_for_buddies(complete.bytes(), 1)
            .unwrap();
        let before = app
            .store()
            .own_account_backup_versions()
            .state(owner)
            .unwrap()
            .newest_known();
        for marker in 1..=3u8 {
            let sealing = if marker == 2 { &wrong } else { &device };
            let id = hub_store::dm_id_fixtures::bound_id_with_salt(owner, [marker; 16]);
            let text = DirectMessage::encode_text(
                "test",
                None,
                hub_crypto::new_delivery_id_salt(&mut OsEntropy).unwrap(),
            )
            .unwrap();
            app.store()
                .message_archive()
                .admit_copied(
                    sealing,
                    owner,
                    hub_store::CopiedArchiveMessage {
                        sibling_device_id: sealing.device_id(),
                        sibling_device_generation: sealing.generation(),
                        peer_account_id: hub_core::ids::AccountId::from_bytes([42; 32]),
                        direction: hub_crypto::LocalMessageDirection::Outgoing,
                        delivery_id: id,
                        packet_id: hub_core::ids::PacketId::from_bytes([marker; 32]),
                        created_at_ms: u64::from(marker),
                        content_type: DIRECT_MESSAGE_CONTENT_TYPE,
                        body: &hub_store::dm_id_fixtures::salted(
                            id,
                            DIRECT_MESSAGE_CONTENT_TYPE,
                            &text,
                        ),
                    },
                    10,
                    &mut OsEntropy,
                )
                .unwrap();
            if marker != 2 {
                let reader = if marker == 1 { &wrong } else { &device };
                assert!(matches!(
                    app.export_account_backup_file(Some(&root), reader, prefs(), &mut OsEntropy),
                    Err(AccountStateExportError::Incomplete)
                ));
                assert_eq!(
                    app.store()
                        .own_account_backup_versions()
                        .state(owner)
                        .unwrap()
                        .newest_known(),
                    before
                );
                assert_eq!(
                    app.store()
                        .backup_buddies()
                        .held_file(owner)
                        .unwrap()
                        .unwrap()
                        .1,
                    complete.bytes()
                );
            }
        }
    }
    #[test]
    fn export_003_no_silent_replacement_on_stalled_history_cursor() {
        let profile = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(profile.path())).unwrap();
        let password = VaultPassword::new("test-export-stalled");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let owner = app.store().local_identity().unwrap().unwrap().account_id();
        let root = app
            .store()
            .vault()
            .unlock_root_password(VaultKey::new(owner, VaultRecordKind::Root), &password, 1)
            .unwrap();
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        history::STALL_PAGE.with(|flag| flag.set(true));
        assert!(matches!(
            app.export_account_backup_file(Some(&root), &device, prefs(), &mut OsEntropy),
            Err(AccountStateExportError::Incomplete)
        ));
        assert!(
            app.store()
                .own_account_backup_versions()
                .state(owner)
                .unwrap()
                .newest_known()
                .is_none()
        );
    }
    #[test]
    fn root_export_roundtrip_keeps_identity_and_reserves_monotonic_versions() {
        let dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let password = VaultPassword::new("export-roundtrip-password");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1000,
            )
            .unwrap();
        let first = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        let plaintext = root.open_account_backup(first.bytes()).unwrap();
        let snapshot: AccountStateExport = decode_canonical_body(&plaintext).unwrap();
        assert_eq!(snapshot.owner, identity.account_id());
        assert_eq!(snapshot.preferences, prefs());
        assert_eq!(app.store().local_identity().unwrap(), Some(identity));
        let second = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        let first_version = verify_account_backup(first.bytes(), identity.account_id())
            .unwrap()
            .envelope()
            .unsigned
            .metadata
            .backup_version;
        let second_version = verify_account_backup(second.bytes(), identity.account_id())
            .unwrap()
            .envelope()
            .unsigned
            .metadata
            .backup_version;
        assert!(second_version > first_version);
        let export_dir = tempfile::tempdir().unwrap();
        let destination = export_dir.path().join("export.hubabk");
        std::fs::write(&destination, b"last-valid-copy").unwrap();
        assert!(matches!(
            first.save(&app, &destination),
            Err(AccountStateExportError::Stale)
        ));
        assert_eq!(std::fs::read(&destination).unwrap(), b"last-valid-copy");
        second.save(&app, &destination).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), second.bytes());
        assert!(matches!(
            app.export_account_state(None, prefs(), &mut OsEntropy),
            Err(AccountStateExportError::WaitingForUnlock)
        ));
        assert_eq!(std::fs::read(&destination).unwrap(), second.bytes());
    }
    #[test]
    fn a_block_and_an_ignore_export_to_both_a_buddy_copy_and_a_file_and_round_trip() {
        use crate::friend_test_support::account::Account;
        use hub_core::friend::FriendDisplayName;
        let password = VaultPassword::new("current-first-contact-fixture");
        let alice = Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            71,
        );
        let carol = Account::new(
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
            72,
        );
        alice.knows(&carol);
        carol.knows(&alice);
        let requested = carol
            .app
            .friend_authoring()
            .request(
                carol.device.as_ref(),
                carol.app.current_manifest_authority(carol.id).unwrap(),
                &carol.card,
                &alice.card,
                FriendDisplayName::new("Carol".to_owned()).unwrap(),
                1_200,
                &mut OsEntropy,
            )
            .unwrap();
        crate::friend_test_support::admit_request(
            &alice.app,
            &alice.device,
            &requested.request,
            &carol.operations,
            1_201,
        )
        .unwrap();
        alice.app.rebuild_account_view(alice.id).unwrap();
        alice
            .app
            .friend_private_decisions()
            .ignore(alice.device.as_ref(), carol.id, requested.request_id, 1_300)
            .unwrap();
        alice
            .app
            .friend_private_decisions()
            .block(
                alice.device.as_ref(),
                hub_core::ids::AccountId::from_bytes([9; 32]),
                1_400,
            )
            .unwrap();
        alice.app.rebuild_account_view(alice.id).unwrap();
        let root = alice
            .app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(alice.id, VaultRecordKind::Root),
                &password,
                1_500,
            )
            .unwrap();
        let pending = alice
            .app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .expect("a block and an ignore are not invalid preferences");
        assert!(
            alice
                .app
                .keep_own_backup_for_buddies(pending.bytes(), 1_600)
                .is_ok(),
            "the buddy copy is kept"
        );
        assert!(
            alice
                .app
                .backup_buddies_status()
                .unwrap()
                .own_backup
                .is_some(),
            "the buddy path holds the exported copy"
        );
        let (_, buddy_copy) = alice
            .app
            .store()
            .backup_buddies()
            .held_file(alice.id)
            .unwrap()
            .expect("the buddy path holds the exact file");
        assert_eq!(buddy_copy, pending.bytes());
        let (adoption, decision) = alice
            .app
            .adopt_settings_account_backup(&root, &buddy_copy)
            .expect("the buddy copy round-trips");
        assert_eq!(adoption.blocks, 1);
        assert!(alice.app.finish_account_backup_reviewed(&decision).unwrap());
        let export_dir = tempfile::tempdir().unwrap();
        let destination = export_dir.path().join("blocked-and-ignored.yabk");
        pending.save(&alice.app, &destination).unwrap();
        let file = std::fs::read(&destination).unwrap();
        let plaintext = root.open_account_backup(&file).unwrap();
        let snapshot: AccountStateExport = decode_canonical_body(&plaintext).unwrap();
        assert_eq!(snapshot.blocks.len(), 1);
        assert!(snapshot.contacts.as_slice().iter().any(|contact| {
            contact.peer_account == carol.id
                && contact.state == hub_core::wire::ContactState::IGNORED
        }));
        let adopted = alice
            .app
            .adopt_account_backup(Some(&root), &file)
            .expect("the file round-trips");
        assert_eq!(adopted.blocks, 1);
    }

    #[test]
    fn wrong_unlocked_root_never_reserves_or_replaces_export() {
        let dir = tempfile::tempdir().unwrap();
        let other_dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let other = HubApp::open(Some(other_dir.path())).unwrap();
        let password = VaultPassword::new("export-authority-password");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        other
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let other_identity = other.store().local_identity().unwrap().unwrap();
        let root = other
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(other_identity.account_id(), VaultRecordKind::Root),
                &password,
                1000,
            )
            .unwrap();
        let before = app
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap();
        assert!(matches!(
            app.export_account_state(Some(&root), prefs(), &mut OsEntropy),
            Err(AccountStateExportError::Authority)
        ));
        assert_eq!(
            app.store()
                .own_account_backup_versions()
                .state(identity.account_id())
                .unwrap(),
            before
        );
        assert_eq!(app.store().local_identity().unwrap(), Some(identity));
    }

    #[test]
    fn real_source_publication_invalidates_pending_export_without_losing_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let password = VaultPassword::new("export-source-change-password");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1000,
            )
            .unwrap();
        let pending = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        let export_dir = tempfile::tempdir().unwrap();
        let destination = export_dir.path().join("account.hubabk");
        pending.save(&app, &destination).unwrap();
        let prior = std::fs::read(&destination).unwrap();
        let floor = app
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap();
        let device = app.unlock_local_device_password(&password, 1001).unwrap();
        app.profile_authoring()
            .set(
                device.signing_device(),
                crate::ProfileUpdate {
                    display_name: BoundedString::new("Updated profile".to_owned()).unwrap(),
                    about: None,
                    status: None,
                    avatar: crate::ProfileAvatarUpdate::Remove,
                    banner: crate::ProfileBannerUpdate::Remove,
                    automated: None,
                },
                1002,
            )
            .unwrap();
        assert!(pending.save(&app, &destination).is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), prior);
        assert_eq!(
            app.store()
                .own_account_backup_versions()
                .state(identity.account_id())
                .unwrap(),
            floor
        );
        let next = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        let plaintext = root.open_account_backup(next.bytes()).unwrap();
        let snapshot: AccountStateExport = decode_canonical_body(&plaintext).unwrap();
        assert_eq!(
            snapshot.profile.unwrap().display_name.as_str(),
            "Updated profile"
        );
        assert_eq!(app.store().local_identity().unwrap(), Some(identity));
    }

    #[test]
    fn protected_destinations_do_not_replace_identity_database_or_prior_export() {
        let dir = tempfile::tempdir().unwrap();
        let export_dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let password = VaultPassword::new("protected-export-destination");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1000,
            )
            .unwrap();
        let pending = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        let prior = export_dir.path().join("prior.hubabk");
        pending.save(&app, &prior).unwrap();
        let prior_bytes = std::fs::read(&prior).unwrap();
        let floor = app
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap();
        let persisted = app.store().persisted_rows_fingerprint().unwrap();
        for target in [
            dir.path().join("identity.current"),
            dir.path().join("hub.redb"),
        ] {
            let original_identity = (target.file_name().unwrap() == "identity.current")
                .then(|| std::fs::read(&target).unwrap());
            assert!(matches!(
                pending.save(&app, &target),
                Err(AccountStateExportError::Destination(
                    hub_store::AccountExportDestinationError::Protected
                ))
            ));
            if let Some(original) = original_identity {
                assert_eq!(std::fs::read(&target).unwrap(), original);
            }
            assert_eq!(app.store().persisted_rows_fingerprint().unwrap(), persisted);
            assert_eq!(std::fs::read(&prior).unwrap(), prior_bytes);
            assert_eq!(app.store().local_identity().unwrap(), Some(identity));
            assert_eq!(
                app.store()
                    .own_account_backup_versions()
                    .state(identity.account_id())
                    .unwrap(),
                floor
            );
        }
        // Reopen the actual path too: a replacement must not hide behind the
        // still-live database handle. Compare every persisted row after restart.
        root.lock();
        drop(pending);
        drop(app);
        let reopened = HubApp::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened.store().persisted_rows_fingerprint().unwrap(),
            persisted
        );
        assert_eq!(reopened.store().local_identity().unwrap(), Some(identity));
        assert_eq!(
            reopened
                .store()
                .own_account_backup_versions()
                .state(identity.account_id())
                .unwrap(),
            floor
        );
        assert_eq!(std::fs::read(&prior).unwrap(), prior_bytes);
    }
    #[test]
    fn reachability_uses_current_authority_after_a_real_device_generation_retires() {
        use hub_core::governance::GovernanceRefs;
        let mnemonic = hub_crypto::AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let old = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let current = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let old_endpoint = hub_crypto::IrohEndpointSecret::from_bytes([10; 32]).endpoint_id();
        let current_endpoint = hub_crypto::IrohEndpointSecret::from_bytes([11; 32]).endpoint_id();
        let first = root
            .authorize_device(
                &old,
                old_endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let second = root
            .authorize_device(
                &current,
                current_endpoint,
                GovernanceRefs::new(vec![first.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let retired = root
            .revoke_device(
                old.device_id(),
                old.generation(),
                0,
                None,
                GovernanceRefs::new(vec![second.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        let ops = [first, second, retired];
        let endpoints = current_peer_endpoints(root.account_id(), &ops).unwrap();
        assert_eq!(endpoints, vec![current_endpoint]);
        assert!(!endpoints.contains(&old_endpoint));
    }
    #[test]
    fn staged_export_rechecks_new_signed_floor_before_atomic_promotion() {
        let dir = tempfile::tempdir().unwrap();
        let export_dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let password = VaultPassword::new("staged-export-floor-test");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1000,
            )
            .unwrap();
        let destination = export_dir.path().join("backup.hubabk");
        std::fs::write(&destination, b"previous-valid-copy").unwrap();
        let pending = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        let staged = pending.stage(&app, &destination).unwrap();
        let _newer = app
            .export_account_state(Some(&root), prefs(), &mut OsEntropy)
            .unwrap();
        assert!(staged.promote(&app).is_err());
        assert_eq!(std::fs::read(destination).unwrap(), b"previous-valid-copy");
        assert_eq!(app.store().local_identity().unwrap(), Some(identity));
    }
}

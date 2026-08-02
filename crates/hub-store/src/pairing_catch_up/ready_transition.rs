use hub_core::{
    account_view::AccountViewCheckpoint,
    codec::encode_canonical_body,
    device_catalog::derive_catalog_id,
    ids::{AccountId, CatalogId, ManifestId},
    manifest::TransportBinding,
};
use hub_crypto::CryptographicallyVerifiedHubCard;
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};
use redb::ReadableTable;

use crate::{
    AccountViewCheckpointStoreError, StoreError, TransportBindingCommitToken,
    account_view::{
        PreparedAccountEvidenceCas, UntrustedAccountViewEvidence,
        check_prepared_account_evidence_in_read, check_prepared_account_evidence_in_write,
    },
    activity_retention,
    hub_card::{
        PairingContactBatchInput, PreparedHubCardBatch, apply_checked_hub_card_batch_in_write,
        check_prepared_hub_card_batch_in_write, prepare_pairing_contacts_batch_in_read,
    },
    manifest::PreparedTrustedManifestGuard,
    pairing_bootstrap::{PairingBootstrapSnapshot, PairingBootstrapStage, state},
    peer_governance::pair_snapshot_in_read,
    schema,
    transport_binding::{
        enforce_commit_token, install_pairing_source_update_in_write,
        prepare_commit_token_for_binding_in_read,
    },
};

use super::{
    PairingCatchUpStoreError, PairingReadyState, PreparedEvidence, current_manifest_in_read,
    decode_value, validate_catalog_manifests_in_read, validate_evidence,
    validate_peer_governance_target, validate_ready_checkpoint,
};

const PREPARED_DIGEST_DOMAIN: &str = "hub.prepared-pairing-ready-transition.v1";
const MAX_EVIDENCE_GUARD_BYTES: usize =
    super::VALUE_HEADER_BYTES + super::MAX_PAIRING_CATCH_UP_BYTES;
const MAX_CHECKPOINT_BYTES: usize = hub_core::limits::ACCOUNT_VIEW_CHECKPOINT_BYTES;
const MAX_RETENTION_BYTES: usize = 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RawValueGuard {
    bytes: u64,
    digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawMutation {
    key: Vec<u8>,
    expected: Option<Vec<u8>>,
    proposed: Option<Vec<u8>>,
    maximum_bytes: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedPairingReadyTransition {
    account_id: AccountId,
    account_evidence: PreparedAccountEvidenceCas,
    bootstrap: state::PreparedBootstrapMutation,
    evidence: RawValueGuard,
    requester_transport: TransportBindingCommitToken,
    responder_transport: TransportBindingCommitToken,
    source_transport_binding: TransportBinding,
    source_transport_identity: [u8; 32],
    catalog_id: CatalogId,
    catalog_identity: [u8; 32],
    manifest_id: ManifestId,
    manifest_identity: [u8; 32],
    trusted_manifest: PreparedTrustedManifestGuard,
    peer_identity: [u8; 32],
    hub_cards: PreparedHubCardBatch,
    checkpoint: RawMutation,
    retention: RawMutation,
    ready: PairingReadyState,
    ready_bytes: Vec<u8>,
    digest: [u8; 32],
    _seal: Seal,
}

#[derive(Clone, Debug)]
struct Seal;

pub(crate) fn prepare_in_read(
    read: &redb::ReadTransaction,
    candidate: &UntrustedAccountViewEvidence,
    checkpoint: &AccountViewCheckpoint,
    checkpoint_bytes: Vec<u8>,
) -> Result<PreparedPairingReadyTransition, PairingCatchUpStoreError> {
    let account_evidence = candidate
        .prepared_account_cas()
        .ok_or(AccountViewCheckpointStoreError::CandidateMismatch)?
        .clone();
    if account_evidence.account_id() != candidate.account_id()
        || checkpoint.account_id != candidate.account_id()
        || encode_canonical_body(checkpoint)
            .map_err(|_| AccountViewCheckpointStoreError::InvalidCheckpoint)?
            != checkpoint_bytes
    {
        return Err(AccountViewCheckpointStoreError::CandidateMismatch.into());
    }
    check_prepared_account_evidence_in_read(read, &account_evidence)?;

    let account_id = checkpoint.account_id;
    let bootstrap = crate::pairing_bootstrap::bootstrap_snapshot_in_read(read, account_id)?
        .ok_or(PairingCatchUpStoreError::BootstrapMissing)?;
    let (evidence, evidence_guard) = read_evidence_and_guard(read, account_id)?;
    let manifest = current_manifest_in_read(read, account_id)?;
    let trusted_manifest = crate::manifest::prepare_trusted_manifest_guard_in_read(read, &manifest)
        .map_err(|_| PairingCatchUpStoreError::AuthorityMismatch)?;
    let prepared = validate_evidence(&evidence, &bootstrap, &manifest)?;
    validate_peer_governance_targets_in_read(
        read,
        account_id,
        prepared.catalog.peer_governance_summaries.as_slice(),
    )?;
    validate_catalog_manifests_in_read(read, prepared.catalog.manifest_refs.as_slice())?;

    let requester_transport =
        prepare_commit_token_for_binding_in_read(read, &prepared.requester_binding)?;
    let responder_transport =
        prepare_commit_token_for_binding_in_read(read, &prepared.responder_binding)?;
    let source_transport_binding = bootstrap.bundle.source_transport_binding.clone();
    let source_transport_identity = serialized_digest(&source_transport_binding)?;
    let hub_cards = prepare_hub_card_batch(read, account_id, checkpoint, &prepared)?;
    let ready = validate_ready_checkpoint(checkpoint, &manifest, &prepared)?;
    let next_bootstrap = ready_bootstrap(&bootstrap, ready)?;
    let ready_bytes = crate::pairing_bootstrap::encode_bootstrap_value(&next_bootstrap)?;
    let bootstrap = state::prepare_mutation_in_read(read, account_id, Some(ready_bytes.clone()))?;

    let retention_bytes = activity_retention::encode_ready_for_checkpoint(checkpoint)?;
    let checkpoint_mutation = prepare_raw_mutation(
        read,
        schema::ACCOUNT_VIEW_CHECKPOINTS,
        account_id.as_bytes().to_vec(),
        Some(checkpoint_bytes),
        MAX_CHECKPOINT_BYTES,
    )?;
    let retention = prepare_raw_mutation(
        read,
        schema::ACTIVITY_RETENTION_READY,
        account_id.as_bytes().to_vec(),
        Some(retention_bytes),
        MAX_RETENTION_BYTES,
    )?;
    let catalog_id = derive_catalog_id(&prepared.catalog)
        .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?;
    let catalog_identity = serialized_digest(&prepared.catalog)?;
    let manifest_identity = serialized_digest(&manifest)?;
    let peer_identity = serialized_digest(&prepared.catalog.peer_governance_summaries)?;
    let mut transition = PreparedPairingReadyTransition {
        account_id,
        account_evidence,
        bootstrap,
        evidence: evidence_guard,
        requester_transport,
        responder_transport,
        source_transport_binding,
        source_transport_identity,
        catalog_id,
        catalog_identity,
        manifest_id: manifest.manifest_id,
        manifest_identity,
        trusted_manifest,
        peer_identity,
        hub_cards,
        checkpoint: checkpoint_mutation,
        retention,
        ready,
        ready_bytes,
        digest: [0; 32],
        _seal: Seal,
    };
    transition.digest = derive_digest(&transition)?;
    Ok(transition)
}

pub(crate) fn apply_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedPairingReadyTransition,
) -> Result<PairingReadyState, PairingCatchUpStoreError> {
    apply_in_write_inner(write, prepared, false)
}

pub(crate) fn verify_prepared(
    prepared: &PreparedPairingReadyTransition,
) -> Result<(), PairingCatchUpStoreError> {
    ensure_shape(prepared)?;
    crate::manifest::verify_prepared_trusted_manifest_guard(&prepared.trusted_manifest)
        .map_err(|_| PairingCatchUpStoreError::PreparedStateChanged)
}

#[cfg(test)]
#[allow(dead_code)] // Used by pairing-ready atomic-abort integration coverage.
pub(crate) fn apply_with_injected_fault(
    write: &redb::WriteTransaction,
    prepared: &PreparedPairingReadyTransition,
) -> Result<PairingReadyState, PairingCatchUpStoreError> {
    apply_in_write_inner(write, prepared, true)
}

fn apply_in_write_inner(
    write: &redb::WriteTransaction,
    prepared: &PreparedPairingReadyTransition,
    inject_fault: bool,
) -> Result<PairingReadyState, PairingCatchUpStoreError> {
    #[cfg(test)]
    let _activity = crate::peer_governance::begin_prepared_writer_activity();

    ensure_writer_shape(prepared)?;
    check_prepared_account_evidence_in_write(write, &prepared.account_evidence)?;
    let bootstrap = state::check_prepared_in_write(write, &prepared.bootstrap)?;
    check_exact_guard(
        write,
        schema::PAIRING_CATCH_UP,
        prepared.account_id.as_bytes(),
        Some(prepared.evidence),
        MAX_EVIDENCE_GUARD_BYTES,
    )?;
    crate::manifest::check_prepared_trusted_manifest_guard_in_write(
        write,
        &prepared.trusted_manifest,
    )
    .map_err(|_| PairingCatchUpStoreError::PreparedStateChanged)?;
    enforce_commit_token(write, &prepared.requester_transport)?;
    enforce_commit_token(write, &prepared.responder_transport)?;
    let hub_cards = check_prepared_hub_card_batch_in_write(write, &prepared.hub_cards)?;
    check_raw_mutation(
        write,
        schema::ACCOUNT_VIEW_CHECKPOINTS,
        &prepared.checkpoint,
    )?;
    check_raw_mutation(write, schema::ACTIVITY_RETENTION_READY, &prepared.retention)?;

    let authority = validate_complete_governance(
        prepared.account_id,
        &crate::governance::snapshot_in_write(write, prepared.account_id)?.operations,
    )?
    .authority_snapshot()?;
    apply_checked_hub_card_batch_in_write(hub_cards)?;
    install_pairing_source_update_in_write(write, &authority, &prepared.source_transport_binding)?;
    state::apply_checked_in_write(bootstrap)?;
    apply_raw_mutation(
        write,
        schema::ACCOUNT_VIEW_CHECKPOINTS,
        &prepared.checkpoint,
    )?;
    apply_raw_mutation(write, schema::ACTIVITY_RETENTION_READY, &prepared.retention)?;
    if inject_fault {
        return Err(PairingCatchUpStoreError::InjectedWriteFault);
    }
    Ok(prepared.ready)
}

fn prepare_hub_card_batch(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    checkpoint: &AccountViewCheckpoint,
    prepared: &PreparedEvidence,
) -> Result<PreparedHubCardBatch, PairingCatchUpStoreError> {
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
        .map(|contact| contact.peer_account)
        .collect::<std::collections::BTreeSet<_>>();
    let summaries = prepared.catalog.peer_governance_summaries.as_slice();
    let mut authorities = Vec::<(
        ValidatedManifest,
        CryptographicallyVerifiedHubCard,
        Vec<hub_core::governance::RootGovernanceEnvelope>,
    )>::with_capacity(prepared.hub_cards.len());
    for card in &prepared.hub_cards {
        let peer_account = card.unsigned.account_id;
        if !accepted.contains(&peer_account) {
            return Err(PairingCatchUpStoreError::CheckpointMismatch);
        }
        let summary = summaries
            .binary_search_by_key(&peer_account, |summary| summary.peer_account)
            .ok()
            .map(|index| &summaries[index])
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        let snapshot = pair_snapshot_in_read(read, account_id, peer_account)?
            .filter(|snapshot| !snapshot.frontier.refresh_required)
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        validate_peer_governance_target(summary, &snapshot.operations)?;
        let complete = validate_complete_governance(peer_account, &snapshot.operations)?;
        let manifest = complete.authority_snapshot()?.manifest().clone();
        if summary.target_manifest_id != Some(manifest.manifest_id)
            || card.unsigned.manifest_id != manifest.manifest_id
        {
            return Err(PairingCatchUpStoreError::AuthorityMismatch);
        }
        let verified = hub_crypto::verify_hub_card(card, &manifest)?;
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, &snapshot.operations)
            .map_err(|_| PairingCatchUpStoreError::AuthorityMismatch)?;
        let validated = catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(PairingCatchUpStoreError::AuthorityMismatch)?;
        authorities.push((validated, verified, snapshot.operations));
    }
    let inputs = authorities
        .iter()
        .map(
            |(validated_manifest, verified_card, governance)| PairingContactBatchInput {
                validated_manifest,
                verified_card,
                governance,
            },
        )
        .collect::<Vec<_>>();
    Ok(prepare_pairing_contacts_batch_in_read(
        read, account_id, &inputs,
    )?)
}

fn validate_peer_governance_targets_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    summaries: &[hub_core::device_catalog::PeerGovernanceSummary],
) -> Result<(), PairingCatchUpStoreError> {
    for summary in summaries {
        let snapshot = pair_snapshot_in_read(read, local_account, summary.peer_account)?
            .filter(|snapshot| !snapshot.frontier.refresh_required)
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        validate_peer_governance_target(summary, &snapshot.operations)?;
    }
    Ok(())
}

fn ready_bootstrap(
    current: &PairingBootstrapSnapshot,
    ready: PairingReadyState,
) -> Result<PairingBootstrapSnapshot, PairingCatchUpStoreError> {
    match current.stage {
        PairingBootstrapStage::CatchingUp | PairingBootstrapStage::HistoryUnavailable => {
            Ok(PairingBootstrapSnapshot {
                stage: PairingBootstrapStage::Ready,
                ready: Some(ready),
                bundle: current.bundle.clone(),
            })
        }
        PairingBootstrapStage::Ready if current.ready == Some(ready) => Ok(current.clone()),
        PairingBootstrapStage::Ready => Err(PairingCatchUpStoreError::Bootstrap(
            crate::PairingBootstrapStoreError::ReadyConflict,
        )),
    }
}

fn read_evidence_and_guard(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<(super::PairingCatchUpEvidence, RawValueGuard), PairingCatchUpStoreError> {
    let table = read
        .open_table(schema::PAIRING_CATCH_UP)
        .map_err(StoreError::from)?;
    let value = table
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(PairingCatchUpStoreError::EvidenceMissing)?;
    if value.value().len() > MAX_EVIDENCE_GUARD_BYTES {
        return Err(PairingCatchUpStoreError::QuotaExceeded);
    }
    let guard = raw_guard(value.value());
    let evidence = decode_value(value.value())?;
    Ok((evidence, guard))
}

fn prepare_raw_mutation(
    read: &redb::ReadTransaction,
    definition: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    key: Vec<u8>,
    proposed: Option<Vec<u8>>,
    maximum_bytes: usize,
) -> Result<RawMutation, PairingCatchUpStoreError> {
    if proposed
        .as_ref()
        .is_some_and(|value| value.len() > maximum_bytes)
    {
        return Err(PairingCatchUpStoreError::CheckpointMismatch);
    }
    let table = read.open_table(definition).map_err(StoreError::from)?;
    let expected = table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            if value.value().len() > maximum_bytes {
                return Err(PairingCatchUpStoreError::CheckpointMismatch);
            }
            Ok(value.value().to_vec())
        })
        .transpose()?;
    Ok(RawMutation {
        key,
        expected,
        proposed,
        maximum_bytes,
    })
}

fn check_raw_mutation(
    write: &redb::WriteTransaction,
    definition: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    mutation: &RawMutation,
) -> Result<(), PairingCatchUpStoreError> {
    if mutation
        .proposed
        .as_ref()
        .is_some_and(|value| value.len() > mutation.maximum_bytes)
    {
        return Err(PairingCatchUpStoreError::CheckpointMismatch);
    }
    let table = write.open_table(definition).map_err(StoreError::from)?;
    let current = table
        .get(mutation.key.as_slice())
        .map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    let matches = match (current.as_ref(), mutation.expected.as_deref()) {
        (None, None) => true,
        (Some(current), Some(expected)) => {
            current.value().len() <= mutation.maximum_bytes && current.value() == expected
        }
        _ => false,
    };
    if !matches {
        return Err(PairingCatchUpStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn check_exact_guard(
    write: &redb::WriteTransaction,
    definition: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    key: &[u8],
    expected: Option<RawValueGuard>,
    maximum_bytes: usize,
) -> Result<(), PairingCatchUpStoreError> {
    let table = write.open_table(definition).map_err(StoreError::from)?;
    let current = table.get(key).map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    let matches = match (current.as_ref(), expected) {
        (None, None) => true,
        (Some(current), Some(expected)) => {
            current.value().len() <= maximum_bytes && raw_guard(current.value()) == expected
        }
        _ => false,
    };
    if !matches {
        return Err(PairingCatchUpStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn apply_raw_mutation(
    write: &redb::WriteTransaction,
    definition: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    mutation: &RawMutation,
) -> Result<(), PairingCatchUpStoreError> {
    let mut table = write.open_table(definition).map_err(StoreError::from)?;
    match mutation.proposed.as_deref() {
        Some(value) => {
            table
                .insert(mutation.key.as_slice(), value)
                .map_err(StoreError::from)?;
        }
        None => {
            table
                .remove(mutation.key.as_slice())
                .map_err(StoreError::from)?;
        }
    }
    Ok(())
}

fn ensure_shape(prepared: &PreparedPairingReadyTransition) -> Result<(), PairingCatchUpStoreError> {
    if prepared.digest != derive_digest(prepared)?
        || prepared.account_evidence.account_id() != prepared.account_id
        || prepared.ready.catalog_id != prepared.catalog_id
        || prepared.ready.ready_manifest_id != prepared.manifest_id
        || prepared.trusted_manifest.manifest_id() != prepared.manifest_id
        || prepared.bootstrap.proposed_row() != Some(prepared.ready_bytes.as_slice())
        || serialized_digest(&prepared.source_transport_binding)?
            != prepared.source_transport_identity
        || prepared.checkpoint.key.as_slice() != prepared.account_id.as_bytes().as_slice()
        || prepared.retention.key.as_slice() != prepared.account_id.as_bytes().as_slice()
    {
        return Err(PairingCatchUpStoreError::Corrupt(
            "prepared pairing-ready transition is invalid",
        ));
    }
    Ok(())
}

fn ensure_writer_shape(
    prepared: &PreparedPairingReadyTransition,
) -> Result<(), PairingCatchUpStoreError> {
    if prepared.account_evidence.account_id() != prepared.account_id
        || prepared.ready.catalog_id != prepared.catalog_id
        || prepared.ready.ready_manifest_id != prepared.manifest_id
        || prepared.trusted_manifest.manifest_id() != prepared.manifest_id
        || prepared.bootstrap.proposed_row() != Some(prepared.ready_bytes.as_slice())
        || serialized_digest(&prepared.source_transport_binding)?
            != prepared.source_transport_identity
        || prepared.checkpoint.key.as_slice() != prepared.account_id.as_bytes().as_slice()
        || prepared.retention.key.as_slice() != prepared.account_id.as_bytes().as_slice()
    {
        return Err(PairingCatchUpStoreError::Corrupt(
            "prepared pairing-ready transition is invalid",
        ));
    }
    Ok(())
}

fn derive_digest(
    prepared: &PreparedPairingReadyTransition,
) -> Result<[u8; 32], PairingCatchUpStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_DIGEST_DOMAIN);
    hasher.update(prepared.account_id.as_bytes());
    hasher.update(&prepared.account_evidence.digest());
    hasher.update(&prepared.bootstrap.digest());
    hash_raw_guard(&mut hasher, prepared.evidence);
    hasher.update(&prepared.requester_transport.digest());
    hasher.update(&prepared.responder_transport.digest());
    hasher.update(&prepared.source_transport_identity);
    hasher.update(prepared.catalog_id.as_bytes());
    hasher.update(&prepared.catalog_identity);
    hasher.update(prepared.manifest_id.as_bytes());
    hasher.update(&prepared.manifest_identity);
    hasher.update(&prepared.trusted_manifest.digest());
    hasher.update(&prepared.peer_identity);
    hasher.update(&prepared.hub_cards.digest());
    hash_mutation(&mut hasher, &prepared.checkpoint);
    hash_mutation(&mut hasher, &prepared.retention);
    hash_ready(&mut hasher, prepared.ready);
    hash_bytes(&mut hasher, &prepared.ready_bytes);
    Ok(*hasher.finalize().as_bytes())
}

fn serialized_digest<T: serde::Serialize>(value: &T) -> Result<[u8; 32], PairingCatchUpStoreError> {
    let encoded =
        postcard::to_allocvec(value).map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?;
    Ok(*blake3::hash(&encoded).as_bytes())
}

fn hash_mutation(hasher: &mut blake3::Hasher, mutation: &RawMutation) {
    hash_bytes(hasher, &mutation.key);
    match mutation.expected.as_deref() {
        Some(expected) => {
            hasher.update(&[1]);
            hash_bytes(hasher, expected);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    match mutation.proposed.as_deref() {
        Some(proposed) => {
            hasher.update(&[1]);
            hash_bytes(hasher, proposed);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&(mutation.maximum_bytes as u64).to_be_bytes());
}

fn hash_ready(hasher: &mut blake3::Hasher, ready: PairingReadyState) {
    hasher.update(ready.catalog_id.as_bytes());
    hasher.update(ready.ready_manifest_id.as_bytes());
    match ready.writer_authority {
        crate::PairingWriterAuthority::Enabled(manifest_id) => {
            hasher.update(&[1]);
            hasher.update(manifest_id.as_bytes());
        }
        crate::PairingWriterAuthority::Disabled => {
            hasher.update(&[0]);
        }
    }
    hasher.update(ready.checkpoint_id.as_bytes());
    hasher.update(ready.writer_device_id.as_bytes());
    hasher.update(&ready.writer_device_generation.to_be_bytes());
    hasher.update(ready.responder_device_id.as_bytes());
    hasher.update(&ready.responder_device_generation.to_be_bytes());
}

fn raw_guard(value: &[u8]) -> RawValueGuard {
    RawValueGuard {
        bytes: value.len() as u64,
        digest: *blake3::hash(value).as_bytes(),
    }
}

fn hash_raw_guard(hasher: &mut blake3::Hasher, guard: RawValueGuard) {
    hasher.update(&guard.bytes.to_be_bytes());
    hasher.update(&guard.digest);
}

fn hash_bytes(hasher: &mut blake3::Hasher, value: &[u8]) {
    hasher.update(&(value.len() as u64).to_be_bytes());
    hasher.update(blake3::hash(value).as_bytes());
}

#[cfg(test)]
mod tests {
    use redb::ReadableDatabase;

    use super::*;
    use crate::Store;

    #[test]
    fn same_length_checkpoint_race_loses_exact_guard() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let account_id = AccountId::from_bytes([211; 32]);
        let read = store.database().begin_read().expect("read");
        let prepared = prepare_raw_mutation(
            &read,
            schema::ACCOUNT_VIEW_CHECKPOINTS,
            account_id.as_bytes().to_vec(),
            Some(b"next".to_vec()),
            MAX_CHECKPOINT_BYTES,
        )
        .expect("prepare");
        drop(read);

        let write = store.database().begin_write().expect("race write");
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .expect("table")
            .insert(account_id.as_bytes().as_slice(), b"race".as_slice())
            .expect("insert");
        write.commit().expect("commit race");

        let write = store.database().begin_write().expect("write");
        assert!(matches!(
            check_raw_mutation(&write, schema::ACCOUNT_VIEW_CHECKPOINTS, &prepared),
            Err(PairingCatchUpStoreError::PreparedStateChanged)
        ));
    }

    #[test]
    fn raw_mutation_exact_replay_is_idempotent() {
        let temp = tempfile::tempdir().expect("tempdir");
        let account_id = AccountId::from_bytes([212; 32]);
        let store = Store::open(Some(temp.path())).expect("store");
        let read = store.database().begin_read().expect("read");
        let prepared = prepare_raw_mutation(
            &read,
            schema::ACTIVITY_RETENTION_READY,
            account_id.as_bytes().to_vec(),
            Some(b"ready".to_vec()),
            MAX_RETENTION_BYTES,
        )
        .expect("prepare");
        drop(read);
        let write = store.database().begin_write().expect("write");
        check_raw_mutation(&write, schema::ACTIVITY_RETENTION_READY, &prepared).expect("check");
        apply_raw_mutation(&write, schema::ACTIVITY_RETENTION_READY, &prepared).expect("apply");
        write.commit().expect("commit");

        let read = store.database().begin_read().expect("read replay");
        let prepared = prepare_raw_mutation(
            &read,
            schema::ACTIVITY_RETENTION_READY,
            account_id.as_bytes().to_vec(),
            Some(b"ready".to_vec()),
            MAX_RETENTION_BYTES,
        )
        .expect("prepare replay");
        drop(read);
        let write = store.database().begin_write().expect("write replay");
        check_raw_mutation(&write, schema::ACTIVITY_RETENTION_READY, &prepared)
            .expect("check replay");
        apply_raw_mutation(&write, schema::ACTIVITY_RETENTION_READY, &prepared)
            .expect("apply replay");
        write.commit().expect("commit replay");
    }
}

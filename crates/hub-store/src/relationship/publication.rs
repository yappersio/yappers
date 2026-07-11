use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{decode_canonical_body, decode_canonical_body_v2, encode_canonical_body},
    friend_v2::{FriendDecisionPayloadV2, FriendRequestPayloadV2},
    ids::{AccountId, DocumentId, RelationshipEventId},
    relationship::SignedRelationshipEventV1,
    relationship_publication::{
        RelationshipEventPublicationV1, RelationshipPublicationStateV1, RelationshipPublicationV1,
        RelationshipStagingV1, derive_relationship_proof_hash,
    },
    wire::{PacketKindV1, PayloadClassV1, RelationshipEventKindV1, WireVersionV1},
};
use hub_crypto::{
    VerifiedPacketV1, VerifiedReceiptV1, verify_governance_operation_crypto, verify_hub_card,
};
use hub_viewbase::{
    RelationshipLaneReduction, RelationshipLaneSelector, validate_complete_governance,
};
use redb::{ReadableTable, ReadableTableMetadata, WriteTransaction};

use crate::{
    InboxReceiveContext, InboxReceiveOutcome, InboxRepository, InboxStoreError, StoreError,
    documents::account_v1_document_count, schema,
};

use super::{
    RelationshipRepository, RelationshipStoreError, keys, quarantine,
    repository::{
        MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS, apply_usage_delta, persist_usage,
        read_account_usage, read_directory_usage,
    },
    reservation::{self, RelationshipPeerReservationV1},
};

pub const MAX_ACTIVE_PUBLICATIONS_PER_ACCOUNT: u32 = 128;
pub const MAX_ACTIVE_PUBLICATIONS_PER_DIRECTORY: u32 = 512;
pub const MAX_ACTIVE_PUBLICATION_BYTES_PER_ACCOUNT: u64 = 16 * 1024 * 1024;
pub const MAX_ACTIVE_PUBLICATION_BYTES_PER_DIRECTORY: u64 = 64 * 1024 * 1024;
pub const MAX_STAGING_ROWS_PER_ACCOUNT: u32 = 128;
pub const MAX_STAGING_ROWS_PER_DIRECTORY: u32 = 512;
pub const MAX_STAGING_BYTES_PER_ACCOUNT: u64 = 64 * 1024 * 1024;
pub const MAX_STAGING_BYTES_PER_DIRECTORY: u64 = 64 * 1024 * 1024;
pub const MAX_EVENT_PUBLICATION_BYTES_PER_ACCOUNT: u64 = 256 * 1024 * 1024;
pub const MAX_EVENT_PUBLICATION_BYTES_PER_DIRECTORY: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RelationshipStagingDisposition {
    Staged,
    Muted,
    Held,
}

impl RelationshipRepository<'_> {
    /// Durably admits a verified relationship packet, its receipt, and its
    /// non-authoritative staging evidence in one transaction.
    ///
    /// The lane reduction is the opaque viewbase proof that signatures,
    /// manifests, governance, freeze openings, and strict-freeze policy passed.
    /// No relationship event or document authority is written by this call.
    pub fn receive_staged_relationship<F>(
        &self,
        verified_packet: &VerifiedPacketV1,
        plaintext: &[u8],
        staging: &RelationshipStagingV1,
        verified_lane: &RelationshipLaneReduction,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceiptV1, InboxStoreError>,
    {
        let inbox = InboxRepository::new(self.store);
        if inbox
            .lookup_receipt(verified_packet.envelope().packet_id)?
            .is_some()
        {
            return inbox.receive(verified_packet, |_| {
                Err(InboxStoreError::Corrupt(
                    "persisted relationship receipt replay requested a new receipt",
                ))
            });
        }
        validate_admission(verified_packet, plaintext, staging, verified_lane)?;
        inbox.receive_with_hook(verified_packet, build_receipt, |write| {
            stage_in_write(write, staging)
                .map(|_| ())
                .map_err(Into::into)
        })
    }
}

fn validate_admission(
    verified_packet: &VerifiedPacketV1,
    plaintext: &[u8],
    staging: &RelationshipStagingV1,
    verified_lane: &RelationshipLaneReduction,
) -> Result<(), RelationshipStoreError> {
    let envelope = verified_packet.envelope();
    if !verified_packet.matches_plaintext(plaintext)
        || encode_canonical_body(staging).is_err()
        || staging.local_account != verified_packet.receiver_account()
        || staging.local_account != envelope.to_account
        || staging.packet_id != envelope.packet_id
        || staging.delivery_id != envelope.delivery_id
        || staging.delivery_revision != envelope.delivery_revision
        || envelope.schema_version != 2
        || envelope.payload_class != PayloadClassV1::INLINE
        || (envelope.kind != PacketKindV1::FRIEND_REQUEST
            && envelope.kind != PacketKindV1::FRIEND_DECISION)
        || (envelope.kind == PacketKindV1::FRIEND_REQUEST
            && envelope.content_type.as_str() != "application/vnd.hub.friend-request.v2")
        || (envelope.kind == PacketKindV1::FRIEND_DECISION
            && envelope.content_type.as_str() != "application/vnd.hub.friend-decision.v2")
    {
        return Err(RelationshipStoreError::StagingPacketMismatch);
    }

    let (payload_proof, return_hub_card) = if envelope.kind == PacketKindV1::FRIEND_REQUEST {
        let payload = decode_canonical_body_v2::<FriendRequestPayloadV2>(plaintext)
            .map_err(|_| RelationshipStoreError::StagingPacketMismatch)?;
        payload
            .validate_for_accounts(envelope.from_account, envelope.to_account)
            .map_err(|_| RelationshipStoreError::StagingPacketMismatch)?;
        (payload.proof, payload.return_hub_card)
    } else {
        let payload = decode_canonical_body_v2::<FriendDecisionPayloadV2>(plaintext)
            .map_err(|_| RelationshipStoreError::StagingPacketMismatch)?;
        payload
            .validate_for_accounts(envelope.from_account, envelope.to_account)
            .map_err(|_| RelationshipStoreError::StagingPacketMismatch)?;
        (payload.proof, payload.return_hub_card)
    };
    if payload_proof != staging.proof {
        return Err(RelationshipStoreError::StagingPacketMismatch);
    }

    let (proof_events, active_transport) = if let Some(active) = staging.proof.active.as_ref() {
        if !verified_lane.effective_freezes().is_empty()
            || !verified_lane.verified_freeze_openings().is_empty()
        {
            return Err(RelationshipStoreError::InvalidStagingAuthority);
        }
        (active.events.as_slice(), true)
    } else if let Some(frozen) = staging.proof.frozen.as_ref() {
        let expected = verified_lane
            .effective_freezes()
            .iter()
            .map(|freeze| freeze.governance_op_id)
            .collect::<Vec<_>>();
        let actual = frozen
            .freeze_openings
            .as_slice()
            .iter()
            .map(|opening| opening.revoke_governance_op_id)
            .collect::<Vec<_>>();
        if actual != expected {
            return Err(RelationshipStoreError::InvalidStagingAuthority);
        }
        if frozen.freeze_openings.as_slice() != verified_lane.verified_freeze_openings() {
            return Err(RelationshipStoreError::InvalidStagingAuthority);
        }
        (frozen.events.as_slice(), false)
    } else {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    };

    let target = proof_events
        .iter()
        .find(|event| event.unsigned.event_id == staging.target_event_id)
        .ok_or(RelationshipStoreError::InvalidStagingAuthority)?;
    let body = &target.unsigned.id_body;
    let event_kind_matches_packet = if envelope.kind == PacketKindV1::FRIEND_REQUEST {
        body.event_kind == RelationshipEventKindV1::CONTACT_REQUESTED
    } else {
        body.event_kind == RelationshipEventKindV1::CONTACT_ACCEPTED
            || body.event_kind == RelationshipEventKindV1::REQUEST_WITHDRAWN
            || body.event_kind == RelationshipEventKindV1::CONTACT_REMOVED
    };
    let selector = RelationshipLaneSelector {
        event_account: body.account_id,
        peer_account: body.peer_account,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
    };
    if selector != verified_lane.selector()
        || !event_kind_matches_packet
        || body.account_id != envelope.from_account
        || body.peer_account != envelope.to_account
        || staging.relationship_descriptor.peer_account != envelope.from_account
        || (active_transport
            && (body.author_device_id != envelope.from_device
                || body.author_device_generation != envelope.from_device_generation))
        || !verified_lane.accepted().iter().any(|event| event == target)
        || event_map(proof_events) != event_map(verified_lane.verified_events())
    {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    let current_manifest = validate_staged_governance(staging, verified_lane, body.account_id)?;
    if current_manifest.manifest_id != envelope.sender_manifest_id {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    let sender = current_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(RelationshipStoreError::InvalidStagingAuthority)?;
    if sender.signing_public_key != return_hub_card.unsigned.signer_public_key
        || return_hub_card.unsigned.signer_device_id != envelope.from_device
        || return_hub_card.unsigned.signer_device_generation != envelope.from_device_generation
        || return_hub_card.unsigned.manifest_id != current_manifest.manifest_id
    {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    verify_hub_card(&return_hub_card, &current_manifest)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    Ok(())
}

fn validate_staged_governance(
    staging: &RelationshipStagingV1,
    verified_lane: &RelationshipLaneReduction,
    event_account: AccountId,
) -> Result<hub_core::manifest::DeviceManifestV1, RelationshipStoreError> {
    let mut by_account = BTreeMap::new();
    for envelope in staging.governance.as_slice() {
        let account_id = envelope.unsigned.id_body.account_id;
        verify_governance_operation_crypto(account_id, envelope)
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
        by_account
            .entry(account_id)
            .or_insert_with(Vec::new)
            .push(envelope.clone());
    }
    let event_governance = by_account
        .remove(&event_account)
        .ok_or(RelationshipStoreError::InvalidStagingAuthority)?;
    let complete = validate_complete_governance(event_account, &event_governance)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    if complete.reduction().governance_heads != verified_lane.governance_heads() {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    for (account_id, operations) in by_account {
        validate_complete_governance(account_id, &operations)
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    }
    complete
        .reduction()
        .manifest
        .clone()
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)
}

fn event_map(
    events: &[SignedRelationshipEventV1],
) -> BTreeMap<RelationshipEventId, &SignedRelationshipEventV1> {
    events
        .iter()
        .map(|event| (event.unsigned.event_id, event))
        .collect()
}

fn stage_in_write(
    write: &WriteTransaction,
    staging: &RelationshipStagingV1,
) -> Result<RelationshipStagingDisposition, RelationshipStoreError> {
    let staging_bytes = encode_canonical_body(staging)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let document_id =
        hub_core::document_v2::derive_relationship_document_id(&staging.relationship_descriptor)
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let proof_hash = derive_relationship_proof_hash(&staging.proof)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let marker = RelationshipPublicationV1 {
        version: WireVersionV1::new(),
        local_account: staging.local_account,
        packet_id: staging.packet_id,
        delivery_id: staging.delivery_id,
        delivery_revision: staging.delivery_revision,
        target_event_id: staging.target_event_id,
        document_id,
        proof_hash,
        state: RelationshipPublicationStateV1::STAGED,
        published_document_revision: 0,
    };
    let marker_bytes = encode_canonical_body(&marker)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let packet_key = keys::publication_key(staging.local_account, staging.packet_id);

    reject_existing_packet_rows(write, packet_key.as_slice(), &marker, staging)?;

    let reservation_key = keys::reservation_key(staging.local_account, document_id);
    let mut account_usage = read_account_usage(write, staging.local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    let (mut reservation, created_peer_reservation) = {
        let table = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
            .map_err(StoreError::from)?;
        match table
            .get(reservation_key.as_slice())
            .map_err(StoreError::from)?
        {
            Some(value) => {
                let value = reservation::decode(value.value())?;
                if value.local_account != staging.local_account
                    || value.document_id != document_id
                    || value.descriptor != staging.relationship_descriptor
                {
                    return Err(RelationshipStoreError::PublicationConflict);
                }
                (value, false)
            }
            None => (
                RelationshipPeerReservationV1::reserved(
                    staging.local_account,
                    document_id,
                    staging.relationship_descriptor.clone(),
                ),
                true,
            ),
        }
    };
    if created_peer_reservation {
        let documents = write
            .open_table(schema::DOCUMENTS_V2)
            .map_err(StoreError::from)?;
        if account_v1_document_count(staging.local_account, &documents)?
            > MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS
        {
            return Ok(RelationshipStagingDisposition::Muted);
        }
    }

    if let Err(error) = apply_usage_delta(
        &mut account_usage,
        &mut directory_usage,
        0,
        0,
        created_peer_reservation,
    ) {
        if created_peer_reservation && matches!(error, RelationshipStoreError::PeerQuotaExceeded) {
            return Ok(RelationshipStagingDisposition::Muted);
        }
        return Err(error);
    }
    if let Err(error) = add_publication_usage(
        &mut account_usage,
        &mut directory_usage,
        marker_bytes.len(),
        Some(staging_bytes.len()),
    ) {
        if matches!(
            error,
            RelationshipStoreError::PublicationQuotaExceeded
                | RelationshipStoreError::StagingQuotaExceeded
        ) {
            return capacity_disposition(
                write,
                reservation,
                created_peer_reservation,
                staging.local_account,
            );
        }
        return Err(error);
    }

    let event_key = keys::event_key(staging.local_account, staging.target_event_id);
    let event_publication = RelationshipEventPublicationV1 {
        version: WireVersionV1::new(),
        local_account: staging.local_account,
        target_event_id: staging.target_event_id,
        first_packet_id: staging.packet_id,
    };
    let event_bytes = encode_canonical_body(&event_publication)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let created_event_publication = {
        let table = write
            .open_table(schema::RELATIONSHIP_EVENT_PUBLICATION)
            .map_err(StoreError::from)?;
        match table.get(event_key.as_slice()).map_err(StoreError::from)? {
            Some(value) => {
                decode_event_publication(
                    event_key.as_slice(),
                    value.value(),
                    staging.local_account,
                    staging.target_event_id,
                )?;
                false
            }
            None => true,
        }
    };
    if created_event_publication
        && let Err(error) =
            add_event_publication_usage(&mut account_usage, &mut directory_usage, event_bytes.len())
    {
        if matches!(error, RelationshipStoreError::EventPublicationQuotaExceeded) {
            return capacity_disposition(
                write,
                reservation,
                created_peer_reservation,
                staging.local_account,
            );
        }
        return Err(error);
    }

    quarantine::ensure_empty_frontier(write, staging.local_account)?;
    let frontier = quarantine::validate_frontier_in_write(write, staging.local_account)?;
    reservation.increment_publication_gate()?;
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .map_err(StoreError::from)?
        .insert(
            reservation_key.as_slice(),
            reservation::encode(&reservation)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::RELATIONSHIP_PUBLICATION)
        .map_err(StoreError::from)?
        .insert(packet_key.as_slice(), marker_bytes.as_slice())
        .map_err(StoreError::from)?;
    write
        .open_table(schema::RELATIONSHIP_STAGING)
        .map_err(StoreError::from)?
        .insert(packet_key.as_slice(), staging_bytes.as_slice())
        .map_err(StoreError::from)?;
    if created_event_publication {
        write
            .open_table(schema::RELATIONSHIP_EVENT_PUBLICATION)
            .map_err(StoreError::from)?
            .insert(event_key.as_slice(), event_bytes.as_slice())
            .map_err(StoreError::from)?;
    }
    quarantine::advance_frontier(write, frontier)?;
    persist_usage(write, &account_usage, &directory_usage)?;
    Ok(RelationshipStagingDisposition::Staged)
}

fn capacity_disposition(
    write: &WriteTransaction,
    mut reservation: RelationshipPeerReservationV1,
    created_peer_reservation: bool,
    local_account: AccountId,
) -> Result<RelationshipStagingDisposition, RelationshipStoreError> {
    if created_peer_reservation {
        return Ok(RelationshipStagingDisposition::Muted);
    }
    if !reservation.install_relationship_capacity_hold()? {
        return Ok(RelationshipStagingDisposition::Held);
    }
    let frontier = quarantine::validate_frontier_in_write(write, local_account)?;
    let key = keys::reservation_key(local_account, reservation.document_id);
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .map_err(StoreError::from)?
        .insert(
            key.as_slice(),
            reservation::encode(&reservation)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    quarantine::advance_frontier(write, frontier)?;
    Ok(RelationshipStagingDisposition::Held)
}

fn reject_existing_packet_rows(
    write: &WriteTransaction,
    key: &[u8],
    marker: &RelationshipPublicationV1,
    staging: &RelationshipStagingV1,
) -> Result<(), RelationshipStoreError> {
    let markers = write
        .open_table(schema::RELATIONSHIP_PUBLICATION)
        .map_err(StoreError::from)?;
    let stages = write
        .open_table(schema::RELATIONSHIP_STAGING)
        .map_err(StoreError::from)?;
    let existing_marker = markers
        .get(key)
        .map_err(StoreError::from)?
        .map(|value| decode_canonical_body::<RelationshipPublicationV1>(value.value()))
        .transpose()
        .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
    let existing_staging = stages
        .get(key)
        .map_err(StoreError::from)?
        .map(|value| decode_canonical_body::<RelationshipStagingV1>(value.value()))
        .transpose()
        .map_err(|_| RelationshipStoreError::Corrupt("relationship staging is invalid"))?;
    if existing_marker.is_none() && existing_staging.is_none() {
        return Ok(());
    }
    if existing_marker.as_ref() == Some(marker) && existing_staging.as_ref() == Some(staging) {
        return Err(RelationshipStoreError::PublicationConflict);
    }
    Err(RelationshipStoreError::PublicationConflict)
}

fn decode_event_publication(
    key: &[u8],
    bytes: &[u8],
    local_account: AccountId,
    target_event_id: RelationshipEventId,
) -> Result<RelationshipEventPublicationV1, RelationshipStoreError> {
    let value = decode_canonical_body::<RelationshipEventPublicationV1>(bytes).map_err(|_| {
        RelationshipStoreError::Corrupt("relationship event publication is invalid")
    })?;
    if key != keys::event_key(local_account, target_event_id)
        || value.local_account != local_account
        || value.target_event_id != target_event_id
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship event publication key mismatches value",
        ));
    }
    Ok(value)
}

fn add_publication_usage(
    account: &mut crate::v12_usage::RelationshipUsageV1,
    directory: &mut crate::v12_usage::RelationshipDirectoryUsageV1,
    marker_bytes: usize,
    staging_bytes: Option<usize>,
) -> Result<(), RelationshipStoreError> {
    let marker_bytes = u64::try_from(marker_bytes)
        .map_err(|_| RelationshipStoreError::PublicationQuotaExceeded)?;
    account.active_publication_count = account
        .active_publication_count
        .checked_add(1)
        .filter(|count| *count <= MAX_ACTIVE_PUBLICATIONS_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    directory.active_publication_count = directory
        .active_publication_count
        .checked_add(1)
        .filter(|count| *count <= MAX_ACTIVE_PUBLICATIONS_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    account.active_publication_bytes = account
        .active_publication_bytes
        .checked_add(marker_bytes)
        .filter(|bytes| *bytes <= MAX_ACTIVE_PUBLICATION_BYTES_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    directory.active_publication_bytes = directory
        .active_publication_bytes
        .checked_add(marker_bytes)
        .filter(|bytes| *bytes <= MAX_ACTIVE_PUBLICATION_BYTES_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    if let Some(staging_bytes) = staging_bytes {
        let staging_bytes = u64::try_from(staging_bytes)
            .map_err(|_| RelationshipStoreError::StagingQuotaExceeded)?;
        account.staging_count = account
            .staging_count
            .checked_add(1)
            .filter(|count| *count <= MAX_STAGING_ROWS_PER_ACCOUNT)
            .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
        directory.staging_count = directory
            .staging_count
            .checked_add(1)
            .filter(|count| *count <= MAX_STAGING_ROWS_PER_DIRECTORY)
            .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
        account.staging_bytes = account
            .staging_bytes
            .checked_add(staging_bytes)
            .filter(|bytes| *bytes <= MAX_STAGING_BYTES_PER_ACCOUNT)
            .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
        directory.staging_bytes = directory
            .staging_bytes
            .checked_add(staging_bytes)
            .filter(|bytes| *bytes <= MAX_STAGING_BYTES_PER_DIRECTORY)
            .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
    }
    Ok(())
}

fn add_event_publication_usage(
    account: &mut crate::v12_usage::RelationshipUsageV1,
    directory: &mut crate::v12_usage::RelationshipDirectoryUsageV1,
    bytes: usize,
) -> Result<(), RelationshipStoreError> {
    let bytes =
        u64::try_from(bytes).map_err(|_| RelationshipStoreError::EventPublicationQuotaExceeded)?;
    account.event_publication_count = account
        .event_publication_count
        .checked_add(1)
        .filter(|count| *count <= super::repository::MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::EventPublicationQuotaExceeded)?;
    directory.event_publication_count = directory
        .event_publication_count
        .checked_add(1)
        .filter(|count| *count <= super::repository::MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::EventPublicationQuotaExceeded)?;
    account.event_publication_bytes = account
        .event_publication_bytes
        .checked_add(bytes)
        .filter(|bytes| *bytes <= MAX_EVENT_PUBLICATION_BYTES_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::EventPublicationQuotaExceeded)?;
    directory.event_publication_bytes = directory
        .event_publication_bytes
        .checked_add(bytes)
        .filter(|bytes| *bytes <= MAX_EVENT_PUBLICATION_BYTES_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::EventPublicationQuotaExceeded)?;
    Ok(())
}

pub(super) fn audit_publications(
    read: &redb::ReadTransaction,
    reservations: &BTreeMap<(AccountId, DocumentId), RelationshipPeerReservationV1>,
    account_usage: &mut BTreeMap<AccountId, crate::v12_usage::RelationshipUsageV1>,
    directory_usage: &mut crate::v12_usage::RelationshipDirectoryUsageV1,
) -> Result<BTreeSet<(AccountId, DocumentId)>, RelationshipStoreError> {
    let marker_table = read
        .open_table(schema::RELATIONSHIP_PUBLICATION)
        .map_err(StoreError::from)?;
    let staging_table = read
        .open_table(schema::RELATIONSHIP_STAGING)
        .map_err(StoreError::from)?;
    let event_table = read
        .open_table(schema::RELATIONSHIP_EVENT_PUBLICATION)
        .map_err(StoreError::from)?;
    if marker_table.len().map_err(StoreError::from)?
        > u64::from(MAX_ACTIVE_PUBLICATIONS_PER_DIRECTORY)
        || staging_table.len().map_err(StoreError::from)?
            > u64::from(MAX_STAGING_ROWS_PER_DIRECTORY)
        || event_table.len().map_err(StoreError::from)?
            > super::repository::MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship publication directory row quota exceeded",
        ));
    }

    let mut stages = BTreeMap::new();
    for entry in staging_table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let decoded_key = keys::decode_publication_key(key.value())?;
        let stage = decode_canonical_body::<RelationshipStagingV1>(value.value())
            .map_err(|_| RelationshipStoreError::Corrupt("relationship staging is invalid"))?;
        if (stage.local_account, stage.packet_id) != decoded_key
            || stages
                .insert(key.value().to_vec(), (stage, value.value().len()))
                .is_some()
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship staging key mismatches value",
            ));
        }
    }

    let mut event_publications = BTreeSet::new();
    for entry in event_table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (local_account, event_id) = keys::decode_event_key(key.value())?;
        let publication =
            decode_event_publication(key.value(), value.value(), local_account, event_id)?;
        crate::inbox::audit_first_packet_receipt(read, publication.first_packet_id, local_account)?;
        if !event_publications.insert((local_account, event_id)) {
            return Err(RelationshipStoreError::Corrupt(
                "duplicate relationship event publication",
            ));
        }
        let usage = account_usage
            .entry(local_account)
            .or_insert_with(|| crate::v12_usage::RelationshipUsageV1::zero(local_account));
        add_event_publication_usage(usage, directory_usage, value.value().len())?;
    }

    let mut documents = BTreeSet::new();
    let mut gate_counts = BTreeMap::<(AccountId, DocumentId), u32>::new();
    for entry in marker_table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (local_account, packet_id) = keys::decode_publication_key(key.value())?;
        let marker =
            decode_canonical_body::<RelationshipPublicationV1>(value.value()).map_err(|_| {
                RelationshipStoreError::Corrupt("relationship publication marker is invalid")
            })?;
        if marker.local_account != local_account || marker.packet_id != packet_id {
            return Err(RelationshipStoreError::Corrupt(
                "relationship publication key mismatches marker",
            ));
        }
        let reservation_key = (local_account, marker.document_id);
        let reservation =
            reservations
                .get(&reservation_key)
                .ok_or(RelationshipStoreError::Corrupt(
                    "relationship publication has no peer reservation",
                ))?;
        crate::inbox::audit_relationship_receipt_reference(
            read,
            marker.packet_id,
            marker.delivery_id,
            marker.delivery_revision,
            reservation.descriptor.peer_account,
            marker.local_account,
        )?;
        documents.insert(reservation_key);
        let count = gate_counts.entry(reservation_key).or_default();
        *count = count
            .checked_add(1)
            .ok_or(RelationshipStoreError::PublicationGateOverflow)?;

        let stage = stages.remove(key.value());
        let staging_bytes = if marker.state == RelationshipPublicationStateV1::STAGED {
            let (stage, bytes) = stage.ok_or(RelationshipStoreError::Corrupt(
                "staged relationship publication has no staging row",
            ))?;
            let document_id = hub_core::document_v2::derive_relationship_document_id(
                &stage.relationship_descriptor,
            )
            .map_err(|_| RelationshipStoreError::Corrupt("staging descriptor is invalid"))?;
            let proof_hash = derive_relationship_proof_hash(&stage.proof)
                .map_err(|_| RelationshipStoreError::Corrupt("staging proof is invalid"))?;
            if stage.local_account != marker.local_account
                || stage.packet_id != marker.packet_id
                || stage.delivery_id != marker.delivery_id
                || stage.delivery_revision != marker.delivery_revision
                || stage.target_event_id != marker.target_event_id
                || document_id != marker.document_id
                || proof_hash != marker.proof_hash
                || !event_publications.contains(&(local_account, marker.target_event_id))
            {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship staging mismatches marker",
                ));
            }
            Some(bytes)
        } else {
            if stage.is_some() {
                return Err(RelationshipStoreError::Corrupt(
                    "published relationship marker retains staging bytes",
                ));
            }
            None
        };
        let usage = account_usage
            .entry(local_account)
            .or_insert_with(|| crate::v12_usage::RelationshipUsageV1::zero(local_account));
        add_publication_usage(usage, directory_usage, value.value().len(), staging_bytes)?;
    }
    if !stages.is_empty() {
        return Err(RelationshipStoreError::Corrupt(
            "relationship staging row has no staged marker",
        ));
    }
    for (key, reservation) in reservations {
        if reservation.publication_gate_count != gate_counts.get(key).copied().unwrap_or(0) {
            return Err(RelationshipStoreError::Corrupt(
                "relationship reservation gate count mismatches active markers",
            ));
        }
    }
    Ok(documents)
}

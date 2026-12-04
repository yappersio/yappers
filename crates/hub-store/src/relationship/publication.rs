use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Bound,
};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    friend::{FRIEND_DECISION_CONTENT_TYPE, FriendDecisionPayload},
    hub_card::HubCard,
    ids::{AccountId, DocumentId, PacketId, RelationshipEventId},
    peer_governance::PeerGovernanceFrontier,
    relationship::SignedRelationshipEvent,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecordKind, RelationshipEventPublication,
        RelationshipPublication, RelationshipPublicationState, RelationshipStaging,
        derive_relationship_proof_hash,
    },
    wire::{PacketKind, PayloadClass, RelationshipEventKind, WireVersion},
};
use hub_crypto::{
    VerifiedPacket, VerifiedReceipt, check_hub_card, verify_governance_operation_crypto,
};
use hub_viewbase::{
    RelationshipDocument, RelationshipDocumentMetrics as ValidatedDocumentMetrics,
    RelationshipLaneReduction, RelationshipLaneSelector, ValidatedGovernanceClosure,
    ValidatedRelationshipDocumentPublication, prepare_relationship_document_publication,
    validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, WriteTransaction};

use crate::{
    HubCardPutOutcome, InboxReceiveContext, InboxReceiveKind, InboxReceiveOutcome, InboxRepository,
    InboxStoreError, PeerGovernanceSnapshot, PreparedHubCardContact,
    RelationshipDocumentDescriptor, RelationshipDocumentSnapshot, Store, StoreError,
    documents::{account_document_count, load_relationship_document_in_read},
    schema,
};

use super::{
    RelationshipRepository, RelationshipStoreError, keys,
    repository::{
        MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS, append_verified_lane_in_write, apply_usage_delta,
        persist_peer_usage, persist_usage, read_account_usage, read_directory_usage,
    },
    request_nodes::document_usage,
    reservation::{self, RelationshipPeerReservation},
};

/// bound: live -- publications in flight; freed when published.
pub const MAX_ACTIVE_PUBLICATIONS_PER_ACCOUNT: u32 = 128;
/// bound: live -- publications in flight; freed when published.
pub const MAX_ACTIVE_PUBLICATIONS_PER_DIRECTORY: u32 = 512;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS: usize = 128;
/// bound: live -- publications in flight; freed when published.
pub const MAX_ACTIVE_PUBLICATION_BYTES_PER_ACCOUNT: u64 = 16 * 1024 * 1024;
/// bound: live -- publications in flight; freed when published.
pub const MAX_ACTIVE_PUBLICATION_BYTES_PER_DIRECTORY: u64 = 64 * 1024 * 1024;
/// bound: live -- publications in flight; freed when published.
pub const MAX_STAGING_ROWS_PER_ACCOUNT: u32 = 128;
/// bound: live -- publications in flight; freed when published.
pub const MAX_STAGING_ROWS_PER_DIRECTORY: u32 = 512;
/// bound: live -- publications in flight; freed when published.
pub const MAX_STAGING_BYTES_PER_ACCOUNT: u64 = 64 * 1024 * 1024;
/// bound: live -- publications in flight; freed when published.
pub const MAX_STAGING_BYTES_PER_DIRECTORY: u64 = 64 * 1024 * 1024;
/// bound: live -- publications in flight; freed when published.
pub const MAX_EVENT_PUBLICATION_BYTES_PER_ACCOUNT: u64 = 256 * 1024 * 1024;
/// bound: live -- publications in flight; freed when published.
pub const MAX_EVENT_PUBLICATION_BYTES_PER_DIRECTORY: u64 = 1024 * 1024 * 1024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_RELATIONSHIP_FREEZE_BYTES_PER_DOCUMENT: u64 = 2 * 1024 * 1024;
/// Saved relationship document bytes of one account: every relationship document it may hold
/// (its rows: friend slots and the stranger window) at the largest document a store saves.
/// Lifetime caps audit 2026-11-29 (L9): derived from the per-document bounds, the total never
/// refuses a document they admit.
///
/// bound: live -- the account's live relationship rows; a retired pair's document is deleted
/// with its last live incarnation (L11), so ended relationships free their share.
pub const MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT: u64 =
    hub_core::limits::MAX_RELATIONSHIP_ROWS as u64 * crate::documents::MAX_DOCUMENT_BYTES as u64;
/// The same derivation for a directory: four accounts' rows, each at the largest saved
/// document.
///
/// bound: live -- the directory's live relationship rows; a retired pair's document is deleted
/// with its last live incarnation (L11).
pub const MAX_RELATIONSHIP_SAVED_BYTES_PER_DIRECTORY: u64 =
    super::repository::MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
        * crate::documents::MAX_DOCUMENT_BYTES as u64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PersistedDocumentMetrics {
    record_count: u64,
    event_count: u64,
    event_bytes: u64,
    freeze_count: u64,
    freeze_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedRelationshipPublication {
    pub marker: RelationshipPublication,
    pub staging: RelationshipStaging,
    pub peer_governance_frontier: Option<PeerGovernanceFrontier>,
    pub document: Option<RelationshipDocumentSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedRelationshipPublication {
    pub marker: RelationshipPublication,
    pub document: RelationshipDocumentSnapshot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedRelationshipRecovery {
    pub marker: RelationshipPublication,
    pub document: RelationshipDocumentSnapshot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipPublicationPageRecord {
    pub packet_id: PacketId,
    pub state: RelationshipPublicationState,
    pub marker: RelationshipPublication,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipPublicationPage {
    pub records: Vec<RelationshipPublicationPageRecord>,
    pub next_cursor: Option<PacketId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthoredRelationshipPublication {
    pub target_event_id: RelationshipEventId,
    pub document: RelationshipDocumentSnapshot,
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipHubCardReceiveError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Inbox(#[from] InboxStoreError),
    #[error(transparent)]
    HubCard(#[from] crate::HubCardStoreError),
    #[error(transparent)]
    Relationship(#[from] RelationshipStoreError),
    #[error("prepared HubCard contact binding mismatch")]
    PreparedHubCardBindingMismatch,
    #[error("prepared HubCard contact authority mismatch")]
    PreparedHubCardAuthorityMismatch,
}

store_error_from_redb!(RelationshipHubCardReceiveError);

/// What staging a received relationship packet did with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipStagingDisposition {
    /// Staged for publication.
    Staged,
    /// Refused: a new relationship would pass the account's relationship cap or a staging
    /// quota (R-SYNC-2). The packet is acknowledged and nothing of its sender is kept.
    Muted,
    /// Held behind a capacity hold of the relationship it belongs to.
    Held,
}

/// What [`RelationshipRepository::receive_staged_relationship_with_prepared_authority_and_hub_card`]
/// wrote.
#[derive(Clone, Debug)]
pub struct RelationshipHubCardReceiveOutcome {
    pub inbox: InboxReceiveOutcome,
    pub hub_card: HubCardPutOutcome,
    /// The new delivery's staging; `None` for a duplicate, which stages nothing.
    pub staging: Option<RelationshipStagingDisposition>,
}

#[derive(Clone, Copy)]
enum StagedPublicationMode<'a> {
    Live,
    Recovery(&'a PeerGovernanceSnapshot),
}

fn publication_account_range(
    local_account: AccountId,
) -> ([u8; keys::EVENT_KEY_BYTES], [u8; keys::EVENT_KEY_BYTES]) {
    (
        keys::publication_key(local_account, PacketId::from_bytes([0; 32])),
        keys::publication_key(local_account, PacketId::from_bytes([u8::MAX; 32])),
    )
}

impl RelationshipRepository<'_> {
    pub fn publish_authored_relationship(
        &self,
        local_account: AccountId,
        target_event_id: RelationshipEventId,
        verified_lane: &RelationshipLaneReduction,
        records: &[RelationshipDocumentRecord],
    ) -> Result<AuthoredRelationshipPublication, RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let published = publish_authored_relationship_in_write(
            &write,
            local_account,
            target_event_id,
            verified_lane,
            records,
            None,
        )?;
        write.commit()?;
        Ok(published)
    }

    pub fn terminate_published_with_hold(
        &self,
        expected: &RelationshipPublication,
        reason: hub_core::relationship_store::RelationshipPeerHoldReason,
    ) -> Result<bool, RelationshipStoreError> {
        if expected.state != RelationshipPublicationState::PUBLISHED {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        self.terminate_publication_with_hold(expected, reason)
    }

    pub fn terminate_publication_with_hold(
        &self,
        expected: &RelationshipPublication,
        reason: hub_core::relationship_store::RelationshipPeerHoldReason,
    ) -> Result<bool, RelationshipStoreError> {
        expected
            .validate_shape()
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let write = crate::durable_write(&self.store.database())?;
        let key = keys::publication_key(expected.local_account, expected.packet_id);
        let current = write
            .open_table(schema::RELATIONSHIP_PUBLICATION)?
            .get(key.as_slice())?
            .map(|value| {
                let bytes = value.value();
                super::codec::decode_row::<RelationshipPublication>(bytes)
                    .map(|marker| (marker, bytes.len()))
            })
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        let Some((current, marker_bytes)) = current else {
            return Ok(false);
        };
        if current != *expected {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        current
            .validate_shape()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        let staging = write
            .open_table(schema::RELATIONSHIP_STAGING)?
            .get(key.as_slice())?
            .map(|value| {
                let bytes = value.value();
                super::codec::decode_row::<RelationshipStaging>(bytes)
                    .map(|staging| (staging, bytes.len()))
            })
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship staging is invalid"))?;
        let staging_bytes = match (current.state, staging) {
            (RelationshipPublicationState::STAGED, Some((staging, bytes))) => {
                validate_staged_marker(
                    current.local_account,
                    current.packet_id,
                    &current,
                    &staging,
                )?;
                Some(bytes)
            }
            (RelationshipPublicationState::STAGED, None) => {
                return Err(RelationshipStoreError::Corrupt(
                    "staged relationship publication has no staging row",
                ));
            }
            (RelationshipPublicationState::PUBLISHED, None) => None,
            (RelationshipPublicationState::PUBLISHED, Some(_)) => {
                return Err(RelationshipStoreError::Corrupt(
                    "published relationship marker retains staging bytes",
                ));
            }
            _ => {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship publication state is invalid",
                ));
            }
        };
        let reservation_key = keys::reservation_key(expected.local_account, expected.document_id);
        let mut reservation = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(reservation_key.as_slice())?
            .map(|value| reservation::decode(value.value()))
            .transpose()?
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        if reservation.document_id != expected.document_id
            || reservation.publication_gate_count == 0
            || (expected.state == RelationshipPublicationState::PUBLISHED
                && !reservation.is_materialized())
        {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        reservation.install_hold(reason)?;
        reservation.decrement_publication_gate()?;
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&reservation)?.as_slice(),
            )?;

        let marker_bytes = u64::try_from(marker_bytes)
            .map_err(|_| RelationshipStoreError::PublicationQuotaExceeded)?;
        let mut account_usage = read_account_usage(&write, expected.local_account)?;
        let mut directory_usage = read_directory_usage(&write)?;
        account_usage.active_publication_count = account_usage
            .active_publication_count
            .checked_sub(1)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
        directory_usage.active_publication_count = directory_usage
            .active_publication_count
            .checked_sub(1)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
        account_usage.active_publication_bytes = account_usage
            .active_publication_bytes
            .checked_sub(marker_bytes)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
        directory_usage.active_publication_bytes = directory_usage
            .active_publication_bytes
            .checked_sub(marker_bytes)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
        if let Some(staging_bytes) = staging_bytes {
            let staging_bytes = u64::try_from(staging_bytes)
                .map_err(|_| RelationshipStoreError::StagingQuotaExceeded)?;
            account_usage.staging_count = account_usage
                .staging_count
                .checked_sub(1)
                .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
            directory_usage.staging_count = directory_usage
                .staging_count
                .checked_sub(1)
                .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
            account_usage.staging_bytes = account_usage
                .staging_bytes
                .checked_sub(staging_bytes)
                .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
            directory_usage.staging_bytes = directory_usage
                .staging_bytes
                .checked_sub(staging_bytes)
                .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
            write
                .open_table(schema::RELATIONSHIP_STAGING)?
                .remove(key.as_slice())?;
        }
        {
            let mut publications = write.open_table(schema::RELATIONSHIP_PUBLICATION)?;
            if publications.remove(key.as_slice())?.is_none() {
                return Err(RelationshipStoreError::PublicationCasConflict);
            }
        }
        persist_peer_usage(
            &write,
            &account_usage,
            &directory_usage,
            reservation.descriptor.peer_account,
        )?;
        write.commit()?;
        Ok(true)
    }

    pub fn page_publications(
        &self,
        local_account: AccountId,
        after: Option<PacketId>,
        limit: usize,
    ) -> Result<RelationshipPublicationPage, RelationshipStoreError> {
        if !(1..=MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS).contains(&limit) {
            return Err(RelationshipStoreError::InvalidPageRequest);
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::RELATIONSHIP_PUBLICATION)?;
        let (start, end) = publication_account_range(local_account);
        let after_key = after.map(|packet_id| keys::publication_key(local_account, packet_id));
        let mut records = Vec::with_capacity(limit);
        let mut has_more = false;
        let range = match after_key.as_ref() {
            Some(after_key) => table.range::<&[u8]>((
                Bound::<&[u8]>::Excluded(after_key.as_slice()),
                Bound::<&[u8]>::Included(end.as_slice()),
            )),
            None => table.range(start.as_slice()..=end.as_slice()),
        }?;
        for entry in range {
            let (key, value) = entry?;
            if records.len() == limit {
                has_more = true;
                break;
            }
            let (key_account, packet_id) = keys::decode_publication_key(key.value())?;
            let marker = super::codec::decode_row::<RelationshipPublication>(value.value())
                .map_err(|_| {
                    RelationshipStoreError::Corrupt("relationship publication is invalid")
                })?;
            marker.validate_shape().map_err(|_| {
                RelationshipStoreError::Corrupt("relationship publication is invalid")
            })?;
            if key_account != local_account
                || marker.local_account != key_account
                || marker.packet_id != packet_id
            {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship publication key mismatches marker",
                ));
            }
            records.push(RelationshipPublicationPageRecord {
                packet_id,
                state: marker.state,
                marker,
            });
        }
        Ok(RelationshipPublicationPage {
            next_cursor: has_more
                .then(|| records.last().map(|record| record.packet_id))
                .flatten(),
            records,
        })
    }

    /// F9: records the first time this marker waited for its peer's governance. The first wait
    /// never moves later; a marker already waiting keeps its time and attempts. CLK-4: a first
    /// wait stored at a time still ahead of `now_ms` (written while the clock was far ahead,
    /// set right since) moves back to `now_ms`, so the hold's seven days count from a real time
    /// instead of keeping the marker, and with it the publication gate, until that date.
    pub fn mark_publication_waiting(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
        now_ms: u64,
    ) -> Result<bool, RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let key = keys::publication_key(local_account, packet_id);
        let mut table = write.open_table(schema::RELATIONSHIP_PUBLICATION)?;
        let Some((marker_bytes, mut marker)) = table
            .get(key.as_slice())?
            .map(|value| {
                let bytes = value.value();
                super::codec::decode_row::<RelationshipPublication>(bytes)
                    .map(|marker| (bytes.len(), marker))
            })
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?
        else {
            return Ok(false);
        };
        marker
            .validate_shape()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        if marker.local_account != local_account || marker.packet_id != packet_id {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        if marker.first_waited_at_ms != 0 && marker.first_waited_at_ms <= now_ms {
            return Ok(false);
        }
        marker.first_waited_at_ms = now_ms.max(1);
        let bytes = super::codec::encode_row(&marker)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        if bytes.len() > marker_bytes {
            let mut account_usage = read_account_usage(&write, local_account)?;
            let mut directory_usage = read_directory_usage(&write)?;
            apply_marker_bytes_delta(
                &mut account_usage,
                &mut directory_usage,
                bytes.len(),
                marker_bytes,
            )?;
            persist_usage(&write, &account_usage, &directory_usage)?;
        }
        table.insert(key.as_slice(), bytes.as_slice())?;
        drop(table);
        write.commit()?;
        Ok(true)
    }

    /// F9: the marker's first-wait time and completed refresh attempts, if it waits.
    pub fn publication_waiting(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> Result<Option<(u64, u32)>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let key = keys::publication_key(local_account, packet_id);
        let marker = read
            .open_table(schema::RELATIONSHIP_PUBLICATION)?
            .get(key.as_slice())?
            .map(|value| super::codec::decode_row::<RelationshipPublication>(value.value()))
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        let Some(marker) = marker else {
            return Ok(None);
        };
        marker
            .validate_shape()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        if marker.first_waited_at_ms == 0 {
            return Ok(None);
        }
        Ok(Some((
            marker.first_waited_at_ms,
            marker.completed_refresh_attempts,
        )))
    }

    /// F9: whether any marker for `peer_account` is waiting, read without opening a write.
    fn has_waiting_publication_for_peer(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<bool, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let publications = read.open_table(schema::RELATIONSHIP_PUBLICATION)?;
        let reservations = read.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
        let (start, end) = publication_account_range(local_account);
        for row in publications.range(start.as_slice()..=end.as_slice())? {
            let (_, value) = row?;
            let marker = super::codec::decode_row::<RelationshipPublication>(value.value())
                .map_err(|_| {
                    RelationshipStoreError::Corrupt("relationship publication is invalid")
                })?;
            if marker.local_account != local_account || marker.first_waited_at_ms == 0 {
                continue;
            }
            let reservation_key = keys::reservation_key(local_account, marker.document_id);
            let Some(reservation) = reservations
                .get(reservation_key.as_slice())?
                .map(|value| reservation::decode(value.value()))
                .transpose()?
            else {
                continue;
            };
            if reservation.descriptor.peer_account == peer_account {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// F9: one counted online governance refresh attempt for `peer_account` finished on
    /// `utc_day`. Bumps the completed-attempt count of every waiting marker for that peer,
    /// at most once per UTC day. With no waiting marker for the peer this opens no write.
    pub fn record_peer_refresh_completed(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        utc_day: u32,
    ) -> Result<usize, RelationshipStoreError> {
        if utc_day == 0 {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        if !self.has_waiting_publication_for_peer(local_account, peer_account)? {
            return Ok(0);
        }
        let write = crate::durable_write(&self.store.database())?;
        let (start, end) = publication_account_range(local_account);
        let mut updates = Vec::new();
        {
            let publications = write.open_table(schema::RELATIONSHIP_PUBLICATION)?;
            let reservations = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
            for row in publications.range(start.as_slice()..=end.as_slice())? {
                let (key, value) = row?;
                let marker = super::codec::decode_row::<RelationshipPublication>(value.value())
                    .map_err(|_| {
                        RelationshipStoreError::Corrupt("relationship publication is invalid")
                    })?;
                if marker.local_account != local_account || marker.first_waited_at_ms == 0 {
                    continue;
                }
                let reservation_key = keys::reservation_key(local_account, marker.document_id);
                let Some(reservation) = reservations
                    .get(reservation_key.as_slice())?
                    .map(|value| reservation::decode(value.value()))
                    .transpose()?
                else {
                    continue;
                };
                if reservation.descriptor.peer_account != peer_account
                    || marker.last_counted_refresh_day == utc_day
                {
                    continue;
                }
                let mut marker = marker;
                marker.completed_refresh_attempts =
                    marker.completed_refresh_attempts.saturating_add(1);
                marker.last_counted_refresh_day = utc_day;
                let bytes = super::codec::encode_row(&marker)
                    .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
                updates.push((key.value().to_vec(), bytes, value.value().len()));
            }
        }
        let bumped = updates.len();
        if bumped != 0 {
            let mut account_usage = read_account_usage(&write, local_account)?;
            let mut directory_usage = read_directory_usage(&write)?;
            for (_, bytes, old_len) in &updates {
                apply_marker_bytes_delta(
                    &mut account_usage,
                    &mut directory_usage,
                    bytes.len(),
                    *old_len,
                )?;
            }
            persist_usage(&write, &account_usage, &directory_usage)?;
            let mut publications = write.open_table(schema::RELATIONSHIP_PUBLICATION)?;
            for (key, bytes, _) in updates {
                publications.insert(key.as_slice(), bytes.as_slice())?;
            }
        }
        write.commit()?;
        Ok(bumped)
    }

    pub fn load_staged_publication(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> Result<Option<StagedRelationshipPublication>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let key = keys::publication_key(local_account, packet_id);
        let marker = read
            .open_table(schema::RELATIONSHIP_PUBLICATION)?
            .get(key.as_slice())?
            .map(|value| super::codec::decode_row::<RelationshipPublication>(value.value()))
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        let staging = read
            .open_table(schema::RELATIONSHIP_STAGING)?
            .get(key.as_slice())?
            .map(|value| super::codec::decode_row::<RelationshipStaging>(value.value()))
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship staging is invalid"))?;
        let (marker, staging) = match (marker, staging) {
            (Some(marker), Some(staging)) => (marker, staging),
            (None, None) => return Ok(None),
            _ => {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship staged publication rows are incomplete",
                ));
            }
        };
        validate_staged_marker(local_account, packet_id, &marker, &staging)?;
        let descriptor =
            RelationshipDocumentDescriptor::new(staging.relationship_descriptor.clone())?;
        let peer_governance_frontier = crate::peer_governance::frontier_in_read(
            &read,
            local_account,
            descriptor.id_body.peer_account,
        )
        .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?;
        let document = load_relationship_document_in_read(&read, &descriptor)?;
        Ok(Some(StagedRelationshipPublication {
            marker,
            staging,
            peer_governance_frontier,
            document,
        }))
    }

    pub fn load_published_publication(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> Result<Option<PublishedRelationshipRecovery>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let key = keys::publication_key(local_account, packet_id);
        let marker = read
            .open_table(schema::RELATIONSHIP_PUBLICATION)?
            .get(key.as_slice())?
            .map(|value| super::codec::decode_row::<RelationshipPublication>(value.value()))
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        let Some(marker) = marker else {
            return Ok(None);
        };
        marker
            .validate_shape()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        if marker.local_account != local_account
            || marker.packet_id != packet_id
            || marker.state != RelationshipPublicationState::PUBLISHED
        {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        if read
            .open_table(schema::RELATIONSHIP_STAGING)?
            .get(key.as_slice())?
            .is_some()
        {
            return Err(RelationshipStoreError::Corrupt(
                "published relationship marker retains staging bytes",
            ));
        }
        let reservation_key = keys::reservation_key(local_account, marker.document_id);
        let reservation = read
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(reservation_key.as_slice())?
            .map(|value| reservation::decode(value.value()))
            .transpose()?
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        if !reservation.is_materialized() || reservation.publication_gate_count == 0 {
            return Err(RelationshipStoreError::Corrupt(
                "published relationship reservation is not gated and materialized",
            ));
        }
        let descriptor = RelationshipDocumentDescriptor::new(reservation.descriptor)?;
        let document = load_relationship_document_in_read(&read, &descriptor)?.ok_or(
            RelationshipStoreError::Corrupt("published relationship document is missing"),
        )?;
        if document.revision < marker.published_document_revision
            || !document_contains_event(&descriptor, &document, marker.target_event_id)?
        {
            return Err(RelationshipStoreError::Corrupt(
                "published relationship document does not include marker event",
            ));
        }
        Ok(Some(PublishedRelationshipRecovery { marker, document }))
    }

    pub fn publish_staged_relationship_with_growth_admission(
        &self,
        candidate: &StagedRelationshipPublication,
        verified_lane: &RelationshipLaneReduction,
        publication: &ValidatedRelationshipDocumentPublication,
        admission: &super::PreparedRelationshipGrowthAdmission,
    ) -> Result<PublishedRelationshipPublication, RelationshipStoreError> {
        let previous = persisted_metrics(publication.previous_metrics())?;
        let next = persisted_metrics(publication.next_metrics())?;
        validate_staged_lane_authority(self.store, &candidate.staging, verified_lane)?;
        self.publish_validated_staged_relationship(
            candidate,
            verified_lane,
            publication,
            previous,
            next,
            StagedPublicationMode::Live,
            Some(admission),
        )
    }
    pub fn publish_recovered_staged_relationship_with_growth_admission(
        &self,
        candidate: &StagedRelationshipPublication,
        current: &PeerGovernanceSnapshot,
        proof_lane: &RelationshipLaneReduction,
        verified_lane: &RelationshipLaneReduction,
        publication: &ValidatedRelationshipDocumentPublication,
        admission: &super::PreparedRelationshipGrowthAdmission,
    ) -> Result<PublishedRelationshipPublication, RelationshipStoreError> {
        let previous = persisted_metrics(publication.previous_metrics())?;
        let next = persisted_metrics(publication.next_metrics())?;
        validate_staged_marker(
            candidate.staging.local_account,
            candidate.staging.packet_id,
            &candidate.marker,
            &candidate.staging,
        )
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        validate_recovered_staged_lane_authority(
            &candidate.staging,
            current,
            proof_lane,
            verified_lane,
            publication,
        )?;
        self.publish_validated_staged_relationship(
            candidate,
            verified_lane,
            publication,
            previous,
            next,
            StagedPublicationMode::Recovery(current),
            Some(admission),
        )
    }

    pub fn publish_staged_relationship(
        &self,
        candidate: &StagedRelationshipPublication,
        verified_lane: &RelationshipLaneReduction,
        publication: &ValidatedRelationshipDocumentPublication,
    ) -> Result<PublishedRelationshipPublication, RelationshipStoreError> {
        let previous_metrics = persisted_metrics(publication.previous_metrics())?;
        let next_metrics = persisted_metrics(publication.next_metrics())?;
        validate_staged_lane_authority(self.store, &candidate.staging, verified_lane)?;
        self.publish_validated_staged_relationship(
            candidate,
            verified_lane,
            publication,
            previous_metrics,
            next_metrics,
            StagedPublicationMode::Live,
            None,
        )
    }

    pub fn publish_recovered_staged_relationship(
        &self,
        candidate: &StagedRelationshipPublication,
        expected_current_peer_governance: &PeerGovernanceSnapshot,
        proof_lane: &RelationshipLaneReduction,
        verified_lane: &RelationshipLaneReduction,
        publication: &ValidatedRelationshipDocumentPublication,
    ) -> Result<PublishedRelationshipPublication, RelationshipStoreError> {
        let previous_metrics = persisted_metrics(publication.previous_metrics())?;
        let next_metrics = persisted_metrics(publication.next_metrics())?;
        validate_staged_marker(
            candidate.staging.local_account,
            candidate.staging.packet_id,
            &candidate.marker,
            &candidate.staging,
        )
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        validate_recovered_staged_lane_authority(
            &candidate.staging,
            expected_current_peer_governance,
            proof_lane,
            verified_lane,
            publication,
        )?;
        self.publish_validated_staged_relationship(
            candidate,
            verified_lane,
            publication,
            previous_metrics,
            next_metrics,
            StagedPublicationMode::Recovery(expected_current_peer_governance),
            None,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The writer compares staged evidence, old/new metrics and the separately prepared growth admission."
    )]
    fn publish_validated_staged_relationship(
        &self,
        candidate: &StagedRelationshipPublication,
        verified_lane: &RelationshipLaneReduction,
        publication: &ValidatedRelationshipDocumentPublication,
        previous_metrics: PersistedDocumentMetrics,
        next_metrics: PersistedDocumentMetrics,
        mode: StagedPublicationMode<'_>,
        admission: Option<&super::PreparedRelationshipGrowthAdmission>,
    ) -> Result<PublishedRelationshipPublication, RelationshipStoreError> {
        let descriptor =
            RelationshipDocumentDescriptor::new(candidate.staging.relationship_descriptor.clone())?;
        let baseline = candidate.document.as_ref().map(|document| {
            hub_viewbase::RelationshipDocumentBaseline {
                revision: document.revision,
                heads: &document.heads,
                bytes: &document.bytes,
            }
        });
        if !publication.matches(
            &candidate.staging.relationship_descriptor,
            baseline,
            candidate.staging.records.as_slice(),
        ) {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        let candidate_revision = candidate
            .document
            .as_ref()
            .map(|document| document.revision);
        if descriptor.document_id != candidate.marker.document_id
            || publication.expected_document_revision() != candidate_revision
            || (candidate.document.is_none()
                && previous_metrics != PersistedDocumentMetrics::default())
        {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        let prepared_peer_governance = match mode {
            StagedPublicationMode::Live if !candidate.staging.governance.is_empty() => {
                let prepared = self
                    .store
                    .peer_governance()
                    .prepare_merge(
                        candidate.marker.local_account,
                        descriptor.id_body.peer_account,
                        candidate.staging.governance.as_slice(),
                    )
                    .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?;
                if !crate::peer_governance::frontier_matches_evidence(
                    prepared.proposed_frontier(),
                    candidate.marker.local_account,
                    descriptor.id_body.peer_account,
                    candidate.staging.governance.as_slice(),
                )
                .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?
                {
                    return Err(RelationshipStoreError::PeerGovernanceUnavailable);
                }
                Some(prepared)
            }
            _ => None,
        };

        let write = crate::durable_write(&self.store.database())?;
        let checked_admission = admission
            .map(|proof| {
                super::admission::check_in_write(
                    &write,
                    proof,
                    candidate.marker.local_account,
                    descriptor.id_body.peer_account,
                )
            })
            .transpose()?;
        let key = keys::publication_key(candidate.marker.local_account, candidate.marker.packet_id);
        let current_marker = write
            .open_table(schema::RELATIONSHIP_PUBLICATION)?
            .get(key.as_slice())?
            .map(|value| super::codec::decode_row::<RelationshipPublication>(value.value()))
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
        let current_staging = write
            .open_table(schema::RELATIONSHIP_STAGING)?
            .get(key.as_slice())?
            .map(|value| super::codec::decode_row::<RelationshipStaging>(value.value()))
            .transpose()
            .map_err(|_| RelationshipStoreError::Corrupt("relationship staging is invalid"))?;
        if current_marker.as_ref() != Some(&candidate.marker)
            || current_staging.as_ref() != Some(&candidate.staging)
        {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        let current_peer_governance = crate::peer_governance::frontier_in_write(
            &write,
            candidate.marker.local_account,
            descriptor.id_body.peer_account,
        )
        .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?;
        let expected_peer_governance = match mode {
            StagedPublicationMode::Live => candidate.peer_governance_frontier.as_ref(),
            StagedPublicationMode::Recovery(snapshot) => Some(&snapshot.frontier),
        };
        if current_peer_governance.as_ref() != expected_peer_governance {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }

        let (previous_event_count, previous_event_bytes) = {
            let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
            let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
            document_usage(
                &write,
                candidate.marker.local_account,
                descriptor.id_body.peer_account,
                &index,
                &events,
            )?
        };
        if (previous_event_count, previous_event_bytes)
            != (previous_metrics.event_count, previous_metrics.event_bytes)
        {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }

        append_verified_lane_in_write(
            &write,
            candidate.marker.local_account,
            verified_lane,
            checked_admission.as_ref(),
        )?;
        let _peer_governance_frontier = match mode {
            StagedPublicationMode::Recovery(_) => {
                current_peer_governance.ok_or(RelationshipStoreError::PeerGovernanceUnavailable)?
            }
            StagedPublicationMode::Live if candidate.staging.governance.is_empty() => {
                current_peer_governance.ok_or(RelationshipStoreError::PeerGovernanceUnavailable)?
            }
            StagedPublicationMode::Live => {
                let prepared = prepared_peer_governance
                    .as_ref()
                    .ok_or(RelationshipStoreError::PeerGovernanceUnavailable)?;
                crate::peer_governance::prepared_delta::apply_prepared_in_write(&write, prepared)
                    .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?;
                prepared.proposed_frontier().clone()
            }
        };
        let (next_event_count, next_event_bytes) = {
            let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
            let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
            document_usage(
                &write,
                candidate.marker.local_account,
                descriptor.id_body.peer_account,
                &index,
                &events,
            )?
        };
        if (next_event_count, next_event_bytes)
            != (next_metrics.event_count, next_metrics.event_bytes)
        {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }

        let document = crate::documents::replace_relationship_document_in_transaction(
            &write,
            &descriptor,
            publication.expected_document_revision(),
            publication.heads(),
            publication.bytes(),
        )?;
        let reservation_key =
            keys::reservation_key(candidate.marker.local_account, candidate.marker.document_id);
        let mut reservation = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(reservation_key.as_slice())?
            .map(|value| reservation::decode(value.value()))
            .transpose()?
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        if reservation.descriptor != descriptor.id_body || reservation.publication_gate_count == 0 {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        let materialized = reservation.materialize()?;

        let old_marker_bytes = super::codec::encode_row(&candidate.marker)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let staging_bytes = super::codec::encode_row(&candidate.staging)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let marker = RelationshipPublication {
            state: RelationshipPublicationState::PUBLISHED,
            published_document_revision: document.revision,
            ..candidate.marker.clone()
        };
        marker
            .validate_shape()
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let marker_bytes = super::codec::encode_row(&marker)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let mut account_usage = read_account_usage(&write, marker.local_account)?;
        let mut directory_usage = read_directory_usage(&write)?;
        apply_document_publication_usage(
            &mut account_usage,
            &mut directory_usage,
            previous_metrics,
            next_metrics,
            candidate
                .document
                .as_ref()
                .map_or(0, |document| document.bytes.len()),
            document.bytes.len(),
            materialized,
            old_marker_bytes.len(),
            marker_bytes.len(),
            staging_bytes.len(),
        )?;
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&reservation)?.as_slice(),
            )?;
        write
            .open_table(schema::RELATIONSHIP_STAGING)?
            .remove(key.as_slice())?;
        write
            .open_table(schema::RELATIONSHIP_PUBLICATION)?
            .insert(key.as_slice(), marker_bytes.as_slice())?;
        persist_peer_usage(
            &write,
            &account_usage,
            &directory_usage,
            descriptor.id_body.peer_account,
        )?;
        write.commit()?;
        Ok(PublishedRelationshipPublication { marker, document })
    }

    /// Durably admits a verified relationship packet, its receipt, and its
    /// non-authoritative staging evidence in one transaction.
    ///
    /// The lane reduction is the opaque viewbase proof that signatures,
    /// manifests, governance, freeze openings, and strict-freeze policy passed.
    /// No relationship event or document authority is written by this call.
    pub fn receive_staged_relationship<F>(
        &self,
        verified_packet: &VerifiedPacket,
        staging: &RelationshipStaging,
        verified_lane: &RelationshipLaneReduction,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        let envelope = verified_packet.envelope();
        let (_, authority_guard) = self
            .store
            .peer_governance()
            .snapshot_with_guard(envelope.to_account, envelope.from_account)
            .map_err(|error| match error {
                crate::PeerGovernanceStoreError::Store(error) => InboxStoreError::Store(error),
                _ => InboxStoreError::SenderAuthorityInvalid,
            })?;
        self.receive_staged_relationship_with_authority_guard(
            verified_packet,
            &authority_guard,
            staging,
            verified_lane,
            build_receipt,
        )
    }

    pub fn receive_staged_relationship_with_authority_guard<F>(
        &self,
        verified_packet: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        staging: &RelationshipStaging,
        verified_lane: &RelationshipLaneReduction,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        let inbox = InboxRepository::new(self.store);
        let envelope = verified_packet.envelope();
        let require_admission_guard = |write: &WriteTransaction| {
            validate_staging_packet_binding(verified_packet, staging)
                .map_err(InboxStoreError::from)?;
            crate::inbox::require_sender_authority_guard(
                write,
                authority_guard,
                envelope.to_account,
                envelope.from_account,
                envelope.sender_manifest_id,
                envelope.from_device,
                envelope.from_device_generation,
                false,
            )
        };
        if let Some(existing) =
            inbox.receive_existing_with_precondition(verified_packet, require_admission_guard)?
        {
            return Ok(existing);
        }
        validate_admission(self.store, verified_packet, staging, verified_lane)?;
        inbox.receive_with_hook(
            verified_packet,
            build_receipt,
            |write| {
                validate_staging_packet_binding(verified_packet, staging)
                    .map_err(InboxStoreError::from)?;
                crate::inbox::require_sender_authority_guard(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                    false,
                )
            },
            |write| {
                stage_in_write(write, staging, None)
                    .map(|_| ())
                    .map_err(Into::into)
            },
        )
    }

    /// Durably admits a verified relationship packet, its return HubCard, and
    /// its prepared artifact authority in one transaction. The sender's governance and
    /// HubCard are kept only beside a relationship reservation (R-SYNC-2): a request muted
    /// at a limit is acknowledged and leaves nothing of a stranger behind. Without
    /// `admit_new_relationship` -- the caller's pending-request limit or a block -- a sender
    /// holding no reservation yet is muted too.
    #[allow(
        clippy::too_many_arguments,
        reason = "explicit atomic packet, HubCard and authority guards"
    )]
    pub fn receive_staged_relationship_with_prepared_authority_and_hub_card<F>(
        &self,
        verified_packet: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        prepared_hub_card: &PreparedHubCardContact,
        staging: &RelationshipStaging,
        verified_lane: &RelationshipLaneReduction,
        admit_new_relationship: bool,
        build_receipt: F,
    ) -> Result<RelationshipHubCardReceiveOutcome, RelationshipHubCardReceiveError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        self.receive_prepared_relationship_growth_inner(
            verified_packet,
            prepared_authority,
            prepared_hub_card,
            staging,
            verified_lane,
            admit_new_relationship,
            build_receipt,
            None,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Packet, authority, HubCard and relationship growth are independent prepared witnesses committed together."
    )]
    pub fn receive_staged_relationship_with_prepared_authority_and_hub_card_growth<F>(
        &self,
        verified_packet: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        prepared_hub_card: &PreparedHubCardContact,
        staging: &RelationshipStaging,
        verified_lane: &RelationshipLaneReduction,
        admit_new_relationship: bool,
        build_receipt: F,
        admission: Option<&super::PreparedRelationshipGrowthAdmission>,
    ) -> Result<RelationshipHubCardReceiveOutcome, RelationshipHubCardReceiveError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        self.receive_prepared_relationship_growth_inner(
            verified_packet,
            prepared_authority,
            prepared_hub_card,
            staging,
            verified_lane,
            admit_new_relationship,
            build_receipt,
            admission,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "The shared writer binds the independently prepared authority, card, consent and receipt work."
    )]
    fn receive_prepared_relationship_growth_inner<F>(
        &self,
        verified_packet: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        prepared_hub_card: &PreparedHubCardContact,
        staging: &RelationshipStaging,
        verified_lane: &RelationshipLaneReduction,
        admit_new_relationship: bool,
        build_receipt: F,
        admission: Option<&super::PreparedRelationshipGrowthAdmission>,
    ) -> Result<RelationshipHubCardReceiveOutcome, RelationshipHubCardReceiveError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        let plaintext = verified_packet.plaintext();
        validate_staging_packet_binding(verified_packet, staging).map_err(InboxStoreError::from)?;
        let event_account =
            validate_staged_lane_binding(staging, verified_lane).map_err(InboxStoreError::from)?;
        let envelope = verified_packet.envelope();
        validate_prepared_relationship_admission(
            prepared_authority,
            envelope,
            staging,
            verified_lane,
            event_account,
        )
        .map_err(InboxStoreError::from)?;
        let return_hub_card = decode_return_hub_card(envelope, plaintext)?;
        crate::hub_card::validate_prepared_bootstrap_contact_card_binding(
            prepared_hub_card,
            &return_hub_card,
            prepared_authority.evaluation().historical(),
        )
        .map_err(map_prepared_hub_card_contact_binding_error)?;
        let inbox = InboxRepository::new(self.store);
        let write = crate::durable_write(&self.store.database())?;
        let checked_admission = admission
            .map(|proof| {
                super::admission::check_in_write(
                    &write,
                    proof,
                    staging.local_account,
                    staging.relationship_descriptor.peer_account,
                )
            })
            .transpose()
            .map_err(InboxStoreError::from)?;
        let mut hub_card_outcome = HubCardPutOutcome::AlreadyPresent;
        let mut staging_disposition = None;
        let inbox_outcome = inbox.receive_with_kind_effect_in_write(
            &write,
            verified_packet,
            build_receipt,
            |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    return crate::hub_card::check_prepared_bootstrap_contact_card_in_write(
                        write,
                        prepared_hub_card,
                        envelope.to_account,
                        envelope.from_account,
                    )
                    .map(Some)
                    .map_err(InboxStoreError::from);
                }
                Ok(None)
            },
            |write, kind, checked_hub_card| {
                if kind == InboxReceiveKind::NewDelivery {
                    if checked_hub_card.is_none() {
                        return Err(InboxStoreError::Corrupt(
                            "missing prepared HubCard mutation for new relationship delivery",
                        ));
                    }
                    let admitted = admit_new_relationship
                        || super::reservation::peer_reserved_in_write(
                            write,
                            envelope.to_account,
                            envelope.from_account,
                        )?;
                    let disposition = if admitted {
                        stage_in_write(write, staging, checked_admission.as_ref())
                            .map_err(InboxStoreError::from)?
                    } else {
                        RelationshipStagingDisposition::Muted
                    };
                    staging_disposition = Some(disposition);
                    if disposition == RelationshipStagingDisposition::Muted {
                        // R-FRIEND-5: acknowledged, and nothing of the stranger kept -- no
                        // replay state and no activity record.
                        return crate::inbox::forget_refused_delivery_in_write(write, envelope);
                    }
                } else {
                    debug_assert!(checked_hub_card.is_none());
                }
                if !super::reservation::peer_reserved_in_write(
                    write,
                    envelope.to_account,
                    envelope.from_account,
                )? {
                    return Ok(());
                }
                apply_prepared_sender_authority_in_write(
                    self.store,
                    write,
                    prepared_authority,
                    envelope,
                )?;
                if let Some(checked_hub_card) = checked_hub_card {
                    hub_card_outcome =
                        crate::hub_card::apply_checked_bootstrap_contact_card_in_write(
                            checked_hub_card,
                        )?;
                }
                Ok(())
            },
        )?;
        write.commit()?;
        Ok(RelationshipHubCardReceiveOutcome {
            inbox: inbox_outcome,
            hub_card: hub_card_outcome,
            staging: staging_disposition,
        })
    }
}

fn apply_prepared_sender_authority_in_write(
    store: &Store,
    write: &WriteTransaction,
    prepared_authority: &crate::PreparedArtifactAuthorityIngress,
    envelope: &hub_core::packet::PacketEnvelope,
) -> Result<(), InboxStoreError> {
    store
        .peer_governance()
        .apply_prepared_artifact_authority_in_write(
            write,
            prepared_authority,
            envelope.to_account,
            envelope.from_account,
        )
        .map_err(map_prepared_authority_apply_error)?;
    Ok(())
}

fn map_prepared_authority_apply_error(
    error: crate::PeerGovernanceDeltaApplyError,
) -> InboxStoreError {
    match error {
        crate::PeerGovernanceDeltaApplyError::Store(error) => InboxStoreError::Store(error),
        crate::PeerGovernanceDeltaApplyError::CasChanged => {
            InboxStoreError::PreparedAuthorityCasChanged
        }
        error => InboxStoreError::PreparedAuthorityDelta(error),
    }
}

fn map_prepared_hub_card_contact_binding_error(
    error: crate::hub_card::PreparedHubCardContactBindingError,
) -> RelationshipHubCardReceiveError {
    match error {
        crate::hub_card::PreparedHubCardContactBindingError::BindingMismatch => {
            RelationshipHubCardReceiveError::PreparedHubCardBindingMismatch
        }
        crate::hub_card::PreparedHubCardContactBindingError::AuthorityMismatch => {
            RelationshipHubCardReceiveError::PreparedHubCardAuthorityMismatch
        }
        crate::hub_card::PreparedHubCardContactBindingError::Store(error) => {
            RelationshipHubCardReceiveError::HubCard(error)
        }
    }
}

fn decode_return_hub_card(
    envelope: &hub_core::packet::PacketEnvelope,
    plaintext: &[u8],
) -> Result<HubCard, RelationshipHubCardReceiveError> {
    match envelope.kind {
        PacketKind::FRIEND_DECISION => {
            Ok(decode_canonical_body::<FriendDecisionPayload>(plaintext)
                .map_err(|_| RelationshipStoreError::StagingPacketMismatch)?
                .return_hub_card)
        }
        _ => Err(RelationshipStoreError::StagingPacketMismatch.into()),
    }
}

fn validate_prepared_relationship_admission(
    prepared_authority: &crate::PreparedArtifactAuthorityIngress,
    envelope: &hub_core::packet::PacketEnvelope,
    staging: &RelationshipStaging,
    verified_lane: &RelationshipLaneReduction,
    event_account: AccountId,
) -> Result<(), RelationshipStoreError> {
    let evaluation = prepared_authority.evaluation();
    let current = evaluation
        .current()
        .ok_or(RelationshipStoreError::InvalidStagingAuthority)?
        .manifest();
    let historical = evaluation.historical().manifest();
    if event_account != envelope.from_account
        || current.id_body.account_id != envelope.from_account
        || historical.id_body.account_id != envelope.from_account
        || historical.manifest_id != envelope.sender_manifest_id
        || current.id_body.governance_heads.as_slice() != verified_lane.governance_heads()
    {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    let current_signer = current
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(RelationshipStoreError::InvalidStagingAuthority)?;
    let historical_signer = historical
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(RelationshipStoreError::InvalidStagingAuthority)?;
    if current_signer != historical_signer {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    validate_staged_governance_against_prepared_authority(
        staging,
        verified_lane,
        evaluation.historical(),
    )
}

fn validate_staged_governance_against_prepared_authority(
    staging: &RelationshipStaging,
    verified_lane: &RelationshipLaneReduction,
    historical_governance: &ValidatedGovernanceClosure,
) -> Result<(), RelationshipStoreError> {
    let expected = if historical_governance.operations().len()
        <= hub_core::limits::RELATIONSHIP_STAGING_GOVERNANCE
    {
        historical_governance.operations()
    } else {
        &[]
    };
    if staging.governance.as_slice() != expected
        || historical_governance
            .manifest()
            .id_body
            .governance_heads
            .as_slice()
            != verified_lane.governance_heads()
    {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    Ok(())
}

fn validate_admission(
    store: &Store,
    verified_packet: &VerifiedPacket,
    staging: &RelationshipStaging,
    verified_lane: &RelationshipLaneReduction,
) -> Result<(), RelationshipStoreError> {
    let plaintext = verified_packet.plaintext();
    validate_staging_packet_binding(verified_packet, staging)?;
    let envelope = verified_packet.envelope();

    let payload = decode_canonical_body::<FriendDecisionPayload>(plaintext)
        .map_err(|_| RelationshipStoreError::StagingPacketMismatch)?;
    payload
        .validate_for_accounts(envelope.from_account, envelope.to_account)
        .map_err(|_| RelationshipStoreError::StagingPacketMismatch)?;
    let (payload_proof, return_hub_card) = (payload.proof, payload.return_hub_card);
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
    let event_kind_matches_packet = matches!(
        body.event_kind,
        RelationshipEventKind::CONTACT_ACCEPTED
            | RelationshipEventKind::REQUEST_WITHDRAWN
            | RelationshipEventKind::CONTACT_REMOVED
    );
    let selector = RelationshipLaneSelector::of_body(&body);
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
    let current_manifest =
        validate_staged_governance(store, staging, verified_lane, body.account_id)?;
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
    check_hub_card(&return_hub_card, &current_manifest)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    Ok(())
}

fn validate_staging_packet_binding(
    verified_packet: &VerifiedPacket,
    staging: &RelationshipStaging,
) -> Result<(), RelationshipStoreError> {
    let envelope = verified_packet.envelope();
    if encode_canonical_body(staging).is_err()
        || staging.local_account != verified_packet.receiver_account()
        || staging.local_account != envelope.to_account
        || staging.packet_id != envelope.packet_id
        || staging.delivery_id != envelope.delivery_id
        || staging.delivery_revision != envelope.delivery_revision
        || envelope.schema_version != 1
        || envelope.payload_class != PayloadClass::INLINE
        || envelope.kind != PacketKind::FRIEND_DECISION
        || envelope.content_type.as_str() != FRIEND_DECISION_CONTENT_TYPE
    {
        return Err(RelationshipStoreError::StagingPacketMismatch);
    }
    Ok(())
}

fn validate_staged_marker(
    local_account: AccountId,
    packet_id: PacketId,
    marker: &RelationshipPublication,
    staging: &RelationshipStaging,
) -> Result<(), RelationshipStoreError> {
    marker
        .validate_shape()
        .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
    staging
        .validate_shape()
        .map_err(|_| RelationshipStoreError::Corrupt("relationship staging is invalid"))?;
    let document_id =
        hub_core::document::derive_relationship_document_id(&staging.relationship_descriptor)
            .map_err(|_| {
                RelationshipStoreError::Corrupt("relationship staging descriptor is invalid")
            })?;
    let proof_hash = derive_relationship_proof_hash(&staging.proof)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship staging proof is invalid"))?;
    if marker.state != RelationshipPublicationState::STAGED
        || marker.local_account != local_account
        || marker.packet_id != packet_id
        || staging.local_account != local_account
        || staging.packet_id != packet_id
        || marker.delivery_id != staging.delivery_id
        || marker.delivery_revision != staging.delivery_revision
        || marker.target_event_id != staging.target_event_id
        || marker.document_id != document_id
        || marker.proof_hash != proof_hash
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship staging mismatches publication marker",
        ));
    }
    Ok(())
}

fn document_contains_event(
    descriptor: &RelationshipDocumentDescriptor,
    snapshot: &RelationshipDocumentSnapshot,
    target_event_id: RelationshipEventId,
) -> Result<bool, RelationshipStoreError> {
    let mut document =
        RelationshipDocument::load_at(descriptor.id_body.clone(), &snapshot.heads, &snapshot.bytes)
            .map_err(|_| {
                RelationshipStoreError::Corrupt("published relationship document is invalid")
            })?;
    Ok(document
        .records()
        .map_err(|_| RelationshipStoreError::Corrupt("published relationship records are invalid"))?
        .iter()
        .any(|record| {
            record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
                && record.event_id == Some(target_event_id)
        }))
}

fn validate_staged_lane_authority(
    store: &Store,
    staging: &RelationshipStaging,
    verified_lane: &RelationshipLaneReduction,
) -> Result<(), RelationshipStoreError> {
    let event_account = validate_staged_lane_binding(staging, verified_lane)?;
    validate_staged_governance(store, staging, verified_lane, event_account)?;
    Ok(())
}

fn validate_recovered_staged_lane_authority(
    staging: &RelationshipStaging,
    expected_current_peer_governance: &PeerGovernanceSnapshot,
    proof_lane: &RelationshipLaneReduction,
    verified_lane: &RelationshipLaneReduction,
    publication: &ValidatedRelationshipDocumentPublication,
) -> Result<(), RelationshipStoreError> {
    let event_account = validate_staged_lane_binding(staging, proof_lane)?;
    let verified = event_map(verified_lane.verified_events());
    if proof_lane.selector() != verified_lane.selector()
        || proof_lane.governance_heads() != verified_lane.governance_heads()
        || proof_lane.verified_freeze_openings() != verified_lane.verified_freeze_openings()
        || proof_lane
            .verified_events()
            .iter()
            .any(|event| verified.get(&event.unsigned.event_id).copied() != Some(event))
        || !verified_lane
            .accepted()
            .iter()
            .any(|event| event.unsigned.event_id == staging.target_event_id)
    {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    let records = publication
        .records()
        .iter()
        .filter_map(|record| record.event_id.map(|id| (id, record)))
        .collect::<BTreeMap<_, _>>();
    for event in verified_lane.verified_events() {
        let record = RelationshipDocumentRecord::relationship_event(event)
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
        if records.get(&event.unsigned.event_id).copied() != Some(&record) {
            return Err(RelationshipStoreError::InvalidStagingAuthority);
        }
    }
    if expected_current_peer_governance.frontier.local_account != staging.local_account
        || expected_current_peer_governance.frontier.peer_account != event_account
        || expected_current_peer_governance.frontier.refresh_required
        || !crate::peer_governance::frontier_matches_evidence(
            &expected_current_peer_governance.frontier,
            staging.local_account,
            event_account,
            &expected_current_peer_governance.operations,
        )
        .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?
    {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    let current =
        validate_complete_governance(event_account, &expected_current_peer_governance.operations)
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    if current.reduction().governance_heads != verified_lane.governance_heads() {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    Ok(())
}

fn validate_staged_lane_binding(
    staging: &RelationshipStaging,
    verified_lane: &RelationshipLaneReduction,
) -> Result<AccountId, RelationshipStoreError> {
    staging
        .validate_shape()
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let (events, active) = if let Some(proof) = staging.proof.active.as_ref() {
        if !verified_lane.effective_freezes().is_empty()
            || !verified_lane.verified_freeze_openings().is_empty()
        {
            return Err(RelationshipStoreError::InvalidStagingAuthority);
        }
        (proof.events.as_slice(), true)
    } else if let Some(proof) = staging.proof.frozen.as_ref() {
        let expected = verified_lane
            .effective_freezes()
            .iter()
            .map(|freeze| freeze.governance_op_id)
            .collect::<Vec<_>>();
        let actual = proof
            .freeze_openings
            .as_slice()
            .iter()
            .map(|opening| opening.revoke_governance_op_id)
            .collect::<Vec<_>>();
        if actual != expected
            || proof.freeze_openings.as_slice() != verified_lane.verified_freeze_openings()
        {
            return Err(RelationshipStoreError::InvalidStagingAuthority);
        }
        (proof.events.as_slice(), false)
    } else {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    };
    let target = events
        .iter()
        .find(|event| event.unsigned.event_id == staging.target_event_id)
        .ok_or(RelationshipStoreError::InvalidStagingAuthority)?;
    let body = &target.unsigned.id_body;
    let selector = RelationshipLaneSelector::of_body(&body);
    if selector != verified_lane.selector()
        || event_map(events) != event_map(verified_lane.verified_events())
        || !verified_lane.accepted().iter().any(|event| event == target)
        || staging.relationship_descriptor.owner_account != staging.local_account
        || staging.relationship_descriptor.peer_account
            != if staging.local_account == body.account_id {
                body.peer_account
            } else if staging.local_account == body.peer_account {
                body.account_id
            } else {
                return Err(RelationshipStoreError::InvalidStagingAuthority);
            }
        || active && body.account_id == staging.local_account
    {
        return Err(RelationshipStoreError::InvalidStagingAuthority);
    }
    Ok(body.account_id)
}

pub(crate) fn publish_authored_relationship_in_write(
    write: &WriteTransaction,
    local_account: AccountId,
    target_event_id: RelationshipEventId,
    verified_lane: &RelationshipLaneReduction,
    records: &[RelationshipDocumentRecord],
    admission: Option<&super::PreparedRelationshipGrowthAdmission>,
) -> Result<AuthoredRelationshipPublication, RelationshipStoreError> {
    let checked_admission = admission
        .map(|proof| {
            super::admission::check_in_write(
                write,
                proof,
                local_account,
                verified_lane.selector().peer_account,
            )
        })
        .transpose()?;
    let target = verified_lane
        .verified_events()
        .iter()
        .find(|event| event.unsigned.event_id == target_event_id)
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    let body = &target.unsigned.id_body;
    crate::pairing_bootstrap::enforce_writer_in_write(
        write,
        crate::pairing_bootstrap::PairingWriterSelector {
            account_id: local_account,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        },
        body.author_manifest_id,
    )?;
    validate_authored_lane_authority(local_account, target_event_id, verified_lane, records)?;
    let selector = verified_lane.selector();
    let (descriptor_body, document_id) =
        super::repository::relationship_document(local_account, selector)?;
    let descriptor = RelationshipDocumentDescriptor::new(descriptor_body.clone())?;
    let baseline = crate::documents::load_relationship_document_in_write(write, &descriptor)?;
    if let Some(document) = baseline.as_ref()
        && document_contains_event(&descriptor, document, target_event_id)?
    {
        return Ok(AuthoredRelationshipPublication {
            target_event_id,
            document: document.clone(),
        });
    }
    let publication = prepare_relationship_document_publication(
        descriptor_body,
        baseline
            .as_ref()
            .map(|document| hub_viewbase::RelationshipDocumentBaseline {
                revision: document.revision,
                heads: &document.heads,
                bytes: &document.bytes,
            }),
        records,
    )?;
    let previous_metrics = persisted_metrics(publication.previous_metrics())?;
    let next_metrics = persisted_metrics(publication.next_metrics())?;
    if crate::governance::persisted_frontier_in_write(write, local_account)?
        != verified_lane.governance_heads()
    {
        return Err(RelationshipStoreError::PublicationCasConflict);
    }
    let reservation_key = keys::reservation_key(local_account, document_id);
    let existing_reservation = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(reservation_key.as_slice())?
        .map(|value| reservation::decode(value.value()))
        .transpose()?;
    if existing_reservation.as_ref().is_some_and(|reservation| {
        reservation.local_account != local_account
            || reservation.document_id != document_id
            || reservation.descriptor != descriptor.id_body
            || reservation.publication_gate_count != 0
            || reservation.hold.is_some()
    }) {
        return Err(RelationshipStoreError::PublicationCasConflict);
    }
    let (previous_event_count, previous_event_bytes) = {
        let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
        document_usage(
            write,
            local_account,
            descriptor.id_body.peer_account,
            &index,
            &events,
        )?
    };
    if (previous_event_count, previous_event_bytes)
        != (previous_metrics.event_count, previous_metrics.event_bytes)
    {
        return Err(RelationshipStoreError::PublicationCasConflict);
    }
    append_verified_lane_in_write(
        write,
        local_account,
        verified_lane,
        checked_admission.as_ref(),
    )?;
    let (next_event_count, next_event_bytes) = {
        let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
        document_usage(
            write,
            local_account,
            descriptor.id_body.peer_account,
            &index,
            &events,
        )?
    };
    if (next_event_count, next_event_bytes) != (next_metrics.event_count, next_metrics.event_bytes)
    {
        return Err(RelationshipStoreError::InvalidDocumentPublication);
    }
    let document = crate::documents::replace_relationship_document_in_transaction(
        write,
        &descriptor,
        publication.expected_document_revision(),
        publication.heads(),
        publication.bytes(),
    )?;
    let mut reservation = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(reservation_key.as_slice())?
        .map(|value| reservation::decode(value.value()))
        .transpose()?
        .ok_or(RelationshipStoreError::MissingPeerReservation)?;
    let materialized = reservation.materialize()?;
    let mut account_usage = read_account_usage(write, local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    apply_authored_document_usage(
        &mut account_usage,
        &mut directory_usage,
        previous_metrics,
        next_metrics,
        baseline.as_ref().map_or(0, |document| document.bytes.len()),
        document.bytes.len(),
        materialized,
    )?;
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .insert(
            reservation_key.as_slice(),
            reservation::encode(&reservation)?.as_slice(),
        )?;
    persist_peer_usage(
        write,
        &account_usage,
        &directory_usage,
        descriptor.id_body.peer_account,
    )?;
    let document =
        super::prune::prune_pair_in_write(write, local_account, descriptor.id_body.peer_account)?
            .unwrap_or(document);
    Ok(AuthoredRelationshipPublication {
        target_event_id,
        document,
    })
}

fn validate_authored_lane_authority(
    local_account: AccountId,
    target_event_id: RelationshipEventId,
    verified_lane: &RelationshipLaneReduction,
    records: &[RelationshipDocumentRecord],
) -> Result<(), RelationshipStoreError> {
    let selector = verified_lane.selector();
    if selector.event_account != local_account
        || !verified_lane.effective_freezes().is_empty()
        || !verified_lane.verified_freeze_openings().is_empty()
        || !verified_lane
            .accepted()
            .iter()
            .any(|event| event.unsigned.event_id == target_event_id)
    {
        return Err(RelationshipStoreError::InvalidDocumentPublication);
    }
    let verified = event_map(verified_lane.verified_events());
    let mut saw_target = false;
    for record in records {
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        let event_id = record
            .event_id
            .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        if event.unsigned.event_id != event_id || verified.get(&event_id).copied() != Some(&event) {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        saw_target |= event_id == target_event_id;
    }
    if !saw_target {
        return Err(RelationshipStoreError::InvalidDocumentPublication);
    }
    Ok(())
}

fn validate_staged_governance(
    store: &Store,
    staging: &RelationshipStaging,
    verified_lane: &RelationshipLaneReduction,
    event_account: AccountId,
) -> Result<hub_core::manifest::DeviceManifest, RelationshipStoreError> {
    if staging.governance.is_empty() {
        let read = store.database().begin_read()?;
        let peer = crate::peer_governance::pair_snapshot_in_read(
            &read,
            staging.local_account,
            event_account,
        )
        .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?
        .ok_or(RelationshipStoreError::PeerGovernanceUnavailable)?;
        if peer.frontier.refresh_required {
            return Err(RelationshipStoreError::PeerGovernanceUnavailable);
        }
        let complete = validate_complete_governance(event_account, &peer.operations)
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
        if complete.reduction().governance_heads != verified_lane.governance_heads() {
            return Err(RelationshipStoreError::InvalidStagingAuthority);
        }
        return complete
            .reduction()
            .manifest
            .clone()
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority);
    }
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
    events: &[SignedRelationshipEvent],
) -> BTreeMap<RelationshipEventId, &SignedRelationshipEvent> {
    events
        .iter()
        .map(|event| (event.unsigned.event_id, event))
        .collect()
}

fn stage_in_write(
    write: &WriteTransaction,
    staging: &RelationshipStaging,
    admission: Option<&super::admission::CheckedRelationshipGrowthAdmission>,
) -> Result<RelationshipStagingDisposition, RelationshipStoreError> {
    // L11: an event of a retired incarnation is acknowledged and dropped, as a refused
    // stranger's is, so the peer's outbox drains and nothing of it is kept.
    let proof_events = staging
        .proof
        .active
        .as_ref()
        .map(|proof| proof.events.as_slice())
        .or_else(|| {
            staging
                .proof
                .frozen
                .as_ref()
                .map(|proof| proof.events.as_slice())
        })
        .unwrap_or_default();
    if let Some(target) = proof_events
        .iter()
        .find(|event| event.unsigned.event_id == staging.target_event_id)
        && super::retired_set::peer_set_in_write(
            write,
            staging.local_account,
            staging.relationship_descriptor.peer_account,
        )?
        .contains(&target.unsigned.id_body.incarnation())
    {
        return Ok(RelationshipStagingDisposition::Muted);
    }
    super::admission::require_growth_in_write(
        write,
        staging.local_account,
        staging.relationship_descriptor.peer_account,
        None,
        admission,
    )?;
    let staging_bytes = super::codec::encode_row(staging)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let document_id =
        hub_core::document::derive_relationship_document_id(&staging.relationship_descriptor)
            .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let proof_hash = derive_relationship_proof_hash(&staging.proof)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let marker = RelationshipPublication {
        version: WireVersion::new(),
        local_account: staging.local_account,
        packet_id: staging.packet_id,
        delivery_id: staging.delivery_id,
        delivery_revision: staging.delivery_revision,
        target_event_id: staging.target_event_id,
        document_id,
        proof_hash,
        state: RelationshipPublicationState::STAGED,
        published_document_revision: 0,
        first_waited_at_ms: 0,
        completed_refresh_attempts: 0,
        last_counted_refresh_day: 0,
    };
    let marker_bytes = super::codec::encode_row(&marker)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let packet_key = keys::publication_key(staging.local_account, staging.packet_id);

    reject_existing_packet_rows(write, packet_key.as_slice(), &marker, staging)?;

    let reservation_key = keys::reservation_key(staging.local_account, document_id);
    let mut account_usage = read_account_usage(write, staging.local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    let (mut reservation, created_peer_reservation) = {
        let table = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
        match table.get(reservation_key.as_slice())? {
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
                RelationshipPeerReservation::reserved(
                    staging.local_account,
                    document_id,
                    staging.relationship_descriptor.clone(),
                ),
                true,
            ),
        }
    };
    if created_peer_reservation {
        let documents = write.open_table(schema::DOCUMENTS)?;
        if account_document_count(staging.local_account, &documents)?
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
    let event_publication = RelationshipEventPublication {
        version: WireVersion::new(),
        local_account: staging.local_account,
        target_event_id: staging.target_event_id,
        first_packet_id: staging.packet_id,
    };
    let event_bytes = encode_canonical_body(&event_publication)
        .map_err(|_| RelationshipStoreError::InvalidStagingAuthority)?;
    let created_event_publication = {
        let table = write.open_table(schema::RELATIONSHIP_EVENT_PUBLICATION)?;
        match table.get(event_key.as_slice())? {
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
    reservation.increment_publication_gate()?;
    let target = staging
        .records
        .as_slice()
        .iter()
        .find(|record| {
            record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
                && record.event_id == Some(staging.target_event_id)
        })
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    decode_canonical_body::<SignedRelationshipEvent>(target.value.as_slice())
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;

    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .insert(
            reservation_key.as_slice(),
            reservation::encode(&reservation)?.as_slice(),
        )?;
    write
        .open_table(schema::RELATIONSHIP_PUBLICATION)?
        .insert(packet_key.as_slice(), marker_bytes.as_slice())?;
    write
        .open_table(schema::RELATIONSHIP_STAGING)?
        .insert(packet_key.as_slice(), staging_bytes.as_slice())?;
    if created_event_publication {
        write
            .open_table(schema::RELATIONSHIP_EVENT_PUBLICATION)?
            .insert(event_key.as_slice(), event_bytes.as_slice())?;
    }
    let mut receipt_witness = vec![if created_event_publication { 0 } else { 1 }];
    receipt_witness.extend_from_slice(if created_event_publication {
        event_key.as_slice()
    } else {
        packet_key.as_slice()
    });
    crate::inbox::retention::pin_receipt(write, staging.packet_id, &receipt_witness)
        .map_err(|error| RelationshipStoreError::Inbox(Box::new(error)))?;
    persist_peer_usage(
        write,
        &account_usage,
        &directory_usage,
        reservation.descriptor.peer_account,
    )?;
    Ok(RelationshipStagingDisposition::Staged)
}

fn capacity_disposition(
    write: &WriteTransaction,
    mut reservation: RelationshipPeerReservation,
    created_peer_reservation: bool,
    local_account: AccountId,
) -> Result<RelationshipStagingDisposition, RelationshipStoreError> {
    if created_peer_reservation {
        return Ok(RelationshipStagingDisposition::Muted);
    }
    if !reservation.install_relationship_capacity_hold()? {
        return Ok(RelationshipStagingDisposition::Held);
    }
    let key = keys::reservation_key(local_account, reservation.document_id);
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .insert(
            key.as_slice(),
            reservation::encode(&reservation)?.as_slice(),
        )?;
    Ok(RelationshipStagingDisposition::Held)
}

fn reject_existing_packet_rows(
    write: &WriteTransaction,
    key: &[u8],
    marker: &RelationshipPublication,
    staging: &RelationshipStaging,
) -> Result<(), RelationshipStoreError> {
    let markers = write.open_table(schema::RELATIONSHIP_PUBLICATION)?;
    let stages = write.open_table(schema::RELATIONSHIP_STAGING)?;
    let existing_marker = markers
        .get(key)?
        .map(|value| super::codec::decode_row::<RelationshipPublication>(value.value()))
        .transpose()
        .map_err(|_| RelationshipStoreError::Corrupt("relationship publication is invalid"))?;
    let existing_staging = stages
        .get(key)?
        .map(|value| super::codec::decode_row::<RelationshipStaging>(value.value()))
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
) -> Result<RelationshipEventPublication, RelationshipStoreError> {
    let value = decode_canonical_body::<RelationshipEventPublication>(bytes).map_err(|_| {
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

/// F9: keeps the active-publication byte total in step when a marker's encoded row grows or
/// shrinks as its waiting fields change.
fn apply_marker_bytes_delta(
    account: &mut crate::repository_usage::RelationshipUsage,
    directory: &mut crate::repository_usage::RelationshipDirectoryUsage,
    new_len: usize,
    old_len: usize,
) -> Result<(), RelationshipStoreError> {
    let new_len =
        u64::try_from(new_len).map_err(|_| RelationshipStoreError::PublicationQuotaExceeded)?;
    let old_len =
        u64::try_from(old_len).map_err(|_| RelationshipStoreError::PublicationQuotaExceeded)?;
    if new_len >= old_len {
        let add = new_len - old_len;
        account.active_publication_bytes = account
            .active_publication_bytes
            .checked_add(add)
            .filter(|bytes| *bytes <= MAX_ACTIVE_PUBLICATION_BYTES_PER_ACCOUNT)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
        directory.active_publication_bytes = directory
            .active_publication_bytes
            .checked_add(add)
            .filter(|bytes| *bytes <= MAX_ACTIVE_PUBLICATION_BYTES_PER_DIRECTORY)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    } else {
        let sub = old_len - new_len;
        account.active_publication_bytes = account
            .active_publication_bytes
            .checked_sub(sub)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
        directory.active_publication_bytes = directory
            .active_publication_bytes
            .checked_sub(sub)
            .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    }
    Ok(())
}

fn add_publication_usage(
    account: &mut crate::repository_usage::RelationshipUsage,
    directory: &mut crate::repository_usage::RelationshipDirectoryUsage,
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
    account: &mut crate::repository_usage::RelationshipUsage,
    directory: &mut crate::repository_usage::RelationshipDirectoryUsage,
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

#[allow(clippy::too_many_arguments)]
fn apply_document_publication_usage(
    account: &mut crate::repository_usage::RelationshipUsage,
    directory: &mut crate::repository_usage::RelationshipDirectoryUsage,
    previous_metrics: PersistedDocumentMetrics,
    next_metrics: PersistedDocumentMetrics,
    previous_saved_bytes: usize,
    next_saved_bytes: usize,
    materialized: bool,
    previous_marker_bytes: usize,
    next_marker_bytes: usize,
    staging_bytes: usize,
) -> Result<(), RelationshipStoreError> {
    let record_delta = next_metrics
        .record_count
        .checked_sub(previous_metrics.record_count)
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    let previous_saved_bytes = u64::try_from(previous_saved_bytes)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let next_saved_bytes = u64::try_from(next_saved_bytes)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let previous_marker_bytes = u64::try_from(previous_marker_bytes)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let next_marker_bytes = u64::try_from(next_marker_bytes)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let staging_bytes = u64::try_from(staging_bytes)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;

    account.record_count = account
        .record_count
        .checked_add(record_delta)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    directory.record_count = directory
        .record_count
        .checked_add(record_delta)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    if materialized {
        account.materialized_document_count = account
            .materialized_document_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
        directory.materialized_document_count = directory
            .materialized_document_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    }
    account.saved_document_bytes = account
        .saved_document_bytes
        .checked_sub(previous_saved_bytes)
        .and_then(|bytes| bytes.checked_add(next_saved_bytes))
        .filter(|bytes| *bytes <= MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    directory.saved_document_bytes = directory
        .saved_document_bytes
        .checked_sub(previous_saved_bytes)
        .and_then(|bytes| bytes.checked_add(next_saved_bytes))
        .filter(|bytes| *bytes <= MAX_RELATIONSHIP_SAVED_BYTES_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    account.active_publication_bytes = account
        .active_publication_bytes
        .checked_sub(previous_marker_bytes)
        .and_then(|bytes| bytes.checked_add(next_marker_bytes))
        .filter(|bytes| *bytes <= MAX_ACTIVE_PUBLICATION_BYTES_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    directory.active_publication_bytes = directory
        .active_publication_bytes
        .checked_sub(previous_marker_bytes)
        .and_then(|bytes| bytes.checked_add(next_marker_bytes))
        .filter(|bytes| *bytes <= MAX_ACTIVE_PUBLICATION_BYTES_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::PublicationQuotaExceeded)?;
    account.staging_count = account
        .staging_count
        .checked_sub(1)
        .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
    directory.staging_count = directory
        .staging_count
        .checked_sub(1)
        .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
    account.staging_bytes = account
        .staging_bytes
        .checked_sub(staging_bytes)
        .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
    directory.staging_bytes = directory
        .staging_bytes
        .checked_sub(staging_bytes)
        .ok_or(RelationshipStoreError::StagingQuotaExceeded)?;
    Ok(())
}

fn apply_authored_document_usage(
    account: &mut crate::repository_usage::RelationshipUsage,
    directory: &mut crate::repository_usage::RelationshipDirectoryUsage,
    previous_metrics: PersistedDocumentMetrics,
    next_metrics: PersistedDocumentMetrics,
    previous_saved_bytes: usize,
    next_saved_bytes: usize,
    materialized: bool,
) -> Result<(), RelationshipStoreError> {
    let record_delta = next_metrics
        .record_count
        .checked_sub(previous_metrics.record_count)
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    let previous_saved_bytes = u64::try_from(previous_saved_bytes)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let next_saved_bytes = u64::try_from(next_saved_bytes)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    account.record_count = account
        .record_count
        .checked_add(record_delta)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    directory.record_count = directory
        .record_count
        .checked_add(record_delta)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    if materialized {
        account.materialized_document_count = account
            .materialized_document_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
        directory.materialized_document_count = directory
            .materialized_document_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    }
    account.saved_document_bytes = account
        .saved_document_bytes
        .checked_sub(previous_saved_bytes)
        .and_then(|bytes| bytes.checked_add(next_saved_bytes))
        .filter(|bytes| *bytes <= MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    directory.saved_document_bytes = directory
        .saved_document_bytes
        .checked_sub(previous_saved_bytes)
        .and_then(|bytes| bytes.checked_add(next_saved_bytes))
        .filter(|bytes| *bytes <= MAX_RELATIONSHIP_SAVED_BYTES_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    Ok(())
}

fn persisted_metrics(
    metrics: ValidatedDocumentMetrics,
) -> Result<PersistedDocumentMetrics, RelationshipStoreError> {
    let persisted = PersistedDocumentMetrics {
        record_count: u64::try_from(metrics.change_count)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
        event_count: u64::try_from(metrics.event_count)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
        event_bytes: u64::try_from(metrics.event_bytes)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
        freeze_count: u64::try_from(metrics.freeze_count)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
        freeze_bytes: u64::try_from(metrics.freeze_bytes)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
    };
    if persisted.event_count.checked_add(persisted.freeze_count) != Some(persisted.record_count)
        || persisted.event_count > super::repository::MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT
        || persisted.event_bytes > super::repository::MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT
        || persisted.freeze_bytes > MAX_RELATIONSHIP_FREEZE_BYTES_PER_DOCUMENT
    {
        return Err(RelationshipStoreError::InvalidDocumentPublication);
    }
    Ok(persisted)
}

pub(super) fn audit_publications(
    read: &redb::ReadTransaction,
    reservations: &BTreeMap<(AccountId, DocumentId), RelationshipPeerReservation>,
    account_usage: &mut BTreeMap<AccountId, crate::repository_usage::RelationshipUsage>,
    directory_usage: &mut crate::repository_usage::RelationshipDirectoryUsage,
) -> Result<BTreeSet<(AccountId, DocumentId)>, RelationshipStoreError> {
    let marker_table = read.open_table(schema::RELATIONSHIP_PUBLICATION)?;
    let staging_table = read.open_table(schema::RELATIONSHIP_STAGING)?;
    let event_table = read.open_table(schema::RELATIONSHIP_EVENT_PUBLICATION)?;
    if marker_table.len()? > u64::from(MAX_ACTIVE_PUBLICATIONS_PER_DIRECTORY)
        || staging_table.len()? > u64::from(MAX_STAGING_ROWS_PER_DIRECTORY)
        || event_table.len()? > super::repository::MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship publication directory row quota exceeded",
        ));
    }

    let mut stages = BTreeMap::new();
    for entry in staging_table.iter()? {
        let (key, value) = entry?;
        let decoded_key = keys::decode_publication_key(key.value())?;
        let stage = super::codec::decode_row::<RelationshipStaging>(value.value())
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
    for entry in event_table.iter()? {
        let (key, value) = entry?;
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
            .or_insert_with(|| crate::repository_usage::RelationshipUsage::zero(local_account));
        add_event_publication_usage(usage, directory_usage, value.value().len())?;
    }

    let mut documents = BTreeSet::new();
    let mut gate_counts = BTreeMap::<(AccountId, DocumentId), u32>::new();
    for entry in marker_table.iter()? {
        let (key, value) = entry?;
        let (local_account, packet_id) = keys::decode_publication_key(key.value())?;
        let marker =
            super::codec::decode_row::<RelationshipPublication>(value.value()).map_err(|_| {
                RelationshipStoreError::Corrupt("relationship publication marker is invalid")
            })?;
        marker.validate_shape().map_err(|_| {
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
        let staging_bytes = if marker.state == RelationshipPublicationState::STAGED {
            let (stage, bytes) = stage.ok_or(RelationshipStoreError::Corrupt(
                "staged relationship publication has no staging row",
            ))?;
            let document_id =
                hub_core::document::derive_relationship_document_id(&stage.relationship_descriptor)
                    .map_err(|_| {
                        RelationshipStoreError::Corrupt("staging descriptor is invalid")
                    })?;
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
            let descriptor = RelationshipDocumentDescriptor::new(reservation.descriptor.clone())?;
            let document = load_relationship_document_in_read(read, &descriptor)?.ok_or(
                RelationshipStoreError::Corrupt("published relationship document is missing"),
            )?;
            if marker.published_document_revision > document.revision
                || !event_publications.contains(&(local_account, marker.target_event_id))
                || !document_contains_event(&descriptor, &document, marker.target_event_id)?
            {
                return Err(RelationshipStoreError::Corrupt(
                    "published relationship marker evidence is incomplete",
                ));
            }
            None
        };
        let usage = account_usage
            .entry(local_account)
            .or_insert_with(|| crate::repository_usage::RelationshipUsage::zero(local_account));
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
        if reservation.hold.is_some() {
            documents.insert(*key);
        }
    }
    Ok(documents)
}

/// Decodes one committed proof reference for bounded retention-index backfill.
pub(crate) fn receipt_pin_for_publication_row(
    key: &[u8],
    value: &[u8],
    event: bool,
) -> Result<PacketId, RelationshipStoreError> {
    if event {
        let (local, event) = keys::decode_event_key(key)?;
        Ok(decode_event_publication(key, value, local, event)?.first_packet_id)
    } else {
        let (local, packet) = keys::decode_publication_key(key)?;
        let marker = super::codec::decode_row::<RelationshipPublication>(value)
            .map_err(|_| RelationshipStoreError::Corrupt("publication receipt pin marker"))?;
        marker
            .validate_shape()
            .map_err(|_| RelationshipStoreError::Corrupt("publication receipt pin shape"))?;
        if marker.local_account != local || marker.packet_id != packet {
            return Err(RelationshipStoreError::Corrupt(
                "publication receipt pin selector",
            ));
        }
        Ok(packet)
    }
}

#[cfg(test)]
mod saved_bytes_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Lifetime caps audit 2026-11-29 (L9): a history past the old fixed 8 GiB total still
    /// saves; only the derived structural sum, which every per-document bound stays under,
    /// refuses.
    #[test]
    fn saved_relationship_bytes_past_the_old_eight_gib_still_save() {
        let old_wall = 8 * 1024 * 1024 * 1024_u64;
        let mut account =
            crate::repository_usage::RelationshipUsage::zero(AccountId::from_bytes([3; 32]));
        let mut directory = crate::repository_usage::RelationshipDirectoryUsage::default();
        account.saved_document_bytes = old_wall;
        directory.saved_document_bytes = 2 * old_wall;
        let document = crate::documents::MAX_DOCUMENT_BYTES;
        apply_authored_document_usage(
            &mut account,
            &mut directory,
            PersistedDocumentMetrics::default(),
            PersistedDocumentMetrics::default(),
            0,
            document,
            false,
        )
        .unwrap();
        assert_eq!(account.saved_document_bytes, old_wall + document as u64);
        // L11: the account's live rows only (friend slots and the stranger window); a retired
        // pair's document is deleted.
        assert_eq!(
            MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT,
            20_480 * document as u64
        );
        account.saved_document_bytes = MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT;
        assert!(matches!(
            apply_authored_document_usage(
                &mut account,
                &mut directory,
                PersistedDocumentMetrics::default(),
                PersistedDocumentMetrics::default(),
                0,
                1,
                false,
            ),
            Err(RelationshipStoreError::DocumentQuotaExceeded)
        ));
    }
}

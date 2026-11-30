use std::collections::BTreeMap;

use hub_core::{
    device_catalog::CatalogEntry,
    document::RelationshipDocumentIdBody,
    ids::{AccountId, DocumentId},
    relationship_store::RelationshipPeerHold,
    wire::WireVersion,
};
use redb::ReadableTable;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{StoreError, documents::account_document_count, schema};

#[cfg(any(test, feature = "test-support"))]
use super::repository::persist_peer_usage;
use super::{
    RelationshipStoreError, keys,
    repository::{
        MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS, apply_usage_delta, persist_usage,
        read_account_usage, read_directory_usage,
    },
};

pub(super) const RESERVATION_QUOTA_BYTES: u64 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RelationshipPeerReservationState(u16);

impl RelationshipPeerReservationState {
    pub(super) const RESERVED: Self = Self(1);
    pub(super) const MATERIALIZED: Self = Self(2);
    pub(super) const RETIRED_RESERVED: Self = Self(3);
    pub(super) const RETIRED_MATERIALIZED: Self = Self(4);
}

impl Serialize for RelationshipPeerReservationState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RelationshipPeerReservationState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match u16::deserialize(deserializer)? {
            1 => Ok(Self::RESERVED),
            2 => Ok(Self::MATERIALIZED),
            3 => Ok(Self::RETIRED_RESERVED),
            4 => Ok(Self::RETIRED_MATERIALIZED),
            value => Err(de::Error::custom(format_args!(
                "unknown relationship peer reservation state {value}"
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RelationshipPeerReservation {
    pub(super) version: WireVersion,
    pub(super) local_account: AccountId,
    pub(crate) document_id: DocumentId,
    pub(crate) descriptor: RelationshipDocumentIdBody,
    pub(super) state: RelationshipPeerReservationState,
    pub(crate) publication_gate_count: u32,
    pub(crate) hold: Option<RelationshipPeerHold>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RelationshipReservationReadSnapshot {
    pub(crate) local_account: AccountId,
    pub(crate) document_id: DocumentId,
    pub(crate) descriptor: RelationshipDocumentIdBody,
    pub(crate) materialized: bool,
    pub(crate) retired: bool,
    pub(crate) publication_gate_count: u32,
    pub(crate) hold: Option<RelationshipPeerHold>,
}

pub(crate) fn account_snapshot_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
) -> Result<Vec<RelationshipReservationReadSnapshot>, RelationshipStoreError> {
    let table = read.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
    let start = keys::reservation_key(local_account, DocumentId::from_bytes([0; 32]));
    let end = keys::reservation_key(local_account, DocumentId::from_bytes([0xff; 32]));
    let mut snapshots = Vec::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let (key_account, key_document) = keys::decode_reservation_key(key.value())?;
        let reservation = decode(value.value())?;
        if key_account != local_account
            || reservation.local_account != key_account
            || reservation.document_id != key_document
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship reservation snapshot key mismatches value",
            ));
        }
        let materialized = reservation.is_materialized();
        let retired = reservation.is_retired();
        snapshots.push(RelationshipReservationReadSnapshot {
            local_account,
            document_id: reservation.document_id,
            descriptor: reservation.descriptor,
            materialized,
            retired,
            publication_gate_count: reservation.publication_gate_count,
            hold: reservation.hold,
        });
        if snapshots.len() > super::retirement::MAX_RETAINED_RELATIONSHIP_PEERS {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
    }
    Ok(snapshots)
}

pub(crate) fn account_snapshot_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
) -> Result<Vec<RelationshipReservationReadSnapshot>, RelationshipStoreError> {
    let table = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
    account_snapshot_from_table(&table, local_account)
}

pub(crate) fn reserve_pairing_catalog_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    entries: &[CatalogEntry],
) -> Result<(), RelationshipStoreError> {
    let mut requested = BTreeMap::new();
    let mut requested_peers = std::collections::BTreeSet::new();
    for entry in entries {
        let Some(descriptor) = entry.descriptor.relationship.as_ref() else {
            continue;
        };
        if descriptor.owner_account != local_account
            || hub_core::document::derive_relationship_document_id(descriptor).ok()
                != Some(entry.document_id)
            || !requested_peers.insert(descriptor.peer_account)
            || requested
                .insert(entry.document_id, descriptor.clone())
                .is_some()
        {
            return Err(RelationshipStoreError::PairingCatalogMismatch);
        }
    }

    let existing = account_snapshot_in_write(write, local_account)?;
    for reservation in &existing {
        if requested.get(&reservation.document_id) != Some(&reservation.descriptor) {
            return Err(RelationshipStoreError::PairingCatalogMismatch);
        }
    }
    let existing = existing
        .into_iter()
        .map(|reservation| reservation.document_id)
        .collect::<std::collections::BTreeSet<_>>();
    let additions = requested
        .into_iter()
        .filter(|(document_id, _)| !existing.contains(document_id))
        .collect::<Vec<_>>();
    if additions.is_empty() {
        return Ok(());
    }

    let documents = write.open_table(schema::DOCUMENTS)?;
    if account_document_count(local_account, &documents)? > MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS
    {
        return Err(RelationshipStoreError::AccountDocumentReserveUnavailable);
    }
    drop(documents);

    let mut account_usage = read_account_usage(write, local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    let mut peers = Vec::new();
    let encoded = additions
        .into_iter()
        .map(|(document_id, descriptor)| {
            apply_usage_delta(write, &mut account_usage, &mut directory_usage, 0, 0, true)?;
            peers.push(descriptor.peer_account);
            let reservation =
                RelationshipPeerReservation::reserved(local_account, document_id, descriptor);
            Ok((document_id, encode(&reservation)?))
        })
        .collect::<Result<Vec<_>, RelationshipStoreError>>()?;
    {
        let mut reservations = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
        for (document_id, value) in encoded {
            reservations.insert(
                keys::reservation_key(local_account, document_id).as_slice(),
                value.as_slice(),
            )?;
        }
    }
    persist_usage(write, &account_usage, &directory_usage)?;
    for peer in peers {
        crate::account_evidence::touch_peer_in_write(write, local_account, peer)?;
    }
    Ok(())
}

/// R-SYNC-6: reserves, beside the ones this device holds, every relationship of `local_account`
/// a sibling's catalog names, before the pass refreshes those peers' governance. The peers are
/// then relationship peers here too: their governance draws on the relationship budget, never
/// the room one, and their documents commit into the reservation as at pairing. Entries that do
/// not name one of the account's relationships are left out; past the relationship cap the rest
/// stay unreserved.
pub(crate) fn reserve_sibling_catalog_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    entries: &[CatalogEntry],
    admission: Option<&super::PreparedRelationshipCatalogGrowthAdmission>,
) -> Result<(), RelationshipStoreError> {
    if let Some(proof) = admission {
        proof.check_in_write(write, local_account, entries)?;
    }
    let existing = account_snapshot_in_write(write, local_account)?
        .into_iter()
        .map(|reservation| reservation.document_id)
        .collect::<std::collections::BTreeSet<_>>();
    let additions = entries
        .iter()
        .filter_map(|entry| {
            let descriptor = entry.descriptor.relationship.as_ref()?;
            (descriptor.owner_account == local_account
                && hub_core::document::derive_relationship_document_id(descriptor).ok()
                    == Some(entry.document_id)
                && !existing.contains(&entry.document_id))
            .then(|| (entry.document_id, descriptor.clone()))
        })
        .collect::<Vec<_>>();
    if additions.is_empty() {
        return Ok(());
    }
    let documents = write.open_table(schema::DOCUMENTS)?;
    if account_document_count(local_account, &documents)? > MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS
    {
        return Err(RelationshipStoreError::AccountDocumentReserveUnavailable);
    }
    drop(documents);

    let mut account_usage = read_account_usage(write, local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    if admission.is_none()
        && (account_usage.peer_reservation_count as usize).saturating_add(additions.len())
            > hub_core::limits::MAX_RELATIONSHIP_PEERS
    {
        return Err(RelationshipStoreError::SnapshotSizeQuota);
    }
    let mut inserted_peers = Vec::new();
    {
        let mut reservations = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
        for (document_id, descriptor) in additions {
            let (mut account, mut directory) = (account_usage.clone(), directory_usage.clone());
            if apply_usage_delta(write, &mut account, &mut directory, 0, 0, true).is_err() {
                break;
            }
            let peer = descriptor.peer_account;
            let reservation =
                RelationshipPeerReservation::reserved(local_account, document_id, descriptor);
            reservations.insert(
                keys::reservation_key(local_account, document_id).as_slice(),
                encode(&reservation)?.as_slice(),
            )?;
            inserted_peers.push(peer);
            (account_usage, directory_usage) = (account, directory);
        }
    }
    persist_usage(write, &account_usage, &directory_usage)?;
    for peer in inserted_peers {
        crate::account_evidence::touch_peer_in_write(write, local_account, peer)?;
    }
    Ok(())
}

/// `local_account`'s relationship document id for `peer_account`, as every relationship
/// reservation of the pair names it.
fn relationship_document_id(
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<DocumentId, RelationshipStoreError> {
    hub_core::document::derive_relationship_document_id(&RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    })
    .map_err(|_| {
        RelationshipStoreError::Store(StoreError::Corrupt(
            "relationship document descriptor is invalid",
        ))
    })
}

/// `local_account`'s durable publication gate count for `peer_account`: non-zero while a
/// relationship publication for the pair is staged and its own account view is not published.
pub(crate) fn publication_gate_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<u32, RelationshipStoreError> {
    let document_id = relationship_document_id(local_account, peer_account)?;
    let Some(value) = read
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(keys::reservation_key(local_account, document_id).as_slice())?
    else {
        return Ok(0);
    };
    let reservation = decode(value.value())?;
    Ok(
        if reservation.local_account == local_account
            && reservation.descriptor.peer_account == peer_account
        {
            reservation.publication_gate_count
        } else {
            0
        },
    )
}

/// [`publication_gate_in_read`] inside a write transaction.
pub(crate) fn publication_gate_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<u32, RelationshipStoreError> {
    let document_id = relationship_document_id(local_account, peer_account)?;
    let table = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
    let Some(value) = table.get(keys::reservation_key(local_account, document_id).as_slice())?
    else {
        return Ok(0);
    };
    let reservation = decode(value.value())?;
    Ok(
        if reservation.local_account == local_account
            && reservation.descriptor.peer_account == peer_account
        {
            reservation.publication_gate_count
        } else {
            0
        },
    )
}

/// Whether `local_account` holds a relationship reservation for `peer_account`: what makes the
/// peer's governance account-view evidence and keeps it off the room budget (R-SYNC-4).
pub(crate) fn peer_reserved_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError> {
    peer_reserved_in_table(
        &read.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?,
        local_account,
        peer_account,
    )
}

/// Whether `local_account` holds an unretired reservation for `peer_account`.
pub(crate) fn peer_live_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError> {
    let Ok(document_id) =
        hub_core::document::derive_relationship_document_id(&RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: local_account,
            peer_account,
            generation: 1,
        })
    else {
        return Ok(false);
    };
    let table = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
    let Some(row) = table.get(keys::reservation_key(local_account, document_id).as_slice())? else {
        return Ok(false);
    };
    let row = decode(row.value())
        .map_err(|_| StoreError::Corrupt("relationship reservation is invalid"))?;
    Ok(!row.is_retired())
}

/// [`peer_reserved_in_read`] inside a write transaction.
pub(crate) fn peer_reserved_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError> {
    peer_reserved_in_table(
        &write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?,
        local_account,
        peer_account,
    )
}

pub(crate) fn peer_reserved_in_table<T>(
    table: &T,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError>
where
    T: redb::ReadableTable<&'static [u8], &'static [u8]>,
{
    let Ok(document_id) =
        hub_core::document::derive_relationship_document_id(&RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: local_account,
            peer_account,
            generation: 1,
        })
    else {
        return Ok(false);
    };
    Ok(table
        .get(keys::reservation_key(local_account, document_id).as_slice())?
        .is_some())
}

pub(crate) fn is_materialized_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    document_id: DocumentId,
    expected: &RelationshipDocumentIdBody,
) -> Result<bool, StoreError> {
    let reservation = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(keys::reservation_key(local_account, document_id).as_slice())?
        .map(|value| decode(value.value()))
        .transpose()
        .map_err(|_| StoreError::Corrupt("relationship reservation is invalid"))?;
    Ok(reservation.is_some_and(|reservation| {
        reservation.local_account == local_account
            && reservation.document_id == document_id
            && reservation.descriptor == *expected
            && reservation.is_materialized()
    }))
}

/// Installs `local_account`'s reservation for `peer_account`, not yet materialized, with its
/// usage, as a reservation is written: the smallest relationship that makes the peer
/// account-view evidence.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn install_reserved_for_test(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) {
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    };
    let document_id = hub_core::document::derive_relationship_document_id(&descriptor).unwrap();
    let peer_account = descriptor.peer_account;
    let reservation = RelationshipPeerReservation::reserved(local_account, document_id, descriptor);
    let mut account_usage = read_account_usage(write, local_account).unwrap();
    let mut directory_usage = read_directory_usage(write).unwrap();
    apply_usage_delta(write, &mut account_usage, &mut directory_usage, 0, 0, true).unwrap();
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .unwrap()
        .insert(
            keys::reservation_key(local_account, document_id).as_slice(),
            encode(&reservation).unwrap().as_slice(),
        )
        .unwrap();
    persist_peer_usage(write, &account_usage, &directory_usage, peer_account).unwrap();
}

/// Test-only: holds one publication gate on the pair, as a staged relationship publication does.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn hold_publication_gate_for_test(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) {
    let document_id = relationship_document_id(local_account, peer_account).unwrap();
    let key = keys::reservation_key(local_account, document_id);
    let mut table = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .unwrap();
    let bytes = table
        .get(key.as_slice())
        .unwrap()
        .expect("the pair has a reservation")
        .value()
        .to_vec();
    let mut reservation = decode(&bytes).unwrap();
    reservation.increment_publication_gate().unwrap();
    table
        .insert(key.as_slice(), encode(&reservation).unwrap().as_slice())
        .unwrap();
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn install_materialized_for_test(
    write: &redb::WriteTransaction,
    descriptor: &RelationshipDocumentIdBody,
) {
    let document_id = hub_core::document::derive_relationship_document_id(descriptor).unwrap();
    let mut reservation = RelationshipPeerReservation::reserved(
        descriptor.owner_account,
        document_id,
        descriptor.clone(),
    );
    reservation.materialize().unwrap();
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .unwrap()
        .insert(
            keys::reservation_key(descriptor.owner_account, document_id).as_slice(),
            encode(&reservation).unwrap().as_slice(),
        )
        .unwrap();
    crate::account_evidence::touch_peer_in_write(
        write,
        descriptor.owner_account,
        descriptor.peer_account,
    )
    .unwrap();
}

fn account_snapshot_from_table<T>(
    table: &T,
    local_account: AccountId,
) -> Result<Vec<RelationshipReservationReadSnapshot>, RelationshipStoreError>
where
    T: redb::ReadableTable<&'static [u8], &'static [u8]>,
{
    let start = keys::reservation_key(local_account, DocumentId::from_bytes([0; 32]));
    let end = keys::reservation_key(local_account, DocumentId::from_bytes([0xff; 32]));
    let mut snapshots = Vec::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let (key_account, key_document) = keys::decode_reservation_key(key.value())?;
        let reservation = decode(value.value())?;
        if key_account != local_account
            || reservation.local_account != key_account
            || reservation.document_id != key_document
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship reservation snapshot key mismatches value",
            ));
        }
        let materialized = reservation.is_materialized();
        let retired = reservation.is_retired();
        snapshots.push(RelationshipReservationReadSnapshot {
            local_account,
            document_id: reservation.document_id,
            descriptor: reservation.descriptor,
            materialized,
            retired,
            publication_gate_count: reservation.publication_gate_count,
            hold: reservation.hold,
        });
        if snapshots.len() > super::retirement::MAX_RETAINED_RELATIONSHIP_PEERS {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
    }
    Ok(snapshots)
}

impl RelationshipPeerReservation {
    pub(super) fn reserved(
        local_account: AccountId,
        document_id: DocumentId,
        descriptor: RelationshipDocumentIdBody,
    ) -> Self {
        Self {
            version: WireVersion::new(),
            local_account,
            document_id,
            descriptor,
            state: RelationshipPeerReservationState::RESERVED,
            publication_gate_count: 0,
            hold: None,
        }
    }

    pub(super) fn validate(&self) -> Result<(), RelationshipStoreError> {
        if self.descriptor.owner_account != self.local_account
            || self.descriptor.validate_shape().is_err()
            || hub_core::document::derive_relationship_document_id(&self.descriptor).ok()
                != Some(self.document_id)
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship peer reservation descriptor is invalid",
            ));
        }
        if let Some(hold) = &self.hold
            && (hold.validate_shape().is_err()
                || hold.local_account != self.local_account
                || hold.document_id != self.document_id
                || hold.peer_account != self.descriptor.peer_account)
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship peer reservation hold is invalid",
            ));
        }
        Ok(())
    }

    pub(super) fn increment_publication_gate(&mut self) -> Result<(), RelationshipStoreError> {
        self.publication_gate_count = self
            .publication_gate_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::PublicationGateOverflow)?;
        self.validate()
    }

    pub(crate) fn decrement_publication_gate(&mut self) -> Result<(), RelationshipStoreError> {
        self.publication_gate_count = self
            .publication_gate_count
            .checked_sub(1)
            .ok_or(RelationshipStoreError::PublicationCasConflict)?;
        self.validate()
    }

    pub(crate) fn is_materialized(&self) -> bool {
        matches!(
            self.state,
            RelationshipPeerReservationState::MATERIALIZED
                | RelationshipPeerReservationState::RETIRED_MATERIALIZED
        )
    }

    pub(crate) fn is_retired(&self) -> bool {
        matches!(
            self.state,
            RelationshipPeerReservationState::RETIRED_RESERVED
                | RelationshipPeerReservationState::RETIRED_MATERIALIZED
        )
    }

    pub(super) fn set_retired(&mut self, retired: bool) {
        self.state = match (self.is_materialized(), retired) {
            (false, false) => RelationshipPeerReservationState::RESERVED,
            (true, false) => RelationshipPeerReservationState::MATERIALIZED,
            (false, true) => RelationshipPeerReservationState::RETIRED_RESERVED,
            (true, true) => RelationshipPeerReservationState::RETIRED_MATERIALIZED,
        };
    }

    pub(super) fn materialize(&mut self) -> Result<bool, RelationshipStoreError> {
        if self.is_materialized() {
            return Ok(false);
        }
        self.state = if self.is_retired() {
            RelationshipPeerReservationState::RETIRED_MATERIALIZED
        } else {
            RelationshipPeerReservationState::MATERIALIZED
        };
        self.validate()?;
        Ok(true)
    }

    pub(super) fn install_relationship_capacity_hold(
        &mut self,
    ) -> Result<bool, RelationshipStoreError> {
        self.install_hold(
            hub_core::relationship_store::RelationshipPeerHoldReason::RELATIONSHIP_CAPACITY,
        )
    }

    /// Never-brick R3: drops the hold once no publication of the pair is in flight; a hold
    /// only guards in-flight work, so it never outlives it. True when one was dropped.
    pub(crate) fn release_settled_hold(&mut self) -> bool {
        if self.publication_gate_count != 0 || self.hold.is_none() {
            return false;
        }
        self.hold = None;
        true
    }

    pub(crate) fn install_hold(
        &mut self,
        reason: hub_core::relationship_store::RelationshipPeerHoldReason,
    ) -> Result<bool, RelationshipStoreError> {
        if self.hold.is_some() {
            return Ok(false);
        }
        self.hold = Some(
            RelationshipPeerHold::new(
                self.local_account,
                self.document_id,
                self.descriptor.peer_account,
                reason,
            )
            .map_err(|_| {
                RelationshipStoreError::Corrupt("relationship capacity hold is invalid")
            })?,
        );
        self.validate()?;
        Ok(true)
    }
}

pub(crate) fn encode(
    reservation: &RelationshipPeerReservation,
) -> Result<Vec<u8>, RelationshipStoreError> {
    reservation.validate()?;
    postcard::to_allocvec(reservation).map_err(|_| {
        RelationshipStoreError::Corrupt("relationship peer reservation encoding failed")
    })
}

pub(crate) fn decode(bytes: &[u8]) -> Result<RelationshipPeerReservation, RelationshipStoreError> {
    let (reservation, remainder) = postcard::take_from_bytes(bytes)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship peer reservation is invalid"))?;
    if !remainder.is_empty() || encode(&reservation)? != bytes {
        return Err(RelationshipStoreError::Corrupt(
            "relationship peer reservation is not canonical",
        ));
    }
    reservation.validate()?;
    Ok(reservation)
}

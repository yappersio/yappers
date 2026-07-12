use hub_core::{
    document_v2::RelationshipDocumentIdBodyV1,
    ids::{AccountId, DocumentId},
    relationship_store::{RelationshipPeerHoldV1, RelationshipPeerSafetyGateV1},
    wire::WireVersionV1,
};
use redb::ReadableTable;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{StoreError, schema};

use super::{RelationshipStoreError, keys};

pub(super) const RESERVATION_QUOTA_BYTES: u64 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RelationshipPeerReservationStateV1(u16);

impl RelationshipPeerReservationStateV1 {
    pub(super) const RESERVED: Self = Self(1);
    pub(super) const MATERIALIZED: Self = Self(2);
}

impl Serialize for RelationshipPeerReservationStateV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RelationshipPeerReservationStateV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match u16::deserialize(deserializer)? {
            1 => Ok(Self::RESERVED),
            2 => Ok(Self::MATERIALIZED),
            value => Err(de::Error::custom(format_args!(
                "unknown relationship peer reservation state {value}"
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RelationshipPeerReservationV1 {
    pub(super) version: WireVersionV1,
    pub(super) local_account: AccountId,
    pub(crate) document_id: DocumentId,
    pub(super) descriptor: RelationshipDocumentIdBodyV1,
    pub(super) state: RelationshipPeerReservationStateV1,
    pub(crate) publication_gate_count: u32,
    pub(super) hold: Option<RelationshipPeerHoldV1>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RelationshipReservationReadSnapshot {
    pub(crate) local_account: AccountId,
    pub(crate) document_id: DocumentId,
    pub(crate) descriptor: RelationshipDocumentIdBodyV1,
    pub(crate) materialized: bool,
    pub(crate) publication_gate_count: u32,
    pub(crate) hold: Option<RelationshipPeerHoldV1>,
}

pub(crate) fn account_snapshot_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
) -> Result<Vec<RelationshipReservationReadSnapshot>, RelationshipStoreError> {
    let table = read
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .map_err(StoreError::from)?;
    let start = keys::reservation_key(local_account, DocumentId::from_bytes([0; 32]));
    let end = keys::reservation_key(local_account, DocumentId::from_bytes([0xff; 32]));
    let mut snapshots = Vec::new();
    for entry in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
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
        snapshots.push(RelationshipReservationReadSnapshot {
            local_account,
            document_id: reservation.document_id,
            descriptor: reservation.descriptor,
            materialized,
            publication_gate_count: reservation.publication_gate_count,
            hold: reservation.hold,
        });
        if snapshots.len() > hub_core::limits::ACCOUNT_PEER_GOVERNANCE_FRONTIERS_V2 {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
    }
    Ok(snapshots)
}

pub(crate) fn account_snapshot_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
) -> Result<Vec<RelationshipReservationReadSnapshot>, RelationshipStoreError> {
    let table = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .map_err(StoreError::from)?;
    account_snapshot_from_table(&table, local_account)
}

pub(crate) fn is_materialized_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    document_id: DocumentId,
    expected: &RelationshipDocumentIdBodyV1,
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

#[cfg(test)]
pub(crate) fn install_materialized_for_test(
    write: &redb::WriteTransaction,
    descriptor: &RelationshipDocumentIdBodyV1,
) {
    let document_id = hub_core::document_v2::derive_relationship_document_id(descriptor).unwrap();
    let mut reservation = RelationshipPeerReservationV1::reserved(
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
    for entry in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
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
        snapshots.push(RelationshipReservationReadSnapshot {
            local_account,
            document_id: reservation.document_id,
            descriptor: reservation.descriptor,
            materialized,
            publication_gate_count: reservation.publication_gate_count,
            hold: reservation.hold,
        });
        if snapshots.len() > hub_core::limits::ACCOUNT_PEER_GOVERNANCE_FRONTIERS_V2 {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
    }
    Ok(snapshots)
}

impl RelationshipPeerReservationV1 {
    pub(super) fn reserved(
        local_account: AccountId,
        document_id: DocumentId,
        descriptor: RelationshipDocumentIdBodyV1,
    ) -> Self {
        Self {
            version: WireVersionV1::new(),
            local_account,
            document_id,
            descriptor,
            state: RelationshipPeerReservationStateV1::RESERVED,
            publication_gate_count: 0,
            hold: None,
        }
    }

    pub(super) fn validate(&self) -> Result<(), RelationshipStoreError> {
        if self.descriptor.owner_account != self.local_account
            || self.descriptor.validate_shape().is_err()
            || hub_core::document_v2::derive_relationship_document_id(&self.descriptor).ok()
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
        self.state == RelationshipPeerReservationStateV1::MATERIALIZED
    }

    pub(super) fn materialize(&mut self) -> Result<bool, RelationshipStoreError> {
        if self.is_materialized() {
            return Ok(false);
        }
        self.state = RelationshipPeerReservationStateV1::MATERIALIZED;
        self.validate()?;
        Ok(true)
    }

    pub(super) fn safety_gate(
        &self,
    ) -> Result<Option<RelationshipPeerSafetyGateV1>, RelationshipStoreError> {
        if self.publication_gate_count == 0 && self.hold.is_none() {
            return Ok(None);
        }
        RelationshipPeerSafetyGateV1::new(
            self.local_account,
            self.document_id,
            self.descriptor.peer_account,
            self.publication_gate_count,
            self.hold.clone(),
        )
        .map(Some)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship peer safety gate is invalid"))
    }

    pub(super) fn install_relationship_capacity_hold(
        &mut self,
    ) -> Result<bool, RelationshipStoreError> {
        self.install_hold(
            hub_core::relationship_store::RelationshipPeerHoldReasonV1::RELATIONSHIP_CAPACITY,
        )
    }

    pub(crate) fn install_hold(
        &mut self,
        reason: hub_core::relationship_store::RelationshipPeerHoldReasonV1,
    ) -> Result<bool, RelationshipStoreError> {
        if self.hold.is_some() {
            return Ok(false);
        }
        self.hold = Some(
            RelationshipPeerHoldV1::new(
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
    reservation: &RelationshipPeerReservationV1,
) -> Result<Vec<u8>, RelationshipStoreError> {
    reservation.validate()?;
    postcard::to_allocvec(reservation).map_err(|_| {
        RelationshipStoreError::Corrupt("relationship peer reservation encoding failed")
    })
}

pub(crate) fn decode(
    bytes: &[u8],
) -> Result<RelationshipPeerReservationV1, RelationshipStoreError> {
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

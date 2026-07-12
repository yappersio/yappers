use hub_core::wire::WireVersion;
use serde::{Deserialize, Serialize};

use hub_core::ids::AccountId;

use crate::StoreError;

pub(crate) const DIRECTORY_USAGE_KEY: [u8; 1] = [0];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RelationshipUsage {
    pub(crate) version: WireVersion,
    pub(crate) local_account: AccountId,
    pub(crate) event_count: u64,
    pub(crate) event_bytes: u64,
    pub(crate) peer_reservation_count: u32,
    pub(crate) peer_reservation_bytes: u64,
    pub(crate) materialized_document_count: u32,
    pub(crate) record_count: u64,
    pub(crate) saved_document_bytes: u64,
    pub(crate) reserved_lane_quarantine_slots: u32,
    pub(crate) reserved_selector_quarantine_slots: u32,
    pub(crate) lane_quarantine_count: u32,
    pub(crate) lane_quarantine_bytes: u64,
    pub(crate) selector_quarantine_count: u32,
    pub(crate) selector_quarantine_bytes: u64,
    pub(crate) active_publication_count: u32,
    pub(crate) active_publication_bytes: u64,
    pub(crate) event_publication_count: u64,
    pub(crate) event_publication_bytes: u64,
    pub(crate) staging_count: u32,
    pub(crate) staging_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RelationshipDirectoryUsage {
    pub(crate) version: WireVersion,
    pub(crate) event_count: u64,
    pub(crate) event_bytes: u64,
    pub(crate) peer_reservation_count: u32,
    pub(crate) peer_reservation_bytes: u64,
    pub(crate) materialized_document_count: u32,
    pub(crate) record_count: u64,
    pub(crate) saved_document_bytes: u64,
    pub(crate) reserved_lane_quarantine_slots: u32,
    pub(crate) reserved_selector_quarantine_slots: u32,
    pub(crate) lane_quarantine_count: u32,
    pub(crate) lane_quarantine_bytes: u64,
    pub(crate) selector_quarantine_count: u32,
    pub(crate) selector_quarantine_bytes: u64,
    pub(crate) active_publication_count: u32,
    pub(crate) active_publication_bytes: u64,
    pub(crate) event_publication_count: u64,
    pub(crate) event_publication_bytes: u64,
    pub(crate) staging_count: u32,
    pub(crate) staging_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PeerGovernanceUsage {
    pub(crate) version: WireVersion,
    pub(crate) local_account: AccountId,
    pub(crate) record_count: u64,
    pub(crate) canonical_envelope_bytes: u64,
    pub(crate) refresh_count: u32,
    pub(crate) staging_record_count: u64,
    pub(crate) staging_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PeerGovernanceDirectoryUsage {
    pub(crate) version: WireVersion,
    pub(crate) record_count: u64,
    pub(crate) canonical_envelope_bytes: u64,
    pub(crate) refresh_count: u32,
    pub(crate) staging_record_count: u64,
    pub(crate) staging_bytes: u64,
}

impl RelationshipUsage {
    pub(crate) fn zero(local_account: AccountId) -> Self {
        Self {
            version: WireVersion::new(),
            local_account,
            event_count: 0,
            event_bytes: 0,
            peer_reservation_count: 0,
            peer_reservation_bytes: 0,
            materialized_document_count: 0,
            record_count: 0,
            saved_document_bytes: 0,
            reserved_lane_quarantine_slots: 0,
            reserved_selector_quarantine_slots: 0,
            lane_quarantine_count: 0,
            lane_quarantine_bytes: 0,
            selector_quarantine_count: 0,
            selector_quarantine_bytes: 0,
            active_publication_count: 0,
            active_publication_bytes: 0,
            event_publication_count: 0,
            event_publication_bytes: 0,
            staging_count: 0,
            staging_bytes: 0,
        }
    }
}

impl PeerGovernanceUsage {
    pub(crate) fn zero(local_account: AccountId) -> Self {
        Self {
            version: WireVersion::new(),
            local_account,
            record_count: 0,
            canonical_envelope_bytes: 0,
            refresh_count: 0,
            staging_record_count: 0,
            staging_bytes: 0,
        }
    }
}

pub(crate) fn relationship_directory_zero() -> Result<Vec<u8>, StoreError> {
    encode(&RelationshipDirectoryUsage::default())
}

pub(crate) fn encode_relationship_usage(usage: &RelationshipUsage) -> Result<Vec<u8>, StoreError> {
    encode(usage)
}

pub(crate) fn decode_relationship_usage(bytes: &[u8]) -> Result<RelationshipUsage, StoreError> {
    decode_canonical(bytes)
}

pub(crate) fn encode_relationship_directory_usage(
    usage: &RelationshipDirectoryUsage,
) -> Result<Vec<u8>, StoreError> {
    encode(usage)
}

pub(crate) fn decode_relationship_directory_usage(
    bytes: &[u8],
) -> Result<RelationshipDirectoryUsage, StoreError> {
    decode_canonical(bytes)
}

pub(crate) fn peer_governance_directory_zero() -> Result<Vec<u8>, StoreError> {
    encode(&PeerGovernanceDirectoryUsage::default())
}

pub(crate) fn encode_peer_governance_usage(
    usage: &PeerGovernanceUsage,
) -> Result<Vec<u8>, StoreError> {
    encode(usage)
}

pub(crate) fn decode_peer_governance_usage(
    bytes: &[u8],
) -> Result<PeerGovernanceUsage, StoreError> {
    decode_canonical(bytes)
}

pub(crate) fn encode_peer_governance_directory_usage(
    usage: &PeerGovernanceDirectoryUsage,
) -> Result<Vec<u8>, StoreError> {
    encode(usage)
}

pub(crate) fn decode_peer_governance_directory_usage(
    bytes: &[u8],
) -> Result<PeerGovernanceDirectoryUsage, StoreError> {
    decode_canonical(bytes)
}

pub(crate) fn validate_relationship_directory_usage(bytes: &[u8]) -> Result<(), StoreError> {
    decode_relationship_directory_usage(bytes).map(|_| ())
}

pub(crate) fn validate_peer_governance_directory_usage(bytes: &[u8]) -> Result<(), StoreError> {
    decode_peer_governance_directory_usage(bytes).map(|_| ())
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, StoreError> {
    postcard::to_allocvec(value)
        .map_err(|_| StoreError::Corrupt("repository usage encoding failed"))
}

fn decode_canonical<T>(bytes: &[u8]) -> Result<T, StoreError>
where
    T: for<'de> Deserialize<'de> + Serialize,
{
    let (value, remainder) = postcard::take_from_bytes::<T>(bytes)
        .map_err(|_| StoreError::Corrupt("repository usage is invalid"))?;
    if !remainder.is_empty()
        || encode(&value).map_err(|_| StoreError::Corrupt("repository usage is invalid"))? != bytes
    {
        return Err(StoreError::Corrupt("repository usage is not canonical"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_rows_are_canonical_and_exact() {
        let relationship = relationship_directory_zero().unwrap();
        let peer = peer_governance_directory_zero().unwrap();
        assert_eq!(
            relationship,
            vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(peer, vec![1, 0, 0, 0, 0, 0]);
        validate_relationship_directory_usage(&relationship).unwrap();
        validate_peer_governance_directory_usage(&peer).unwrap();
    }

    #[test]
    fn directory_usage_rejects_trailing_or_wrong_version_bytes() {
        assert!(validate_relationship_directory_usage(&[1, 0]).is_err());
        assert!(validate_peer_governance_directory_usage(&[2, 0, 0, 0, 0, 0]).is_err());
        let mut trailing = peer_governance_directory_zero().unwrap();
        trailing.push(0);
        assert!(validate_peer_governance_directory_usage(&trailing).is_err());
    }
}

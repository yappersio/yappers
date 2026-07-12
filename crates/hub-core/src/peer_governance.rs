use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedVec, LimitError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    governance::RootGovernanceEnvelope,
    ids::{AccountId, GovernanceOpId, PeerGovernanceEnvelopeDigest, PeerGovernanceEvidenceSetHash},
    wire::WireVersion,
};

pub const MAX_PEER_GOVERNANCE_RECORDS: usize = 100_000;
pub type PeerGovernanceEvidenceEntries =
    BoundedVec<PeerGovernanceEvidenceEntry, MAX_PEER_GOVERNANCE_RECORDS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceEvidenceEntry {
    pub governance_op_id: GovernanceOpId,
    pub envelope_digest: PeerGovernanceEnvelopeDigest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceEvidenceSetHashBody {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub entries: PeerGovernanceEvidenceEntries,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceFrontier {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub revision: u64,
    pub evidence_set_hash: PeerGovernanceEvidenceSetHash,
    pub record_count: u64,
    pub canonical_bytes: u64,
    pub refresh_required: bool,
}

impl PeerGovernanceEvidenceSetHashBody {
    pub fn new(
        local_account: AccountId,
        peer_account: AccountId,
        entries: Vec<PeerGovernanceEvidenceEntry>,
    ) -> Result<Self, PeerGovernanceError> {
        let body = Self {
            version: WireVersion::new(),
            local_account,
            peer_account,
            entries: PeerGovernanceEvidenceEntries::new(entries)?,
        };
        body.validate_shape()?;
        Ok(body)
    }

    pub fn validate_shape(&self) -> Result<(), PeerGovernanceError> {
        if self.local_account == self.peer_account
            || !self
                .entries
                .as_slice()
                .windows(2)
                .all(|pair| pair[0].governance_op_id < pair[1].governance_op_id)
        {
            return Err(PeerGovernanceError::InvalidEvidenceSet);
        }
        Ok(())
    }
}

impl PeerGovernanceFrontier {
    pub fn validate_shape(&self) -> Result<(), PeerGovernanceError> {
        if self.local_account == self.peer_account
            || self.record_count > MAX_PEER_GOVERNANCE_RECORDS as u64
            || (self.record_count == 0) != (self.canonical_bytes == 0)
            || self.record_count == 0 && self.revision != 0
            || self.record_count != 0 && self.revision == 0
        {
            return Err(PeerGovernanceError::InvalidFrontier);
        }
        Ok(())
    }
}

pub fn derive_peer_governance_envelope_digest(
    envelope: &RootGovernanceEnvelope,
) -> Result<PeerGovernanceEnvelopeDigest, CanonicalWireError> {
    let bytes = encode_canonical_body(envelope)?;
    Ok(PeerGovernanceEnvelopeDigest::from_bytes(
        blake3::derive_key("hub.peer-governance-envelope-digest.v1", &bytes),
    ))
}

pub fn derive_peer_governance_evidence_set_hash(
    body: &PeerGovernanceEvidenceSetHashBody,
) -> Result<PeerGovernanceEvidenceSetHash, CanonicalWireError> {
    let bytes = encode_canonical_body(body)?;
    Ok(PeerGovernanceEvidenceSetHash::from_bytes(
        blake3::derive_key("hub.peer-governance-evidence-set.v1", &bytes),
    ))
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceError {
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error("peer-governance evidence set is invalid")]
    InvalidEvidenceSet,
    #[error("peer-governance frontier is invalid")]
    InvalidFrontier,
}

macro_rules! canonical_body {
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    PeerGovernanceEvidenceSetHashBody,
    "peer-governance-evidence-set-hash-body-v1",
    7 * 1024 * 1024,
    PeerGovernanceEvidenceSetHashBody::validate_shape
);
canonical_body!(
    PeerGovernanceFrontier,
    "peer-governance-frontier-v1",
    256,
    PeerGovernanceFrontier::validate_shape
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_set_hash_and_frontier_encoding_are_stable() {
        let body = PeerGovernanceEvidenceSetHashBody::new(
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            vec![PeerGovernanceEvidenceEntry {
                governance_op_id: GovernanceOpId::from_bytes([3; 32]),
                envelope_digest: PeerGovernanceEnvelopeDigest::from_bytes([4; 32]),
            }],
        )
        .unwrap();
        let hash = derive_peer_governance_evidence_set_hash(&body).unwrap();
        let frontier = PeerGovernanceFrontier {
            version: WireVersion::new(),
            local_account: body.local_account,
            peer_account: body.peer_account,
            revision: 1,
            evidence_set_hash: hash,
            record_count: 1,
            canonical_bytes: 123,
            refresh_required: false,
        };
        assert_eq!(
            hash.as_bytes(),
            &[
                0x81, 0x13, 0x16, 0xcb, 0x6f, 0x6a, 0x50, 0xe5, 0xe9, 0x39, 0x98, 0xf0, 0x29, 0x3f,
                0x18, 0x3b, 0x59, 0xfc, 0x0f, 0x2b, 0x06, 0x80, 0x60, 0x11, 0xa4, 0xd9, 0x3a, 0x9a,
                0xf4, 0xca, 0xa8, 0x48,
            ]
        );
        let mut expected = vec![1];
        expected.extend_from_slice(&[1; 32]);
        expected.extend_from_slice(&[2; 32]);
        expected.push(1);
        expected.extend_from_slice(hash.as_bytes());
        expected.extend_from_slice(&[1, 123, 0]);
        assert_eq!(encode_canonical_body(&frontier).unwrap(), expected);
    }
}

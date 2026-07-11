use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedVec, LimitError},
    codec::{
        CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    governance::RootGovernanceEnvelopeV1,
    ids::{
        AccountId, GovernanceOpId, PeerGovernanceEnvelopeDigestV1, PeerGovernanceEvidenceSetHashV1,
    },
    wire::WireVersionV1,
};

pub const MAX_PEER_GOVERNANCE_RECORDS: usize = 100_000;
pub type PeerGovernanceEvidenceEntriesV1 =
    BoundedVec<PeerGovernanceEvidenceEntryV1, MAX_PEER_GOVERNANCE_RECORDS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceEvidenceEntryV1 {
    pub governance_op_id: GovernanceOpId,
    pub envelope_digest: PeerGovernanceEnvelopeDigestV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceEvidenceSetHashBodyV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub entries: PeerGovernanceEvidenceEntriesV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceFrontierV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub revision: u64,
    pub evidence_set_hash: PeerGovernanceEvidenceSetHashV1,
    pub record_count: u64,
    pub canonical_bytes: u64,
    pub refresh_required: bool,
}

impl PeerGovernanceEvidenceSetHashBodyV1 {
    pub fn new(
        local_account: AccountId,
        peer_account: AccountId,
        entries: Vec<PeerGovernanceEvidenceEntryV1>,
    ) -> Result<Self, PeerGovernanceError> {
        let body = Self {
            version: WireVersionV1::new(),
            local_account,
            peer_account,
            entries: PeerGovernanceEvidenceEntriesV1::new(entries)?,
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

impl PeerGovernanceFrontierV1 {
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
    envelope: &RootGovernanceEnvelopeV1,
) -> Result<PeerGovernanceEnvelopeDigestV1, CanonicalWireError> {
    let bytes = encode_canonical_body(envelope)?;
    Ok(PeerGovernanceEnvelopeDigestV1::from_bytes(
        blake3::derive_key("hub.peer-governance-envelope-digest.v1", &bytes),
    ))
}

pub fn derive_peer_governance_evidence_set_hash(
    body: &PeerGovernanceEvidenceSetHashBodyV1,
) -> Result<PeerGovernanceEvidenceSetHashV1, CanonicalWireError> {
    let bytes = encode_canonical_body(body)?;
    Ok(PeerGovernanceEvidenceSetHashV1::from_bytes(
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
        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    PeerGovernanceEvidenceSetHashBodyV1,
    "peer-governance-evidence-set-hash-body-v1",
    7 * 1024 * 1024,
    PeerGovernanceEvidenceSetHashBodyV1::validate_shape
);
canonical_body!(
    PeerGovernanceFrontierV1,
    "peer-governance-frontier-v1",
    256,
    PeerGovernanceFrontierV1::validate_shape
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_set_hash_and_frontier_encoding_are_stable() {
        let body = PeerGovernanceEvidenceSetHashBodyV1::new(
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            vec![PeerGovernanceEvidenceEntryV1 {
                governance_op_id: GovernanceOpId::from_bytes([3; 32]),
                envelope_digest: PeerGovernanceEnvelopeDigestV1::from_bytes([4; 32]),
            }],
        )
        .unwrap();
        let hash = derive_peer_governance_evidence_set_hash(&body).unwrap();
        let frontier = PeerGovernanceFrontierV1 {
            version: WireVersionV1::new(),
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

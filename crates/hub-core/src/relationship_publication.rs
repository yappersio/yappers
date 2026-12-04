//! Canonical persisted staging and publication records for relationship packets.

use crate::codec::canonical_body;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    document::{DocumentDescriptorError, RelationshipDocumentIdBody},
    domains::IdentifierDomain,
    governance::GovernanceEnvelope,
    ids::{
        AccountId, DeliveryId, DocumentId, PacketId, RelationshipEventId,
        RelationshipFreezeEvidenceId,
    },
    limits::{
        RELATIONSHIP_DOCUMENT_RECORD_BYTES, RELATIONSHIP_DOCUMENT_RECORDS,
        RELATIONSHIP_STAGING_BYTES, RELATIONSHIP_STAGING_GOVERNANCE,
    },
    relationship::SignedRelationshipEvent,
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_smt::RelationshipLaneFreezeOpening,
    wire::WireVersion,
};

const PROOF_HASH_CONTEXT: &str = "hub.relationship-proof-hash.v1";
const STAGING_HASH_CONTEXT: &str = "hub.relationship-staging-hash.v1";
mod mailbox_request;
pub use mailbox_request::{
    derive_relationship_mailbox_request_id, relationship_request_incarnation,
};

pub type RelationshipGovernanceEvidence =
    BoundedVec<GovernanceEnvelope, RELATIONSHIP_STAGING_GOVERNANCE>;
pub type RelationshipDocumentRecords =
    BoundedVec<RelationshipDocumentRecord, RELATIONSHIP_DOCUMENT_RECORDS>;
pub type RelationshipDocumentRecordBytes = BoundedBytes<RELATIONSHIP_DOCUMENT_RECORD_BYTES>;

macro_rules! fixed_hash {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; 32]);

        impl $name {
            pub const BYTE_LEN: usize = 32;

            #[must_use]
            pub const fn from_bytes(bytes: [u8; 32]) -> Self { Self(bytes) }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] { &self.0 }

            #[must_use]
            pub const fn into_bytes(self) -> [u8; 32] { self.0 }
        }
    };
}

fixed_hash!(
    /// Commitment to one canonical relationship proof carrier.
    RelationshipProofHash
);
fixed_hash!(
    /// Commitment to every immutable field in one staging row.
    RelationshipStagingHash
);

macro_rules! closed_u16 {
    ($name:ident, $error:ident, {$($code:literal => $constant:ident),+ $(,)?}) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u16);

        impl $name {
            $(pub const $constant: Self = Self($code);)+

            #[must_use]
            pub const fn code(self) -> u16 { self.0 }

            pub const fn from_code(code: u16) -> Result<Self, $error> {
                match code {
                    $($code => Ok(Self::$constant),)+
                    _ => Err($error { code }),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where S: Serializer { serializer.serialize_u16(self.0) }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where D: Deserializer<'de> {
                Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
        #[error("unknown {name} code: {code}", name = stringify!($name))]
        pub struct $error { code: u16 }

        impl $error {
            #[must_use]
            pub const fn code(self) -> u16 { self.code }
        }
    };
}

closed_u16!(RelationshipPublicationState, UnknownRelationshipPublicationState, {
    1 => STAGED,
    2 => PUBLISHED,
});
closed_u16!(RelationshipDocumentRecordKind, UnknownRelationshipDocumentRecordKind, {
    1 => RELATIONSHIP_EVENT,
    2 => FREEZE_OPENING,
    3 => MAILBOX_REQUEST,
});

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipFreezeEvidenceIdBody {
    pub version: WireVersion,
    pub document_owner: AccountId,
    pub document_peer: AccountId,
    pub opening: RelationshipLaneFreezeOpening,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipPublication {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub packet_id: PacketId,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub target_event_id: RelationshipEventId,
    pub document_id: DocumentId,
    pub proof_hash: RelationshipProofHash,
    pub state: RelationshipPublicationState,
    pub published_document_revision: u64,
    /// F9: when this marker first waited for its peer's governance; 0 when it never has.
    /// A local stored record, not signed; plain fields keep the row length fixed.
    pub first_waited_at_ms: u64,
    /// F9: counted governance refresh attempts for the marker's peer since it first waited.
    /// At most one attempt counts per UTC day.
    pub completed_refresh_attempts: u32,
    /// F9: the one-based UTC day number of the last counted attempt; 0 when none has counted.
    pub last_counted_refresh_day: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEventPublication {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub target_event_id: RelationshipEventId,
    pub first_packet_id: PacketId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipDocumentRecord {
    pub version: WireVersion,
    pub record_kind: RelationshipDocumentRecordKind,
    pub event_id: Option<RelationshipEventId>,
    pub freeze_evidence_id: Option<RelationshipFreezeEvidenceId>,
    pub value: RelationshipDocumentRecordBytes,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipStagingHashBody {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub packet_id: PacketId,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub target_event_id: RelationshipEventId,
    pub relationship_descriptor: RelationshipDocumentIdBody,
    pub proof: RelationshipLaneProofCarrier,
    pub governance: RelationshipGovernanceEvidence,
    pub records: RelationshipDocumentRecords,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipStaging {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub packet_id: PacketId,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub target_event_id: RelationshipEventId,
    pub relationship_descriptor: RelationshipDocumentIdBody,
    pub proof: RelationshipLaneProofCarrier,
    pub governance: RelationshipGovernanceEvidence,
    pub records: RelationshipDocumentRecords,
    pub staging_hash: RelationshipStagingHash,
}

impl RelationshipFreezeEvidenceIdBody {
    pub fn validate_shape(&self) -> Result<(), RelationshipPublicationError> {
        validate_pair(self.document_owner, self.document_peer)?;
        encode_canonical_body(&self.opening)
            .map(|_| ())
            .map_err(|_| RelationshipPublicationError::InvalidFreezeOpening)?;
        let head = &self.opening.lane_head;
        if !pair_matches(
            self.document_owner,
            self.document_peer,
            head.account_id,
            head.peer_account,
        ) {
            return Err(RelationshipPublicationError::RecordSelectorMismatch);
        }
        Ok(())
    }
}

impl RelationshipPublication {
    pub fn validate_shape(&self) -> Result<(), RelationshipPublicationError> {
        match (self.state, self.published_document_revision) {
            (RelationshipPublicationState::STAGED, 0)
            | (RelationshipPublicationState::PUBLISHED, 1..) => {}
            _ => return Err(RelationshipPublicationError::PublicationStateMismatch),
        }
        if self.first_waited_at_ms == 0 && self.completed_refresh_attempts != 0 {
            return Err(RelationshipPublicationError::WaitingStateMismatch);
        }
        if (self.completed_refresh_attempts == 0) != (self.last_counted_refresh_day == 0) {
            return Err(RelationshipPublicationError::WaitingStateMismatch);
        }
        Ok(())
    }
}

impl RelationshipDocumentRecord {
    pub fn relationship_event(event: &SignedRelationshipEvent) -> Result<Self, CanonicalWireError> {
        Ok(Self {
            version: WireVersion::new(),
            record_kind: RelationshipDocumentRecordKind::RELATIONSHIP_EVENT,
            event_id: Some(event.unsigned.event_id),
            freeze_evidence_id: None,
            value: RelationshipDocumentRecordBytes::new(encode_canonical_body(event)?)
                .expect("signed relationship event canonical cap fits record cap"),
        })
    }

    pub fn freeze_opening(
        descriptor: &RelationshipDocumentIdBody,
        opening: &RelationshipLaneFreezeOpening,
    ) -> Result<Self, RelationshipPublicationBuildError> {
        let body = RelationshipFreezeEvidenceIdBody {
            version: WireVersion::new(),
            document_owner: descriptor.owner_account,
            document_peer: descriptor.peer_account,
            opening: opening.clone(),
        };
        let id = derive_relationship_freeze_evidence_id(&body)?;
        Ok(Self {
            version: WireVersion::new(),
            record_kind: RelationshipDocumentRecordKind::FREEZE_OPENING,
            event_id: None,
            freeze_evidence_id: Some(id),
            value: RelationshipDocumentRecordBytes::new(encode_canonical_body(opening)?)?,
        })
    }

    pub fn validate_for_descriptor(
        &self,
        descriptor: &RelationshipDocumentIdBody,
    ) -> Result<(), RelationshipPublicationError> {
        descriptor
            .validate_shape()
            .map_err(|_| RelationshipPublicationError::InvalidDescriptor)?;
        if self.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            let event_id = self
                .event_id
                .ok_or(RelationshipPublicationError::RecordKindMismatch)?;
            if self.freeze_evidence_id.is_some() {
                return Err(RelationshipPublicationError::RecordKindMismatch);
            }
            let event = decode_canonical_body::<SignedRelationshipEvent>(self.value.as_slice())
                .map_err(|_| RelationshipPublicationError::InvalidRecordValue)?;
            if event.unsigned.event_id != event_id {
                return Err(RelationshipPublicationError::RecordIdMismatch);
            }
            let body = &event.unsigned.id_body;
            if !pair_matches(
                descriptor.owner_account,
                descriptor.peer_account,
                body.account_id,
                body.peer_account,
            ) {
                return Err(RelationshipPublicationError::RecordSelectorMismatch);
            }
        } else if self.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            self.validate_mailbox_request_for_descriptor(descriptor)?;
        } else {
            let evidence_id = self
                .freeze_evidence_id
                .ok_or(RelationshipPublicationError::RecordKindMismatch)?;
            if self.event_id.is_some() {
                return Err(RelationshipPublicationError::RecordKindMismatch);
            }
            let opening =
                decode_canonical_body::<RelationshipLaneFreezeOpening>(self.value.as_slice())
                    .map_err(|_| RelationshipPublicationError::InvalidRecordValue)?;
            let body = RelationshipFreezeEvidenceIdBody {
                version: WireVersion::new(),
                document_owner: descriptor.owner_account,
                document_peer: descriptor.peer_account,
                opening,
            };
            if derive_relationship_freeze_evidence_id(&body)
                .map_err(|_| RelationshipPublicationError::InvalidRecordValue)?
                != evidence_id
            {
                return Err(RelationshipPublicationError::RecordIdMismatch);
            }
        }
        Ok(())
    }

    fn sort_key(&self) -> (u8, [u8; 32]) {
        if self.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
            || self.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST
        {
            (1, self.event_id.map_or([0; 32], |id| id.into_bytes()))
        } else {
            (
                2,
                self.freeze_evidence_id
                    .map_or([0; 32], |id| id.into_bytes()),
            )
        }
    }
}

impl RelationshipStagingHashBody {
    pub fn validate_shape(&self) -> Result<(), RelationshipPublicationError> {
        validate_staging_fields(self)
    }
}

impl RelationshipStaging {
    #[must_use]
    pub fn hash_body(&self) -> RelationshipStagingHashBody {
        RelationshipStagingHashBody {
            version: self.version,
            local_account: self.local_account,
            packet_id: self.packet_id,
            delivery_id: self.delivery_id,
            delivery_revision: self.delivery_revision,
            target_event_id: self.target_event_id,
            relationship_descriptor: self.relationship_descriptor.clone(),
            proof: self.proof.clone(),
            governance: self.governance.clone(),
            records: self.records.clone(),
        }
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipPublicationError> {
        let body = self.hash_body();
        body.validate_shape()?;
        if derive_relationship_staging_hash(&body)
            .map_err(|_| RelationshipPublicationError::HashEncodingFailed)?
            != self.staging_hash
        {
            return Err(RelationshipPublicationError::StagingHashMismatch);
        }
        Ok(())
    }
}

fn validate_staging_fields(
    body: &RelationshipStagingHashBody,
) -> Result<(), RelationshipPublicationError> {
    body.relationship_descriptor
        .validate_shape()
        .map_err(|_| RelationshipPublicationError::InvalidDescriptor)?;
    if body.relationship_descriptor.owner_account != body.local_account {
        return Err(RelationshipPublicationError::DescriptorOwnerMismatch);
    }
    if body
        .proof
        .target_event_id()
        .map_err(|_| RelationshipPublicationError::InvalidProof)?
        != body.target_event_id
        || encode_canonical_body(&body.proof).is_err()
    {
        return Err(RelationshipPublicationError::InvalidProof);
    }
    if !body
        .governance
        .as_slice()
        .windows(2)
        .all(|pair| pair[0].unsigned.governance_op_id < pair[1].unsigned.governance_op_id)
    {
        return Err(RelationshipPublicationError::GovernanceNotSortedUnique);
    }
    for envelope in body.governance.as_slice() {
        encode_canonical_body(envelope)
            .map(|_| ())
            .map_err(|_| RelationshipPublicationError::InvalidGovernance)?;
        let account = envelope.unsigned.id_body.account_id;
        if account != body.relationship_descriptor.owner_account
            && account != body.relationship_descriptor.peer_account
        {
            return Err(RelationshipPublicationError::GovernanceSelectorMismatch);
        }
    }
    if body.records.is_empty()
        || !body
            .records
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].sort_key() < pair[1].sort_key())
    {
        return Err(RelationshipPublicationError::RecordsNotSortedUnique);
    }
    for record in body.records.as_slice() {
        record.validate_for_descriptor(&body.relationship_descriptor)?;
    }
    validate_exact_proof_records(body)
}

fn validate_exact_proof_records(
    body: &RelationshipStagingHashBody,
) -> Result<(), RelationshipPublicationError> {
    let (events, openings): (&[SignedRelationshipEvent], &[RelationshipLaneFreezeOpening]) =
        if let Some(active) = body.proof.active.as_ref() {
            (active.events.as_slice(), &[])
        } else if let Some(frozen) = body.proof.frozen.as_ref() {
            (frozen.events.as_slice(), frozen.freeze_openings.as_slice())
        } else {
            return Err(RelationshipPublicationError::InvalidProof);
        };

    let event_records = body
        .records
        .as_slice()
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT)
        .collect::<Vec<_>>();
    if event_records.len() != events.len() {
        return Err(RelationshipPublicationError::ProofRecordMismatch);
    }
    for event in events {
        let record = event_records
            .iter()
            .find(|record| record.event_id == Some(event.unsigned.event_id))
            .ok_or(RelationshipPublicationError::ProofRecordMismatch)?;
        let staged = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
            .map_err(|_| RelationshipPublicationError::InvalidRecordValue)?;
        if staged != *event {
            return Err(RelationshipPublicationError::ProofRecordMismatch);
        }
    }

    let mut expected_freeze = openings
        .iter()
        .map(|opening| {
            derive_relationship_freeze_evidence_id(&RelationshipFreezeEvidenceIdBody {
                version: WireVersion::new(),
                document_owner: body.relationship_descriptor.owner_account,
                document_peer: body.relationship_descriptor.peer_account,
                opening: opening.clone(),
            })
            .map_err(|_| RelationshipPublicationError::InvalidFreezeOpening)
        })
        .collect::<Result<Vec<_>, _>>()?;
    expected_freeze.sort_unstable();
    let actual_freeze = body
        .records
        .as_slice()
        .iter()
        .filter_map(|record| record.freeze_evidence_id)
        .collect::<Vec<_>>();
    if actual_freeze != expected_freeze {
        return Err(RelationshipPublicationError::ProofRecordMismatch);
    }
    Ok(())
}

pub fn derive_relationship_freeze_evidence_id(
    body: &RelationshipFreezeEvidenceIdBody,
) -> Result<RelationshipFreezeEvidenceId, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipFreezeEvidenceId::from_bytes(
        blake3::derive_key(
            IdentifierDomain::RelationshipFreezeEvidence.as_str(),
            &canonical,
        ),
    ))
}

pub fn derive_relationship_proof_hash(
    proof: &RelationshipLaneProofCarrier,
) -> Result<RelationshipProofHash, crate::codec::CanonicalWireError> {
    let canonical = encode_canonical_body(proof)?;
    Ok(RelationshipProofHash::from_bytes(blake3::derive_key(
        PROOF_HASH_CONTEXT,
        &canonical,
    )))
}

pub fn derive_relationship_staging_hash(
    body: &RelationshipStagingHashBody,
) -> Result<RelationshipStagingHash, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipStagingHash::from_bytes(blake3::derive_key(
        STAGING_HASH_CONTEXT,
        &canonical,
    )))
}

fn validate_pair(owner: AccountId, peer: AccountId) -> Result<(), RelationshipPublicationError> {
    if owner == peer {
        Err(RelationshipPublicationError::InvalidDescriptor)
    } else {
        Ok(())
    }
}

fn pair_matches(a: AccountId, b: AccountId, x: AccountId, y: AccountId) -> bool {
    (a == x && b == y) || (a == y && b == x)
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipPublicationBuildError {
    /// Missing provenance is retained data, not an admissible requested node.
    #[error("mailbox request has no author manifest anchor")]
    MissingMailboxRequestAnchor,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] crate::bounded::LimitError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipPublicationError {
    #[error("relationship publication state and document revision disagree")]
    PublicationStateMismatch,
    #[error("relationship publication records refresh attempts without a first wait")]
    WaitingStateMismatch,
    #[error("relationship document descriptor is invalid")]
    InvalidDescriptor,
    #[error("relationship staging descriptor owner differs from local account")]
    DescriptorOwnerMismatch,
    #[error("relationship proof is malformed or targets another event")]
    InvalidProof,
    #[error("relationship governance evidence is not strictly id-sorted")]
    GovernanceNotSortedUnique,
    #[error("relationship governance envelope is internally invalid")]
    InvalidGovernance,
    #[error("relationship governance account is outside the relationship pair")]
    GovernanceSelectorMismatch,
    #[error("relationship records are empty, duplicated, or not namespace/id sorted")]
    RecordsNotSortedUnique,
    #[error("relationship record kind does not match exactly one selected id")]
    RecordKindMismatch,
    #[error("relationship record value is not canonical for its kind")]
    InvalidRecordValue,
    #[error("relationship record id does not match its canonical value")]
    RecordIdMismatch,
    #[error("relationship record account pair does not match its descriptor")]
    RecordSelectorMismatch,
    #[error("relationship freeze opening is invalid")]
    InvalidFreezeOpening,
    #[error("relationship proof evidence and staged records differ")]
    ProofRecordMismatch,
    #[error("relationship staging hash does not match immutable fields")]
    StagingHashMismatch,
    #[error("relationship staging hash body could not be encoded")]
    HashEncodingFailed,
}

impl From<DocumentDescriptorError> for RelationshipPublicationError {
    fn from(_: DocumentDescriptorError) -> Self {
        Self::InvalidDescriptor
    }
}

canonical_body!(
    RelationshipFreezeEvidenceIdBody,
    "relationship-freeze-evidence-id-body-v1",
    RELATIONSHIP_STAGING_BYTES,
    RelationshipFreezeEvidenceIdBody::validate_shape
);
canonical_body!(
    RelationshipPublication,
    "relationship-publication-v1",
    512,
    RelationshipPublication::validate_shape
);
canonical_body!(
    RelationshipEventPublication,
    "relationship-event-publication-v1",
    256,
    |_| Ok::<(), RelationshipPublicationError>(())
);
canonical_body!(
    RelationshipStagingHashBody,
    "relationship-staging-hash-body-v1",
    RELATIONSHIP_STAGING_BYTES,
    RelationshipStagingHashBody::validate_shape;
    nested = |value: &RelationshipStagingHashBody| {
crate::codec::validate_nested_body(&value.proof)?;
for nested_0 in value.governance.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    RelationshipStaging,
    "relationship-staging-v1",
    RELATIONSHIP_STAGING_BYTES,
    RelationshipStaging::validate_shape;
    nested = |value: &RelationshipStaging| {
crate::codec::validate_nested_body(&value.proof)?;
for nested_0 in value.governance.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);

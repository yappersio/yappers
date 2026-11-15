//! Canonical persisted relationship event-set and lane-reduction records.

use crate::codec::canonical_body;
use crate::wire::closed_u16_registry;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedVec, LimitError},
    codec::{CanonicalWireError, encode_canonical_body},
    document::{RelationshipDocumentIdBody, derive_relationship_document_id},
    ids::{AccountId, DeviceId, DocumentId, RelationshipEventId},
    limits::{RELATIONSHIP_LANE_EVENTS, RELATIONSHIP_STORE_BODY_BYTES},
    relationship::SignedRelationshipEvent,
    wire::WireVersion,
};

const SIGNED_EVENT_DIGEST_CONTEXT: &str = "hub.relationship-signed-event-digest.v1";
const LANE_EVENT_SET_CONTEXT: &str = "hub.relationship-lane-event-set.v1";

pub const RELATIONSHIP_PEER_GATE_ENTRIES: usize = 512;

macro_rules! fixed_hash {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; 32]);

        impl $name {
            pub const BYTE_LEN: usize = 32;

            #[must_use]
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            #[must_use]
            pub const fn into_bytes(self) -> [u8; 32] {
                self.0
            }
        }
    };
}

fixed_hash!(
    /// Digest of one complete canonical signed relationship event.
    RelationshipSignedEventDigest
);
fixed_hash!(
    /// Commitment to one exact bounded relationship lane event set.
    RelationshipLaneEventSetHash
);

pub type RelationshipLaneEventSetEntries =
    BoundedVec<RelationshipLaneEventSetEntry, RELATIONSHIP_LANE_EVENTS>;
pub type RelationshipLaneRawHeads = BoundedVec<RelationshipEventId, RELATIONSHIP_LANE_EVENTS>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RelationshipLaneEventSetEntry {
    pub event_id: RelationshipEventId,
    pub event_digest: RelationshipSignedEventDigest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneEventSetHashBody {
    pub version: WireVersion,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub entries: RelationshipLaneEventSetEntries,
}

closed_u16_registry!(
    RelationshipLaneReductionOutcome {
        LINEAR = 1,
        FORKED = 2,
        GAPPED = 3,
    }
    error: UnknownRelationshipLaneReductionOutcome = |code| UnknownRelationshipLaneReductionOutcome { code }
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unknown RelationshipLaneReductionOutcome code: {code}")]
pub struct UnknownRelationshipLaneReductionOutcome {
    code: u16,
}

impl UnknownRelationshipLaneReductionOutcome {
    #[must_use]
    pub const fn code(self) -> u16 {
        self.code
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRelationshipLaneReduction {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub event_set_hash: RelationshipLaneEventSetHash,
    pub outcome: RelationshipLaneReductionOutcome,
    pub common_seq: u32,
    pub common_head: Option<RelationshipEventId>,
    pub raw_heads: RelationshipLaneRawHeads,
}

macro_rules! closed_u16 {
    ($type:ident, $error:ident, $message:literal, {$($code:literal => $constant:ident),+ $(,)?}) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $type(u16);

        impl $type {
            $(pub const $constant: Self = Self($code);)+

            #[must_use]
            pub const fn code(self) -> u16 {
                self.0
            }

            pub const fn from_code(code: u16) -> Result<Self, $error> {
                match code {
                    $($code => Ok(Self::$constant),)+
                    _ => Err($error { code }),
                }
            }
        }

        impl Serialize for $type {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_u16(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
        #[error($message)]
        pub struct $error {
            code: u16,
        }

        impl $error {
            #[must_use]
            pub const fn code(self) -> u16 {
                self.code
            }
        }
    };
}

closed_u16!(
    RelationshipPeerHoldReason,
    UnknownRelationshipPeerHoldReason,
    "unknown RelationshipPeerHoldReason code: {code}",
    {
        1 => GOVERNANCE_CAPACITY,
        2 => DOCUMENT_CAPACITY,
        3 => RELATIONSHIP_CAPACITY,
        4 => AUTHORITY_CHANGED,
    }
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipPeerHold {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub document_id: DocumentId,
    pub peer_account: AccountId,
    pub reason: RelationshipPeerHoldReason,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipPeerSafetyGate {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub document_id: DocumentId,
    pub peer_account: AccountId,
    pub publication_gate_count: u32,
    pub hold: Option<RelationshipPeerHold>,
}

impl RelationshipLaneEventSetEntry {
    pub fn from_event(event: &SignedRelationshipEvent) -> Result<Self, CanonicalWireError> {
        Ok(Self {
            event_id: event.unsigned.event_id,
            event_digest: derive_relationship_signed_event_digest(event)?,
        })
    }
}

impl RelationshipLaneEventSetHashBody {
    pub fn new(
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        entries: RelationshipLaneEventSetEntries,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let body = Self {
            version: WireVersion::new(),
            event_account,
            peer_account,
            device_id,
            device_generation,
            entries,
        };
        body.validate_shape()?;
        Ok(body)
    }

    pub fn from_events(
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        events: &[SignedRelationshipEvent],
    ) -> Result<Self, RelationshipStoreBuildError> {
        if events.iter().any(|event| {
            let event_body = &event.unsigned.id_body;
            event_body.account_id != event_account
                || event_body.peer_account != peer_account
                || event_body.author_device_id != device_id
                || event_body.author_device_generation != device_generation
        }) {
            return Err(RelationshipStoreShapeError::EventSelectorMismatch.into());
        }
        let mut entries = events
            .iter()
            .map(RelationshipLaneEventSetEntry::from_event)
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_unstable_by_key(|entry| entry.event_id);
        let entries = RelationshipLaneEventSetEntries::new(entries)?;
        Ok(Self::new(
            event_account,
            peer_account,
            device_id,
            device_generation,
            entries,
        )?)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        validate_selector(
            self.event_account,
            self.peer_account,
            self.device_generation,
        )?;
        if !strictly_sorted_by_event_id(self.entries.as_slice()) {
            return Err(RelationshipStoreShapeError::EventSetNotSortedUnique);
        }
        Ok(())
    }
}

impl StoredRelationshipLaneReduction {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_account: AccountId,
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        event_set_hash: RelationshipLaneEventSetHash,
        outcome: RelationshipLaneReductionOutcome,
        common_seq: u32,
        common_head: Option<RelationshipEventId>,
        raw_heads: RelationshipLaneRawHeads,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let reduction = Self {
            version: WireVersion::new(),
            local_account,
            event_account,
            peer_account,
            device_id,
            device_generation,
            event_set_hash,
            outcome,
            common_seq,
            common_head,
            raw_heads,
        };
        reduction.validate_shape()?;
        Ok(reduction)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        validate_selector(
            self.event_account,
            self.peer_account,
            self.device_generation,
        )?;
        if self.local_account != self.event_account && self.local_account != self.peer_account {
            return Err(RelationshipStoreShapeError::LocalAccountOutsideSelector);
        }
        match (self.common_seq, self.common_head) {
            (0, None) | (1..=RELATIONSHIP_LANE_EVENTS_U32, Some(_)) => {}
            (0, Some(_)) => return Err(RelationshipStoreShapeError::UnexpectedCommonHead),
            _ => return Err(RelationshipStoreShapeError::MissingOrInvalidCommonHead),
        }
        if !strictly_sorted(self.raw_heads.as_slice()) {
            return Err(RelationshipStoreShapeError::RawHeadsNotSortedUnique);
        }
        Ok(())
    }
}

impl RelationshipPeerHold {
    pub fn new(
        local_account: AccountId,
        document_id: DocumentId,
        peer_account: AccountId,
        reason: RelationshipPeerHoldReason,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersion::new(),
            local_account,
            document_id,
            peer_account,
            reason,
        };
        value.validate_shape()?;
        Ok(value)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        validate_relationship_document_selector(
            self.local_account,
            self.document_id,
            self.peer_account,
        )
    }
}

impl RelationshipPeerSafetyGate {
    pub fn new(
        local_account: AccountId,
        document_id: DocumentId,
        peer_account: AccountId,
        publication_gate_count: u32,
        hold: Option<RelationshipPeerHold>,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersion::new(),
            local_account,
            document_id,
            peer_account,
            publication_gate_count,
            hold,
        };
        value.validate_shape()?;
        Ok(value)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        validate_relationship_document_selector(
            self.local_account,
            self.document_id,
            self.peer_account,
        )?;
        if self.publication_gate_count == 0 && self.hold.is_none() {
            return Err(RelationshipStoreShapeError::InactivePeerSafetyGate);
        }
        if let Some(hold) = &self.hold {
            hold.validate_shape()?;
            if hold.local_account != self.local_account
                || hold.document_id != self.document_id
                || hold.peer_account != self.peer_account
            {
                return Err(RelationshipStoreShapeError::PeerHoldSelectorMismatch);
            }
        }
        Ok(())
    }
}

pub fn derive_relationship_signed_event_digest(
    event: &SignedRelationshipEvent,
) -> Result<RelationshipSignedEventDigest, CanonicalWireError> {
    let canonical = encode_canonical_body(event)?;
    Ok(RelationshipSignedEventDigest::from_bytes(
        blake3::derive_key(SIGNED_EVENT_DIGEST_CONTEXT, &canonical),
    ))
}

pub fn derive_relationship_lane_event_set_hash(
    body: &RelationshipLaneEventSetHashBody,
) -> Result<RelationshipLaneEventSetHash, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipLaneEventSetHash::from_bytes(
        blake3::derive_key(LANE_EVENT_SET_CONTEXT, &canonical),
    ))
}

fn validate_relationship_document_selector(
    local_account: AccountId,
    document_id: DocumentId,
    peer_account: AccountId,
) -> Result<(), RelationshipStoreShapeError> {
    let body = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    };
    if derive_relationship_document_id(&body).ok() != Some(document_id) {
        return Err(RelationshipStoreShapeError::InvalidRelationshipDocumentId);
    }
    Ok(())
}

fn validate_selector(
    event_account: AccountId,
    peer_account: AccountId,
    device_generation: u32,
) -> Result<(), RelationshipStoreShapeError> {
    if event_account == peer_account {
        return Err(RelationshipStoreShapeError::OwnerEqualsPeer);
    }
    if device_generation == 0 {
        return Err(RelationshipStoreShapeError::InvalidDeviceGeneration);
    }
    Ok(())
}

fn strictly_sorted_by_event_id(entries: &[RelationshipLaneEventSetEntry]) -> bool {
    entries
        .windows(2)
        .all(|pair| pair[0].event_id < pair[1].event_id)
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

const RELATIONSHIP_LANE_EVENTS_U32: u32 = RELATIONSHIP_LANE_EVENTS as u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipStoreShapeError {
    #[error("relationship event account must differ from peer")]
    OwnerEqualsPeer,
    #[error("relationship lane device generation must be at least one")]
    InvalidDeviceGeneration,
    #[error("relationship lane event set must be event-id sorted and unique")]
    EventSetNotSortedUnique,
    #[error("relationship event does not match event-set selector")]
    EventSelectorMismatch,
    #[error("relationship reduction local account is outside its account pair")]
    LocalAccountOutsideSelector,
    #[error("relationship reduction sequence zero cannot have a common head")]
    UnexpectedCommonHead,
    #[error("relationship reduction nonzero common sequence requires a head in 1..=64")]
    MissingOrInvalidCommonHead,
    #[error("relationship reduction raw heads must be id-sorted and unique")]
    RawHeadsNotSortedUnique,
    #[error("relationship peer safety gate has no active gate or hold")]
    InactivePeerSafetyGate,
    #[error("relationship document id does not match local account, peer, and generation one")]
    InvalidRelationshipDocumentId,
    #[error("relationship peer hold selector does not match its safety gate")]
    PeerHoldSelectorMismatch,
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipStoreBuildError {
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Shape(#[from] RelationshipStoreShapeError),
}

canonical_body!(
    RelationshipLaneEventSetHashBody,
    "relationship-lane-event-set-hash-body-v1",
    RELATIONSHIP_STORE_BODY_BYTES,
    RelationshipLaneEventSetHashBody::validate_shape
);
canonical_body!(
    StoredRelationshipLaneReduction,
    "relationship-lane-reduction-v1",
    RELATIONSHIP_STORE_BODY_BYTES,
    StoredRelationshipLaneReduction::validate_shape
);
canonical_body!(
    RelationshipPeerHold,
    "relationship-peer-hold-v1",
    RELATIONSHIP_STORE_BODY_BYTES,
    RelationshipPeerHold::validate_shape
);
canonical_body!(
    RelationshipPeerSafetyGate,
    "relationship-peer-safety-gate-v1",
    RELATIONSHIP_STORE_BODY_BYTES,
    RelationshipPeerSafetyGate::validate_shape
);

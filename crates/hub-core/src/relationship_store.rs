//! Canonical persisted relationship event-set and lane-reduction records.

use std::cmp::Ordering;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedVec, LimitError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    document::{RelationshipDocumentIdBody, derive_relationship_document_id},
    ids::{AccountId, DeviceId, DocumentId, OperationId, RelationshipEventId},
    limits::{RELATIONSHIP_LANE_EVENTS, SIGNED_OP_DOMAIN_PAYLOAD_BYTES},
    relationship::SignedRelationshipEvent,
    relationship_policy::{
        RelationshipLaneOverflowWitnessHash, RelationshipSelectorOverflowWitnessHash,
    },
    wire::WireVersion,
};

const SIGNED_EVENT_DIGEST_CONTEXT: &str = "hub.relationship-signed-event-digest.v1";
const LANE_EVENT_SET_CONTEXT: &str = "hub.relationship-lane-event-set.v1";
const QUARANTINE_SET_CONTEXT: &str = "hub.relationship-quarantine-set.v1";
const RELATIONSHIP_QUARANTINE_SET_BODY_BYTES: usize = 16 * 1024 * 1024;

pub const RELATIONSHIP_QUARANTINE_ENTRIES: usize = 34_304;
pub const RELATIONSHIP_LANE_QUARANTINE_ENTRIES: usize = 32_768;
pub const RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES: usize = 1_024;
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
fixed_hash!(
    /// Commitment to the complete local relationship quarantine set.
    RelationshipQuarantineSetHash
);

pub type RelationshipLaneEventSetEntries =
    BoundedVec<RelationshipLaneEventSetEntry, RELATIONSHIP_LANE_EVENTS>;
pub type RelationshipLaneRawHeads = BoundedVec<RelationshipEventId, RELATIONSHIP_LANE_EVENTS>;
pub type RelationshipQuarantineEntries =
    BoundedVec<RelationshipQuarantineEntry, RELATIONSHIP_QUARANTINE_ENTRIES>;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelationshipLaneReductionOutcome(u16);

impl RelationshipLaneReductionOutcome {
    pub const LINEAR: Self = Self(1);
    pub const FORKED: Self = Self(2);
    pub const GAPPED: Self = Self(3);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, UnknownRelationshipLaneReductionOutcome> {
        match code {
            1 => Ok(Self::LINEAR),
            2 => Ok(Self::FORKED),
            3 => Ok(Self::GAPPED),
            _ => Err(UnknownRelationshipLaneReductionOutcome { code }),
        }
    }
}

impl Serialize for RelationshipLaneReductionOutcome {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RelationshipLaneReductionOutcome {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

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
    pub common_seq: u16,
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
    RelationshipLaneQuarantineState,
    UnknownRelationshipLaneQuarantineState,
    "unknown RelationshipLaneQuarantineState code: {code}",
    { 1 => UNPUBLISHED, 2 => PUBLISHED }
);
closed_u16!(
    RelationshipQuarantineEntryKind,
    UnknownRelationshipQuarantineEntryKind,
    "unknown RelationshipQuarantineEntryKind code: {code}",
    { 1 => LANE, 2 => SELECTOR, 3 => PEER_GATE }
);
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
pub struct StoredRelationshipLaneQuarantine {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub witness_hash: RelationshipLaneOverflowWitnessHash,
    pub state: RelationshipLaneQuarantineState,
    pub overflow_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipSelectorQuarantine {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub witness_hash: RelationshipSelectorOverflowWitnessHash,
    pub state: RelationshipLaneQuarantineState,
    pub overflow_operation_id: Option<OperationId>,
}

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipQuarantineEntry {
    pub version: WireVersion,
    pub kind: RelationshipQuarantineEntryKind,
    pub lane: Option<StoredRelationshipLaneQuarantine>,
    pub selector: Option<RelationshipSelectorQuarantine>,
    pub peer_gate: Option<RelationshipPeerSafetyGate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipQuarantineSetHashBody {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub entries: RelationshipQuarantineEntries,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipQuarantineFrontier {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub revision: u64,
    pub set_hash: RelationshipQuarantineSetHash,
    pub lane_count: u32,
    pub selector_count: u32,
    pub peer_gate_count: u32,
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
        common_seq: u16,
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
            (0, None) | (1..=RELATIONSHIP_LANE_EVENTS_U16, Some(_)) => {}
            (0, Some(_)) => return Err(RelationshipStoreShapeError::UnexpectedCommonHead),
            _ => return Err(RelationshipStoreShapeError::MissingOrInvalidCommonHead),
        }
        if !strictly_sorted(self.raw_heads.as_slice()) {
            return Err(RelationshipStoreShapeError::RawHeadsNotSortedUnique);
        }
        Ok(())
    }
}

impl StoredRelationshipLaneQuarantine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_account: AccountId,
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        witness_hash: RelationshipLaneOverflowWitnessHash,
        state: RelationshipLaneQuarantineState,
        overflow_operation_id: Option<OperationId>,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersion::new(),
            local_account,
            event_account,
            peer_account,
            device_id,
            device_generation,
            witness_hash,
            state,
            overflow_operation_id,
        };
        value.validate_shape()?;
        Ok(value)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        validate_local_selector(self.local_account, self.event_account, self.peer_account)?;
        if self.device_generation == 0 {
            return Err(RelationshipStoreShapeError::InvalidDeviceGeneration);
        }
        validate_quarantine_state(self.state, self.overflow_operation_id)
    }
}

impl RelationshipSelectorQuarantine {
    pub fn new(
        local_account: AccountId,
        event_account: AccountId,
        peer_account: AccountId,
        witness_hash: RelationshipSelectorOverflowWitnessHash,
        state: RelationshipLaneQuarantineState,
        overflow_operation_id: Option<OperationId>,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersion::new(),
            local_account,
            event_account,
            peer_account,
            witness_hash,
            state,
            overflow_operation_id,
        };
        value.validate_shape()?;
        Ok(value)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        validate_local_selector(self.local_account, self.event_account, self.peer_account)?;
        validate_quarantine_state(self.state, self.overflow_operation_id)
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

impl RelationshipQuarantineEntry {
    #[must_use]
    pub fn lane(value: StoredRelationshipLaneQuarantine) -> Self {
        Self {
            version: WireVersion::new(),
            kind: RelationshipQuarantineEntryKind::LANE,
            lane: Some(value),
            selector: None,
            peer_gate: None,
        }
    }

    #[must_use]
    pub fn selector(value: RelationshipSelectorQuarantine) -> Self {
        Self {
            version: WireVersion::new(),
            kind: RelationshipQuarantineEntryKind::SELECTOR,
            lane: None,
            selector: Some(value),
            peer_gate: None,
        }
    }

    #[must_use]
    pub fn peer_gate(value: RelationshipPeerSafetyGate) -> Self {
        Self {
            version: WireVersion::new(),
            kind: RelationshipQuarantineEntryKind::PEER_GATE,
            lane: None,
            selector: None,
            peer_gate: Some(value),
        }
    }

    #[must_use]
    pub const fn lane_value(&self) -> Option<&StoredRelationshipLaneQuarantine> {
        self.lane.as_ref()
    }

    #[must_use]
    pub const fn selector_value(&self) -> Option<&RelationshipSelectorQuarantine> {
        self.selector.as_ref()
    }

    #[must_use]
    pub const fn peer_gate_value(&self) -> Option<&RelationshipPeerSafetyGate> {
        self.peer_gate.as_ref()
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        match (self.kind, &self.lane, &self.selector, &self.peer_gate) {
            (RelationshipQuarantineEntryKind::LANE, Some(value), None, None) => {
                value.validate_shape()
            }
            (RelationshipQuarantineEntryKind::SELECTOR, None, Some(value), None) => {
                value.validate_shape()
            }
            (RelationshipQuarantineEntryKind::PEER_GATE, None, None, Some(value)) => {
                value.validate_shape()
            }
            _ => Err(RelationshipStoreShapeError::QuarantineEntryKindMismatch),
        }
    }

    fn local_account(&self) -> Option<AccountId> {
        self.lane
            .as_ref()
            .map(|value| value.local_account)
            .or_else(|| self.selector.as_ref().map(|value| value.local_account))
            .or_else(|| self.peer_gate.as_ref().map(|value| value.local_account))
    }
}

impl RelationshipQuarantineSetHashBody {
    pub fn new(
        local_account: AccountId,
        entries: RelationshipQuarantineEntries,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersion::new(),
            local_account,
            entries,
        };
        value.validate_shape()?;
        Ok(value)
    }

    pub fn from_entries(
        local_account: AccountId,
        mut entries: Vec<RelationshipQuarantineEntry>,
    ) -> Result<Self, RelationshipStoreBuildError> {
        entries.sort_unstable_by(compare_quarantine_entries);
        Self::new(local_account, RelationshipQuarantineEntries::new(entries)?).map_err(Into::into)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        let mut lane_count = 0_u32;
        let mut selector_count = 0_u32;
        let mut peer_gate_count = 0_u32;
        for entry in self.entries.as_slice() {
            entry.validate_shape()?;
            if entry.local_account() != Some(self.local_account) {
                return Err(RelationshipStoreShapeError::QuarantineEntryAccountMismatch);
            }
            if entry.kind == RelationshipQuarantineEntryKind::LANE {
                lane_count += 1;
            } else if entry.kind == RelationshipQuarantineEntryKind::SELECTOR {
                selector_count += 1;
            } else {
                peer_gate_count += 1;
            }
        }
        validate_quarantine_counts(lane_count, selector_count, peer_gate_count)?;
        if !self
            .entries
            .as_slice()
            .windows(2)
            .all(|pair| compare_quarantine_entries(&pair[0], &pair[1]).is_lt())
        {
            return Err(RelationshipStoreShapeError::QuarantineEntriesNotSortedUnique);
        }
        Ok(())
    }
}

impl RelationshipQuarantineFrontier {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_account: AccountId,
        revision: u64,
        set_hash: RelationshipQuarantineSetHash,
        lane_count: u32,
        selector_count: u32,
        peer_gate_count: u32,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersion::new(),
            local_account,
            revision,
            set_hash,
            lane_count,
            selector_count,
            peer_gate_count,
        };
        value.validate_shape()?;
        Ok(value)
    }

    pub fn empty(local_account: AccountId) -> Result<Self, CanonicalWireError> {
        let body = RelationshipQuarantineSetHashBody::new(
            local_account,
            RelationshipQuarantineEntries::new(Vec::new())
                .expect("an empty bounded quarantine set always fits"),
        )
        .expect("an empty quarantine set has valid shape");
        Ok(Self {
            version: WireVersion::new(),
            local_account,
            revision: 0,
            set_hash: derive_relationship_quarantine_set_hash(&body)?,
            lane_count: 0,
            selector_count: 0,
            peer_gate_count: 0,
        })
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        let count = u64::from(self.lane_count)
            + u64::from(self.selector_count)
            + u64::from(self.peer_gate_count);
        validate_quarantine_counts(self.lane_count, self.selector_count, self.peer_gate_count)?;
        let empty = Self::empty(self.local_account)
            .map_err(|_| RelationshipStoreShapeError::InvalidEmptyQuarantineFrontier)?;
        if count == 0 {
            if self.set_hash != empty.set_hash {
                return Err(RelationshipStoreShapeError::InvalidEmptyQuarantineFrontier);
            }
        } else {
            if self.revision == 0 {
                return Err(RelationshipStoreShapeError::NonemptyQuarantineFrontierRevision);
            }
            if self.set_hash == empty.set_hash {
                return Err(RelationshipStoreShapeError::NonemptyQuarantineFrontierHash);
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

pub fn derive_relationship_quarantine_set_hash(
    body: &RelationshipQuarantineSetHashBody,
) -> Result<RelationshipQuarantineSetHash, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipQuarantineSetHash::from_bytes(
        blake3::derive_key(QUARANTINE_SET_CONTEXT, &canonical),
    ))
}

fn validate_local_selector(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
) -> Result<(), RelationshipStoreShapeError> {
    if event_account == peer_account {
        return Err(RelationshipStoreShapeError::OwnerEqualsPeer);
    }
    if local_account != event_account && local_account != peer_account {
        return Err(RelationshipStoreShapeError::LocalAccountOutsideSelector);
    }
    Ok(())
}

fn validate_quarantine_state(
    state: RelationshipLaneQuarantineState,
    overflow_operation_id: Option<OperationId>,
) -> Result<(), RelationshipStoreShapeError> {
    match (state, overflow_operation_id) {
        (RelationshipLaneQuarantineState::UNPUBLISHED, None)
        | (RelationshipLaneQuarantineState::PUBLISHED, Some(_)) => Ok(()),
        _ => Err(RelationshipStoreShapeError::QuarantineStateOperationMismatch),
    }
}

fn validate_quarantine_counts(
    lane_count: u32,
    selector_count: u32,
    peer_gate_count: u32,
) -> Result<(), RelationshipStoreShapeError> {
    if lane_count > RELATIONSHIP_LANE_QUARANTINE_ENTRIES as u32 {
        return Err(RelationshipStoreShapeError::LaneQuarantineCountOverflow);
    }
    if selector_count > RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES as u32 {
        return Err(RelationshipStoreShapeError::SelectorQuarantineCountOverflow);
    }
    if peer_gate_count > RELATIONSHIP_PEER_GATE_ENTRIES as u32 {
        return Err(RelationshipStoreShapeError::PeerGateCountOverflow);
    }
    let count = u64::from(lane_count) + u64::from(selector_count) + u64::from(peer_gate_count);
    if count > RELATIONSHIP_QUARANTINE_ENTRIES as u64 {
        return Err(RelationshipStoreShapeError::QuarantineCountOverflow);
    }
    Ok(())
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

fn compare_quarantine_entries(
    left: &RelationshipQuarantineEntry,
    right: &RelationshipQuarantineEntry,
) -> Ordering {
    left.kind.code().cmp(&right.kind.code()).then_with(|| {
        if left.kind == RelationshipQuarantineEntryKind::LANE {
            let key = |entry: &RelationshipQuarantineEntry| {
                entry.lane.as_ref().map(|value| {
                    (
                        value.local_account,
                        value.event_account,
                        value.peer_account,
                        value.device_id,
                        value.device_generation,
                    )
                })
            };
            key(left).cmp(&key(right))
        } else if left.kind == RelationshipQuarantineEntryKind::SELECTOR {
            let key = |entry: &RelationshipQuarantineEntry| {
                entry
                    .selector
                    .as_ref()
                    .map(|value| (value.local_account, value.event_account, value.peer_account))
            };
            key(left).cmp(&key(right))
        } else {
            let key = |entry: &RelationshipQuarantineEntry| {
                entry
                    .peer_gate
                    .as_ref()
                    .map(|value| (value.local_account, value.document_id))
            };
            key(left).cmp(&key(right))
        }
    })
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

const RELATIONSHIP_LANE_EVENTS_U16: u16 = RELATIONSHIP_LANE_EVENTS as u16;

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
    #[error("relationship quarantine state does not match overflow operation presence")]
    QuarantineStateOperationMismatch,
    #[error("relationship peer safety gate has no active gate or hold")]
    InactivePeerSafetyGate,
    #[error("relationship document id does not match local account, peer, and generation one")]
    InvalidRelationshipDocumentId,
    #[error("relationship peer hold selector does not match its safety gate")]
    PeerHoldSelectorMismatch,
    #[error("relationship quarantine entry kind does not match exactly one value")]
    QuarantineEntryKindMismatch,
    #[error("relationship quarantine entry local account does not match set account")]
    QuarantineEntryAccountMismatch,
    #[error("relationship quarantine entries must be raw-key sorted and unique")]
    QuarantineEntriesNotSortedUnique,
    #[error("relationship quarantine counts exceed the bounded entry set")]
    QuarantineCountOverflow,
    #[error("relationship lane quarantine count exceeds 32,768")]
    LaneQuarantineCountOverflow,
    #[error("relationship selector quarantine count exceeds 1,024")]
    SelectorQuarantineCountOverflow,
    #[error("relationship peer safety gate count exceeds 512")]
    PeerGateCountOverflow,
    #[error("empty relationship quarantine frontier has invalid revision, hash, or counts")]
    InvalidEmptyQuarantineFrontier,
    #[error("nonempty relationship quarantine frontier requires a nonzero revision")]
    NonemptyQuarantineFrontierRevision,
    #[error("nonempty relationship quarantine frontier uses the canonical empty-set hash")]
    NonemptyQuarantineFrontierHash,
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
    RelationshipLaneEventSetHashBody,
    "relationship-lane-event-set-hash-body-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipLaneEventSetHashBody::validate_shape
);
canonical_body!(
    StoredRelationshipLaneReduction,
    "relationship-lane-reduction-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    StoredRelationshipLaneReduction::validate_shape
);
canonical_body!(
    StoredRelationshipLaneQuarantine,
    "relationship-lane-quarantine-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    StoredRelationshipLaneQuarantine::validate_shape
);
canonical_body!(
    RelationshipSelectorQuarantine,
    "relationship-selector-quarantine-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipSelectorQuarantine::validate_shape
);
canonical_body!(
    RelationshipPeerHold,
    "relationship-peer-hold-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipPeerHold::validate_shape
);
canonical_body!(
    RelationshipPeerSafetyGate,
    "relationship-peer-safety-gate-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipPeerSafetyGate::validate_shape
);
canonical_body!(
    RelationshipQuarantineEntry,
    "relationship-quarantine-entry-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipQuarantineEntry::validate_shape
);
canonical_body!(
    RelationshipQuarantineSetHashBody,
    "relationship-quarantine-set-hash-body-v1",
    RELATIONSHIP_QUARANTINE_SET_BODY_BYTES,
    RelationshipQuarantineSetHashBody::validate_shape
);
canonical_body!(
    RelationshipQuarantineFrontier,
    "relationship-quarantine-frontier-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipQuarantineFrontier::validate_shape
);

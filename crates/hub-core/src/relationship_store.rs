//! Canonical persisted relationship event-set and lane-reduction records.

use std::cmp::Ordering;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedVec, LimitError},
    codec::{
        CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    document_v2::{RelationshipDocumentIdBodyV1, derive_relationship_document_id},
    ids::{AccountId, DeviceId, DocumentId, OperationId, RelationshipEventId},
    limits::{RELATIONSHIP_LANE_EVENTS, SIGNED_OP_DOMAIN_PAYLOAD_BYTES},
    relationship::SignedRelationshipEventV1,
    relationship_policy::{
        RelationshipLaneOverflowWitnessHashV1, RelationshipSelectorOverflowWitnessHashV1,
    },
    wire::WireVersionV1,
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
    RelationshipSignedEventDigestV1
);
fixed_hash!(
    /// Commitment to one exact bounded relationship lane event set.
    RelationshipLaneEventSetHashV1
);
fixed_hash!(
    /// Commitment to the complete local relationship quarantine set.
    RelationshipQuarantineSetHashV1
);

pub type RelationshipLaneEventSetEntriesV1 =
    BoundedVec<RelationshipLaneEventSetEntryV1, RELATIONSHIP_LANE_EVENTS>;
pub type RelationshipLaneRawHeadsV1 = BoundedVec<RelationshipEventId, RELATIONSHIP_LANE_EVENTS>;
pub type RelationshipQuarantineEntriesV1 =
    BoundedVec<RelationshipQuarantineEntryV1, RELATIONSHIP_QUARANTINE_ENTRIES>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RelationshipLaneEventSetEntryV1 {
    pub event_id: RelationshipEventId,
    pub event_digest: RelationshipSignedEventDigestV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneEventSetHashBodyV1 {
    pub version: WireVersionV1,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub entries: RelationshipLaneEventSetEntriesV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelationshipLaneReductionOutcomeV1(u16);

impl RelationshipLaneReductionOutcomeV1 {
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

impl Serialize for RelationshipLaneReductionOutcomeV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RelationshipLaneReductionOutcomeV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unknown RelationshipLaneReductionOutcomeV1 code: {code}")]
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
pub struct RelationshipLaneReductionV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub event_set_hash: RelationshipLaneEventSetHashV1,
    pub outcome: RelationshipLaneReductionOutcomeV1,
    pub common_seq: u16,
    pub common_head: Option<RelationshipEventId>,
    pub raw_heads: RelationshipLaneRawHeadsV1,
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
    RelationshipLaneQuarantineStateV1,
    UnknownRelationshipLaneQuarantineState,
    "unknown RelationshipLaneQuarantineStateV1 code: {code}",
    { 1 => UNPUBLISHED, 2 => PUBLISHED }
);
closed_u16!(
    RelationshipQuarantineEntryKindV1,
    UnknownRelationshipQuarantineEntryKind,
    "unknown RelationshipQuarantineEntryKindV1 code: {code}",
    { 1 => LANE, 2 => SELECTOR, 3 => PEER_GATE }
);
closed_u16!(
    RelationshipPeerHoldReasonV1,
    UnknownRelationshipPeerHoldReason,
    "unknown RelationshipPeerHoldReasonV1 code: {code}",
    {
        1 => GOVERNANCE_CAPACITY,
        2 => DOCUMENT_CAPACITY,
        3 => RELATIONSHIP_CAPACITY,
        4 => AUTHORITY_CHANGED,
    }
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneQuarantineV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub witness_hash: RelationshipLaneOverflowWitnessHashV1,
    pub state: RelationshipLaneQuarantineStateV1,
    pub overflow_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipSelectorQuarantineV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub witness_hash: RelationshipSelectorOverflowWitnessHashV1,
    pub state: RelationshipLaneQuarantineStateV1,
    pub overflow_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipPeerHoldV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub document_id: DocumentId,
    pub peer_account: AccountId,
    pub reason: RelationshipPeerHoldReasonV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipPeerSafetyGateV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub document_id: DocumentId,
    pub peer_account: AccountId,
    pub publication_gate_count: u32,
    pub hold: Option<RelationshipPeerHoldV1>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipQuarantineEntryV1 {
    pub version: WireVersionV1,
    pub kind: RelationshipQuarantineEntryKindV1,
    pub lane: Option<RelationshipLaneQuarantineV1>,
    pub selector: Option<RelationshipSelectorQuarantineV1>,
    pub peer_gate: Option<RelationshipPeerSafetyGateV1>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipQuarantineSetHashBodyV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub entries: RelationshipQuarantineEntriesV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipQuarantineFrontierV1 {
    pub version: WireVersionV1,
    pub local_account: AccountId,
    pub revision: u64,
    pub set_hash: RelationshipQuarantineSetHashV1,
    pub lane_count: u32,
    pub selector_count: u32,
    pub peer_gate_count: u32,
}

impl RelationshipLaneEventSetEntryV1 {
    pub fn from_event(event: &SignedRelationshipEventV1) -> Result<Self, CanonicalWireError> {
        Ok(Self {
            event_id: event.unsigned.event_id,
            event_digest: derive_relationship_signed_event_digest(event)?,
        })
    }
}

impl RelationshipLaneEventSetHashBodyV1 {
    pub fn new(
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        entries: RelationshipLaneEventSetEntriesV1,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let body = Self {
            version: WireVersionV1::new(),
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
        events: &[SignedRelationshipEventV1],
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
            .map(RelationshipLaneEventSetEntryV1::from_event)
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_unstable_by_key(|entry| entry.event_id);
        let entries = RelationshipLaneEventSetEntriesV1::new(entries)?;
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

impl RelationshipLaneReductionV1 {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_account: AccountId,
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        event_set_hash: RelationshipLaneEventSetHashV1,
        outcome: RelationshipLaneReductionOutcomeV1,
        common_seq: u16,
        common_head: Option<RelationshipEventId>,
        raw_heads: RelationshipLaneRawHeadsV1,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let reduction = Self {
            version: WireVersionV1::new(),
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

impl RelationshipLaneQuarantineV1 {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_account: AccountId,
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        witness_hash: RelationshipLaneOverflowWitnessHashV1,
        state: RelationshipLaneQuarantineStateV1,
        overflow_operation_id: Option<OperationId>,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersionV1::new(),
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

impl RelationshipSelectorQuarantineV1 {
    pub fn new(
        local_account: AccountId,
        event_account: AccountId,
        peer_account: AccountId,
        witness_hash: RelationshipSelectorOverflowWitnessHashV1,
        state: RelationshipLaneQuarantineStateV1,
        overflow_operation_id: Option<OperationId>,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersionV1::new(),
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

impl RelationshipPeerHoldV1 {
    pub fn new(
        local_account: AccountId,
        document_id: DocumentId,
        peer_account: AccountId,
        reason: RelationshipPeerHoldReasonV1,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersionV1::new(),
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

impl RelationshipPeerSafetyGateV1 {
    pub fn new(
        local_account: AccountId,
        document_id: DocumentId,
        peer_account: AccountId,
        publication_gate_count: u32,
        hold: Option<RelationshipPeerHoldV1>,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersionV1::new(),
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

impl RelationshipQuarantineEntryV1 {
    #[must_use]
    pub fn lane(value: RelationshipLaneQuarantineV1) -> Self {
        Self {
            version: WireVersionV1::new(),
            kind: RelationshipQuarantineEntryKindV1::LANE,
            lane: Some(value),
            selector: None,
            peer_gate: None,
        }
    }

    #[must_use]
    pub fn selector(value: RelationshipSelectorQuarantineV1) -> Self {
        Self {
            version: WireVersionV1::new(),
            kind: RelationshipQuarantineEntryKindV1::SELECTOR,
            lane: None,
            selector: Some(value),
            peer_gate: None,
        }
    }

    #[must_use]
    pub fn peer_gate(value: RelationshipPeerSafetyGateV1) -> Self {
        Self {
            version: WireVersionV1::new(),
            kind: RelationshipQuarantineEntryKindV1::PEER_GATE,
            lane: None,
            selector: None,
            peer_gate: Some(value),
        }
    }

    #[must_use]
    pub const fn lane_value(&self) -> Option<&RelationshipLaneQuarantineV1> {
        self.lane.as_ref()
    }

    #[must_use]
    pub const fn selector_value(&self) -> Option<&RelationshipSelectorQuarantineV1> {
        self.selector.as_ref()
    }

    #[must_use]
    pub const fn peer_gate_value(&self) -> Option<&RelationshipPeerSafetyGateV1> {
        self.peer_gate.as_ref()
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipStoreShapeError> {
        match (self.kind, &self.lane, &self.selector, &self.peer_gate) {
            (RelationshipQuarantineEntryKindV1::LANE, Some(value), None, None) => {
                value.validate_shape()
            }
            (RelationshipQuarantineEntryKindV1::SELECTOR, None, Some(value), None) => {
                value.validate_shape()
            }
            (RelationshipQuarantineEntryKindV1::PEER_GATE, None, None, Some(value)) => {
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

impl RelationshipQuarantineSetHashBodyV1 {
    pub fn new(
        local_account: AccountId,
        entries: RelationshipQuarantineEntriesV1,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersionV1::new(),
            local_account,
            entries,
        };
        value.validate_shape()?;
        Ok(value)
    }

    pub fn from_entries(
        local_account: AccountId,
        mut entries: Vec<RelationshipQuarantineEntryV1>,
    ) -> Result<Self, RelationshipStoreBuildError> {
        entries.sort_unstable_by(compare_quarantine_entries);
        Self::new(
            local_account,
            RelationshipQuarantineEntriesV1::new(entries)?,
        )
        .map_err(Into::into)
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
            if entry.kind == RelationshipQuarantineEntryKindV1::LANE {
                lane_count += 1;
            } else if entry.kind == RelationshipQuarantineEntryKindV1::SELECTOR {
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

impl RelationshipQuarantineFrontierV1 {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_account: AccountId,
        revision: u64,
        set_hash: RelationshipQuarantineSetHashV1,
        lane_count: u32,
        selector_count: u32,
        peer_gate_count: u32,
    ) -> Result<Self, RelationshipStoreShapeError> {
        let value = Self {
            version: WireVersionV1::new(),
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
        let body = RelationshipQuarantineSetHashBodyV1::new(
            local_account,
            RelationshipQuarantineEntriesV1::new(Vec::new())
                .expect("an empty bounded quarantine set always fits"),
        )
        .expect("an empty quarantine set has valid shape");
        Ok(Self {
            version: WireVersionV1::new(),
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
    event: &SignedRelationshipEventV1,
) -> Result<RelationshipSignedEventDigestV1, CanonicalWireError> {
    let canonical = encode_canonical_body(event)?;
    Ok(RelationshipSignedEventDigestV1::from_bytes(
        blake3::derive_key(SIGNED_EVENT_DIGEST_CONTEXT, &canonical),
    ))
}

pub fn derive_relationship_lane_event_set_hash(
    body: &RelationshipLaneEventSetHashBodyV1,
) -> Result<RelationshipLaneEventSetHashV1, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipLaneEventSetHashV1::from_bytes(
        blake3::derive_key(LANE_EVENT_SET_CONTEXT, &canonical),
    ))
}

pub fn derive_relationship_quarantine_set_hash(
    body: &RelationshipQuarantineSetHashBodyV1,
) -> Result<RelationshipQuarantineSetHashV1, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipQuarantineSetHashV1::from_bytes(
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
    state: RelationshipLaneQuarantineStateV1,
    overflow_operation_id: Option<OperationId>,
) -> Result<(), RelationshipStoreShapeError> {
    match (state, overflow_operation_id) {
        (RelationshipLaneQuarantineStateV1::UNPUBLISHED, None)
        | (RelationshipLaneQuarantineStateV1::PUBLISHED, Some(_)) => Ok(()),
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
    let body = RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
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
    left: &RelationshipQuarantineEntryV1,
    right: &RelationshipQuarantineEntryV1,
) -> Ordering {
    left.kind.code().cmp(&right.kind.code()).then_with(|| {
        if left.kind == RelationshipQuarantineEntryKindV1::LANE {
            let key = |entry: &RelationshipQuarantineEntryV1| {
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
        } else if left.kind == RelationshipQuarantineEntryKindV1::SELECTOR {
            let key = |entry: &RelationshipQuarantineEntryV1| {
                entry
                    .selector
                    .as_ref()
                    .map(|value| (value.local_account, value.event_account, value.peer_account))
            };
            key(left).cmp(&key(right))
        } else {
            let key = |entry: &RelationshipQuarantineEntryV1| {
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

fn strictly_sorted_by_event_id(entries: &[RelationshipLaneEventSetEntryV1]) -> bool {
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
    RelationshipLaneEventSetHashBodyV1,
    "relationship-lane-event-set-hash-body-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipLaneEventSetHashBodyV1::validate_shape
);
canonical_body!(
    RelationshipLaneReductionV1,
    "relationship-lane-reduction-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipLaneReductionV1::validate_shape
);
canonical_body!(
    RelationshipLaneQuarantineV1,
    "relationship-lane-quarantine-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipLaneQuarantineV1::validate_shape
);
canonical_body!(
    RelationshipSelectorQuarantineV1,
    "relationship-selector-quarantine-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipSelectorQuarantineV1::validate_shape
);
canonical_body!(
    RelationshipPeerHoldV1,
    "relationship-peer-hold-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipPeerHoldV1::validate_shape
);
canonical_body!(
    RelationshipPeerSafetyGateV1,
    "relationship-peer-safety-gate-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipPeerSafetyGateV1::validate_shape
);
canonical_body!(
    RelationshipQuarantineEntryV1,
    "relationship-quarantine-entry-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipQuarantineEntryV1::validate_shape
);
canonical_body!(
    RelationshipQuarantineSetHashBodyV1,
    "relationship-quarantine-set-hash-body-v1",
    RELATIONSHIP_QUARANTINE_SET_BODY_BYTES,
    RelationshipQuarantineSetHashBodyV1::validate_shape
);
canonical_body!(
    RelationshipQuarantineFrontierV1,
    "relationship-quarantine-frontier-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    RelationshipQuarantineFrontierV1::validate_shape
);

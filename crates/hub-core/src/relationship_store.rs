//! Canonical persisted relationship event-set and lane-reduction records.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedVec, LimitError},
    codec::{
        CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    ids::{AccountId, DeviceId, RelationshipEventId},
    limits::{RELATIONSHIP_LANE_EVENTS, SIGNED_OP_DOMAIN_PAYLOAD_BYTES},
    relationship::SignedRelationshipEventV1,
    wire::WireVersionV1,
};

const SIGNED_EVENT_DIGEST_CONTEXT: &str = "hub.relationship-signed-event-digest.v1";
const LANE_EVENT_SET_CONTEXT: &str = "hub.relationship-lane-event-set.v1";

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

pub type RelationshipLaneEventSetEntriesV1 =
    BoundedVec<RelationshipLaneEventSetEntryV1, RELATIONSHIP_LANE_EVENTS>;
pub type RelationshipLaneRawHeadsV1 = BoundedVec<RelationshipEventId, RELATIONSHIP_LANE_EVENTS>;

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
    ($type:ty, $name:literal, $validator:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = SIGNED_OP_DOMAIN_PAYLOAD_BYTES;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    RelationshipLaneEventSetHashBodyV1,
    "relationship-lane-event-set-hash-body-v1",
    RelationshipLaneEventSetHashBodyV1::validate_shape
);
canonical_body!(
    RelationshipLaneReductionV1,
    "relationship-lane-reduction-v1",
    RelationshipLaneReductionV1::validate_shape
);

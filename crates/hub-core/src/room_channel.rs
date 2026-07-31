//! Canonical channel metadata and segment-index operation bodies.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body, private,
    },
    ids::{RoomCategoryId, RoomChannelId, RoomId, RoomOperationId, RoomSegmentId},
    limits::{
        DOCUMENT_SYNC_HEADS, ROOM_CHANNEL_ACTION_BYTES, ROOM_CHANNEL_NAME_BYTES,
        ROOM_CHANNEL_TOPIC_BYTES, ROOM_SEGMENT_INDEX_ACTION_BYTES,
    },
    room_category::{RoomCategoryIdBody, derive_room_category_id},
    room_document::{
        RoomChannelIdBody, RoomSegmentIdBody, derive_room_channel_id, derive_room_segment_id,
    },
    room_operation::{RoomOperationKind, SignedRoomOperation},
    room_retention::RoomRetentionCheckpoint,
    wire::WireVersion,
};

pub type RoomChannelName = BoundedString<ROOM_CHANNEL_NAME_BYTES>;
pub type RoomChannelTopic = BoundedString<ROOM_CHANNEL_TOPIC_BYTES>;
pub type RoomSegmentHeads = BoundedVec<[u8; 32], DOCUMENT_SYNC_HEADS>;

macro_rules! closed_code {
    ($name:ident, $error:ident, {$($constant:ident = $code:literal),+ $(,)?}) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u16);

        impl $name {
            $(pub const $constant: Self = Self($code);)+

            #[must_use]
            pub const fn code(self) -> u16 { self.0 }

            pub const fn from_code(code: u16) -> Result<Self, RoomChannelShapeError> {
                match code {
                    $($code => Ok(Self::$constant),)+
                    _ => Err(RoomChannelShapeError::$error),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where S: Serializer {
                serializer.serialize_u16(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where D: Deserializer<'de> {
                Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }
    };
}

closed_code!(RoomChannelKind, UnknownChannelKind, { TEXT = 1 });
closed_code!(RoomChannelMetadataTargetKind, UnknownMetadataTarget, {
    CHANNEL = 1,
    CATEGORY = 2,
});
closed_code!(RoomChannelActionKind, UnknownChannelAction, {
    CREATED = 1,
    UPDATED = 2,
    ARCHIVED = 3,
});
closed_code!(RoomCategoryActionKind, UnknownCategoryAction, {
    CREATED = 1,
    UPDATED = 2,
    ARCHIVED = 3,
});
closed_code!(RoomChannelCategoryChangeKind, UnknownCategoryChange, {
    UNCHANGED = 1,
    CLEAR = 2,
    SET = 3,
});
closed_code!(RoomSegmentIndexActionKind, UnknownSegmentIndexAction, {
    OPENED = 1,
    SEALED = 2,
    RETENTION_ADVANCED = 3,
});

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelMetadataAction {
    pub version: WireVersion,
    pub target_kind: RoomChannelMetadataTargetKind,
    pub channel: Option<RoomChannelAction>,
    pub category: Option<RoomCategoryAction>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelAction {
    pub version: WireVersion,
    pub action_kind: RoomChannelActionKind,
    pub channel_kind: RoomChannelKind,
    pub channel_id: RoomChannelId,
    pub channel_id_body: Option<RoomChannelIdBody>,
    pub name: Option<RoomChannelName>,
    pub topic: Option<RoomChannelTopic>,
    pub position: Option<u32>,
    pub category_change_kind: RoomChannelCategoryChangeKind,
    pub category_id: Option<RoomCategoryId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryAction {
    pub version: WireVersion,
    pub action_kind: RoomCategoryActionKind,
    pub category_id: RoomCategoryId,
    pub category_id_body: Option<RoomCategoryIdBody>,
    pub name: Option<RoomChannelName>,
    pub position: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSegmentCheckpoint {
    pub version: WireVersion,
    pub segment_id: RoomSegmentId,
    pub segment_sequence: u64,
    pub operation_count: u32,
    pub operation_bytes: u32,
    pub snapshot_hash: [u8; 32],
    pub heads: RoomSegmentHeads,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSegmentIndexAction {
    pub version: WireVersion,
    pub action_kind: RoomSegmentIndexActionKind,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub index_generation: u32,
    pub index_sequence: u64,
    pub previous_index_operation_id: Option<RoomOperationId>,
    pub segment_id: Option<RoomSegmentId>,
    pub segment_body: Option<RoomSegmentIdBody>,
    pub checkpoint: Option<RoomSegmentCheckpoint>,
    pub retention_checkpoint: Option<RoomRetentionCheckpoint>,
}

impl RoomChannelMetadataAction {
    pub fn validate_shape(&self) -> Result<(), RoomChannelShapeError> {
        match self.target_kind {
            RoomChannelMetadataTargetKind::CHANNEL => {
                let channel = self
                    .channel
                    .as_ref()
                    .ok_or(RoomChannelShapeError::InvalidMetadataTarget)?;
                if self.category.is_some() {
                    return Err(RoomChannelShapeError::InvalidMetadataTarget);
                }
                channel.validate_shape()
            }
            RoomChannelMetadataTargetKind::CATEGORY => {
                let category = self
                    .category
                    .as_ref()
                    .ok_or(RoomChannelShapeError::InvalidMetadataTarget)?;
                if self.channel.is_some() {
                    return Err(RoomChannelShapeError::InvalidMetadataTarget);
                }
                category.validate_shape()
            }
            _ => Err(RoomChannelShapeError::UnknownMetadataTarget),
        }
    }
}

impl RoomChannelAction {
    pub fn validate_shape(&self) -> Result<(), RoomChannelShapeError> {
        if self.channel_kind != RoomChannelKind::TEXT {
            return Err(RoomChannelShapeError::UnknownChannelKind);
        }
        if self.channel_id.as_bytes() == &[0; 32] {
            return Err(RoomChannelShapeError::ZeroChannelId);
        }
        match self.action_kind {
            RoomChannelActionKind::CREATED => {
                let body = self
                    .channel_id_body
                    .ok_or(RoomChannelShapeError::InvalidChannelCreate)?;
                if derive_room_channel_id(&body)
                    .map_err(|_| RoomChannelShapeError::InvalidChannelCreate)?
                    != self.channel_id
                    || self
                        .name
                        .as_ref()
                        .is_none_or(|name| !valid_name(name.as_str()))
                    || self.position.is_none()
                    || self
                        .topic
                        .as_ref()
                        .is_some_and(|topic| !valid_topic(topic.as_str()))
                    || !matches!(
                        self.category_change_kind,
                        RoomChannelCategoryChangeKind::CLEAR | RoomChannelCategoryChangeKind::SET
                    )
                {
                    return Err(RoomChannelShapeError::InvalidChannelCreate);
                }
            }
            RoomChannelActionKind::UPDATED => {
                if self.channel_id_body.is_some()
                    || (self.name.is_none()
                        && self.topic.is_none()
                        && self.position.is_none()
                        && self.category_change_kind == RoomChannelCategoryChangeKind::UNCHANGED)
                    || self
                        .name
                        .as_ref()
                        .is_some_and(|name| !valid_name(name.as_str()))
                    || self
                        .topic
                        .as_ref()
                        .is_some_and(|topic| !valid_topic(topic.as_str()))
                {
                    return Err(RoomChannelShapeError::InvalidChannelUpdate);
                }
            }
            RoomChannelActionKind::ARCHIVED => {
                if self.channel_id_body.is_some()
                    || self.name.is_some()
                    || self.topic.is_some()
                    || self.position.is_some()
                    || self.category_change_kind != RoomChannelCategoryChangeKind::UNCHANGED
                {
                    return Err(RoomChannelShapeError::InvalidChannelArchive);
                }
            }
            _ => return Err(RoomChannelShapeError::UnknownChannelAction),
        }
        validate_category_change(self.category_change_kind, self.category_id)?;
        Ok(())
    }
}

impl RoomCategoryAction {
    pub fn validate_shape(&self) -> Result<(), RoomChannelShapeError> {
        if self.category_id.as_bytes() == &[0; 32] {
            return Err(RoomChannelShapeError::ZeroCategoryId);
        }
        match self.action_kind {
            RoomCategoryActionKind::CREATED => {
                let body = self
                    .category_id_body
                    .ok_or(RoomChannelShapeError::InvalidCategoryCreate)?;
                if derive_room_category_id(&body)
                    .map_err(|_| RoomChannelShapeError::InvalidCategoryCreate)?
                    != self.category_id
                    || self
                        .name
                        .as_ref()
                        .is_none_or(|name| !valid_name(name.as_str()))
                    || self.position.is_none()
                {
                    return Err(RoomChannelShapeError::InvalidCategoryCreate);
                }
            }
            RoomCategoryActionKind::UPDATED => {
                if self.category_id_body.is_some()
                    || (self.name.is_none() && self.position.is_none())
                    || self
                        .name
                        .as_ref()
                        .is_some_and(|name| !valid_name(name.as_str()))
                {
                    return Err(RoomChannelShapeError::InvalidCategoryUpdate);
                }
            }
            RoomCategoryActionKind::ARCHIVED => {
                if self.category_id_body.is_some() || self.name.is_some() || self.position.is_some()
                {
                    return Err(RoomChannelShapeError::InvalidCategoryArchive);
                }
            }
            _ => return Err(RoomChannelShapeError::UnknownCategoryAction),
        }
        Ok(())
    }
}

impl RoomSegmentCheckpoint {
    pub fn validate_shape(&self) -> Result<(), RoomChannelShapeError> {
        if self.segment_id.as_bytes() == &[0; 32]
            || self.segment_sequence == 0
            || self.operation_count == 0
            || self.operation_bytes == 0
            || self.snapshot_hash == [0; 32]
            || self.heads.is_empty()
            || !self
                .heads
                .as_slice()
                .windows(2)
                .all(|pair| pair[0] < pair[1])
        {
            return Err(RoomChannelShapeError::InvalidSegmentCheckpoint);
        }
        Ok(())
    }
}

impl RoomSegmentIndexAction {
    pub fn validate_shape(&self) -> Result<(), RoomChannelShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.channel_id.as_bytes() == &[0; 32]
            || self.index_generation == 0
        {
            return Err(RoomChannelShapeError::InvalidSegmentScope);
        }
        match (self.index_sequence, self.previous_index_operation_id) {
            (1, None) => {}
            (2.., Some(operation_id)) if operation_id.as_bytes() != &[0; 32] => {}
            _ => return Err(RoomChannelShapeError::InvalidSegmentIndexChain),
        }
        match self.action_kind {
            RoomSegmentIndexActionKind::OPENED => {
                let body = self
                    .segment_body
                    .ok_or(RoomChannelShapeError::InvalidSegmentOpen)?;
                let segment_id = self
                    .segment_id
                    .ok_or(RoomChannelShapeError::InvalidSegmentOpen)?;
                if body.room_id != self.room_id
                    || body.channel_id != self.channel_id
                    || derive_room_segment_id(&body)
                        .map_err(|_| RoomChannelShapeError::InvalidSegmentOpen)?
                        != segment_id
                    || self.checkpoint.is_some()
                    || self.retention_checkpoint.is_some()
                {
                    return Err(RoomChannelShapeError::InvalidSegmentOpen);
                }
            }
            RoomSegmentIndexActionKind::SEALED => {
                let segment_id = self
                    .segment_id
                    .ok_or(RoomChannelShapeError::InvalidSegmentSeal)?;
                let checkpoint = self
                    .checkpoint
                    .as_ref()
                    .ok_or(RoomChannelShapeError::InvalidSegmentSeal)?;
                checkpoint.validate_shape()?;
                if checkpoint.segment_id != segment_id
                    || self.segment_body.is_some()
                    || self.retention_checkpoint.is_some()
                {
                    return Err(RoomChannelShapeError::InvalidSegmentSeal);
                }
            }
            RoomSegmentIndexActionKind::RETENTION_ADVANCED => {
                if self.segment_id.is_some()
                    || self.segment_body.is_some()
                    || self.checkpoint.is_some()
                {
                    return Err(RoomChannelShapeError::InvalidRetentionAdvance);
                }
                let checkpoint = self
                    .retention_checkpoint
                    .as_ref()
                    .ok_or(RoomChannelShapeError::InvalidRetentionAdvance)?;
                checkpoint
                    .validate_shape()
                    .map_err(|_| RoomChannelShapeError::InvalidRetentionAdvance)?;
                if checkpoint.room_id != self.room_id
                    || checkpoint.channel_id != self.channel_id
                    || checkpoint.next_index_generation != self.index_generation
                {
                    return Err(RoomChannelShapeError::InvalidRetentionAdvance);
                }
            }
            _ => return Err(RoomChannelShapeError::UnknownSegmentIndexAction),
        }
        Ok(())
    }
}

pub fn decode_room_channel_action(
    operation: &SignedRoomOperation,
) -> Result<RoomChannelAction, RoomChannelShapeError> {
    let mut metadata = decode_room_channel_metadata_action(operation)?;
    if metadata.target_kind != RoomChannelMetadataTargetKind::CHANNEL {
        return Err(RoomChannelShapeError::WrongMetadataTarget);
    }
    metadata
        .channel
        .take()
        .ok_or(RoomChannelShapeError::InvalidMetadataTarget)
}

pub fn encode_room_channel_action(
    action: &RoomChannelAction,
) -> Result<Vec<u8>, CanonicalWireError> {
    encode_canonical_body(&RoomChannelMetadataAction {
        version: WireVersion::new(),
        target_kind: RoomChannelMetadataTargetKind::CHANNEL,
        channel: Some(action.clone()),
        category: None,
    })
}

pub fn decode_room_channel_metadata_action(
    operation: &SignedRoomOperation,
) -> Result<RoomChannelMetadataAction, RoomChannelShapeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomChannelShapeError::InvalidOperation)?;
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::CHANNEL {
        return Err(RoomChannelShapeError::WrongOperationKind);
    }
    let action: RoomChannelMetadataAction =
        decode_canonical_body(operation.unsigned.id_body.operation_body.as_slice())
            .map_err(|_| RoomChannelShapeError::InvalidActionBody)?;
    if action
        .channel
        .as_ref()
        .and_then(|channel| channel.channel_id_body)
        .is_some_and(|body| body.room_id != operation.unsigned.id_body.room_id)
    {
        return Err(RoomChannelShapeError::InvalidChannelScope);
    }
    if action
        .category
        .as_ref()
        .and_then(|category| category.category_id_body)
        .is_some_and(|body| body.room_id != operation.unsigned.id_body.room_id)
    {
        return Err(RoomChannelShapeError::InvalidCategoryScope);
    }
    Ok(action)
}

pub fn decode_room_segment_index_action(
    operation: &SignedRoomOperation,
) -> Result<RoomSegmentIndexAction, RoomChannelShapeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomChannelShapeError::InvalidOperation)?;
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::CHANNEL {
        return Err(RoomChannelShapeError::WrongOperationKind);
    }
    let action: RoomSegmentIndexAction =
        decode_canonical_body(operation.unsigned.id_body.operation_body.as_slice())
            .map_err(|_| RoomChannelShapeError::InvalidActionBody)?;
    if action.room_id != operation.unsigned.id_body.room_id {
        return Err(RoomChannelShapeError::InvalidSegmentScope);
    }
    Ok(action)
}

fn valid_name(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

fn valid_topic(value: &str) -> bool {
    value.trim() == value && !value.chars().any(char::is_control)
}

fn validate_category_change(
    change_kind: RoomChannelCategoryChangeKind,
    category_id: Option<RoomCategoryId>,
) -> Result<(), RoomChannelShapeError> {
    match (change_kind, category_id) {
        (RoomChannelCategoryChangeKind::UNCHANGED | RoomChannelCategoryChangeKind::CLEAR, None) => {
            Ok(())
        }
        (RoomChannelCategoryChangeKind::SET, Some(category_id))
            if category_id.as_bytes() != &[0; 32] =>
        {
            Ok(())
        }
        (RoomChannelCategoryChangeKind::SET, Some(_)) => Err(RoomChannelShapeError::ZeroCategoryId),
        (
            RoomChannelCategoryChangeKind::UNCHANGED | RoomChannelCategoryChangeKind::CLEAR,
            Some(_),
        )
        | (RoomChannelCategoryChangeKind::SET, None) => {
            Err(RoomChannelShapeError::InvalidCategoryChange)
        }
        _ => Err(RoomChannelShapeError::UnknownCategoryChange),
    }
}

impl private::Sealed for RoomChannelMetadataAction {}
impl CanonicalBody for RoomChannelMetadataAction {
    const BODY_NAME: &'static str = "room-channel-metadata-action-v1";
    const MAX_BODY_BYTES: usize = ROOM_CHANNEL_ACTION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomChannelMetadataAction::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room channel metadata action is invalid"))
    }
}

impl private::Sealed for RoomSegmentIndexAction {}
impl CanonicalBody for RoomSegmentIndexAction {
    const BODY_NAME: &'static str = "room-segment-index-action-v1";
    const MAX_BODY_BYTES: usize = ROOM_SEGMENT_INDEX_ACTION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomSegmentIndexAction::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room segment index action is invalid"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomChannelShapeError {
    #[error("room channel kind is unknown")]
    UnknownChannelKind,
    #[error("room channel metadata target is unknown")]
    UnknownMetadataTarget,
    #[error("room channel action is unknown")]
    UnknownChannelAction,
    #[error("room category action is unknown")]
    UnknownCategoryAction,
    #[error("room channel category change is unknown")]
    UnknownCategoryChange,
    #[error("room segment-index action is unknown")]
    UnknownSegmentIndexAction,
    #[error("room channel id must not be zero")]
    ZeroChannelId,
    #[error("room category id must not be zero")]
    ZeroCategoryId,
    #[error("room channel metadata target/body shape is invalid")]
    InvalidMetadataTarget,
    #[error("room channel create action is invalid")]
    InvalidChannelCreate,
    #[error("room channel update action is invalid")]
    InvalidChannelUpdate,
    #[error("room channel archive action is invalid")]
    InvalidChannelArchive,
    #[error("room channel category change is invalid")]
    InvalidCategoryChange,
    #[error("room channel scope is invalid")]
    InvalidChannelScope,
    #[error("room category create action is invalid")]
    InvalidCategoryCreate,
    #[error("room category update action is invalid")]
    InvalidCategoryUpdate,
    #[error("room category archive action is invalid")]
    InvalidCategoryArchive,
    #[error("room category scope is invalid")]
    InvalidCategoryScope,
    #[error("room segment scope is invalid")]
    InvalidSegmentScope,
    #[error("room segment-index sequence and predecessor are invalid")]
    InvalidSegmentIndexChain,
    #[error("room segment open action is invalid")]
    InvalidSegmentOpen,
    #[error("room segment seal action is invalid")]
    InvalidSegmentSeal,
    #[error("room retention advance action is invalid")]
    InvalidRetentionAdvance,
    #[error("room segment checkpoint is invalid")]
    InvalidSegmentCheckpoint,
    #[error("signed room operation is invalid")]
    InvalidOperation,
    #[error("signed room operation has wrong carrier kind")]
    WrongOperationKind,
    #[error("room channel metadata operation has wrong target")]
    WrongMetadataTarget,
    #[error("room channel action body is invalid")]
    InvalidActionBody,
}

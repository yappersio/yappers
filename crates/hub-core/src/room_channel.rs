//! Bounded room channel name shared by channel and role actions, and a
//! channel's bounded topic.

use crate::{
    bounded::BoundedString,
    limits::{ROOM_CHANNEL_NAME_BYTES, ROOM_CHANNEL_TOPIC_BYTES},
};

pub type RoomChannelName = BoundedString<ROOM_CHANNEL_NAME_BYTES>;

/// A channel's topic (ADR 0055 plan slice S41a): free text shown beside its
/// name, which `CHANNEL_UPDATED` sets and an empty one clears.
pub type RoomChannelTopic = BoundedString<ROOM_CHANNEL_TOPIC_BYTES>;

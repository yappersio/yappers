//! Bounded room channel name shared by channel and role actions.

use crate::{bounded::BoundedString, limits::ROOM_CHANNEL_NAME_BYTES};

pub type RoomChannelName = BoundedString<ROOM_CHANNEL_NAME_BYTES>;

//! The bounded Space name shared by the scoped Space protocol.

use crate::{bounded::BoundedString, limits::ROOM_NAME_BYTES};

pub type RoomName = BoundedString<ROOM_NAME_BYTES>;

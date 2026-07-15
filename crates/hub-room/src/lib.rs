//! Space governance, documents, moderation, and durability boundary.

mod authority;

pub use authority::{
    RoomGenesisAuthorityError, VerifiedRoomGenesis, verify_room_genesis_authority,
};

pub const CRATE_ROLE: &str = "room authority, convergent history, and durability";

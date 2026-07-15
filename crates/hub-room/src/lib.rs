//! Space governance, documents, moderation, and durability boundary.

mod author_lane;
mod authority;

pub use author_lane::{
    AccountAuthorizedRoomLaneReduction, BufferedRoomOperation, RejectedRoomOperation,
    RoomAuthorLaneBufferReason, RoomAuthorLaneInput, RoomAuthorLaneReduceError,
    RoomAuthorLaneRejectionReason, RoomAuthorLaneSelector, reduce_account_authorized_room_lane,
};
pub use authority::{
    RoomGenesisAuthorityError, VerifiedRoomGenesis, verify_room_genesis_authority,
};

pub const CRATE_ROLE: &str = "room authority, convergent history, and durability";

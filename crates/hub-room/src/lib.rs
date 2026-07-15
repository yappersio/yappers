//! Space governance, documents, moderation, and durability boundary.

mod author_lane;
mod authority;
mod governance_dag;
#[cfg(test)]
mod governance_dag_tests;

pub use author_lane::{
    AccountAuthorizedRoomLaneReduction, BufferedRoomOperation, RejectedRoomOperation,
    RoomAuthorLaneBufferReason, RoomAuthorLaneInput, RoomAuthorLaneReduceError,
    RoomAuthorLaneRejectionReason, RoomAuthorLaneSelector, reduce_account_authorized_room_lane,
};
pub use authority::{
    RoomGenesisAuthorityError, VerifiedRoomGenesis, verify_room_genesis_authority,
};
pub use governance_dag::{
    BufferedRoomGovernance, CausallyAdmittedRoomGovernance, RejectedRoomGovernance,
    RoomGovernanceDagBufferReason, RoomGovernanceDagInput, RoomGovernanceDagReduceError,
    RoomGovernanceDagReduction, RoomGovernanceDagRejectionReason, reduce_room_governance_dag,
};

pub const CRATE_ROLE: &str = "room authority, convergent history, and durability";

//! Space governance, documents, moderation, and durability boundary.

mod author_lane;
mod authority;
#[cfg(test)]
mod ban_cutoff;
#[cfg(test)]
mod ban_cutoff_tests;
mod governance;
mod governance_dag;
#[cfg(test)]
mod governance_dag_tests;
#[cfg(test)]
mod governance_tests;

pub use author_lane::{
    AccountAuthorizedRoomLaneReduction, BufferedRoomOperation, RejectedRoomOperation,
    RoomAuthorLaneBufferReason, RoomAuthorLaneInput, RoomAuthorLaneReduceError,
    RoomAuthorLaneRejectionReason, RoomAuthorLaneSelector, reduce_account_authorized_room_lane,
};
pub use authority::{
    RoomGenesisAuthorityError, VerifiedRoomGenesis, verify_room_genesis_authority,
};
pub use governance::{
    AcceptedRoomGovernance, RejectedSemanticRoomGovernance, RoomGovernanceInput,
    RoomGovernanceReduceError, RoomGovernanceReduction, RoomGovernanceRejectionReason,
    RoomGovernanceState, RoomGovernanceStateBan, reduce_room_governance,
};
pub use governance_dag::{
    BufferedRoomGovernance, CausallyAdmittedRoomGovernance, RejectedRoomGovernance,
    RoomGovernanceDagBufferReason, RoomGovernanceDagInput, RoomGovernanceDagReduceError,
    RoomGovernanceDagReduction, RoomGovernanceDagRejectionReason, reduce_room_governance_dag,
};

pub const CRATE_ROLE: &str = "room authority, convergent history, and durability";

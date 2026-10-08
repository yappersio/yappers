#![no_main]
mod bounded;
use hub_core::{
    governance_checkpoint::{CheckpointAttestationUnsigned, SignedCheckpointAttestation},
    room_scoped_checkpoint::{
        RoomScopedCheckpointAnchorActorIdBody, RoomScopedCheckpointProposalAction,
    },
    room_scoped_session::RoomScopedFrame,
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<RoomScopedFrame>(bytes); // scoped checkpoint pages and attestations
    bounded::body::<RoomScopedCheckpointProposalAction>(bytes);
    bounded::body::<RoomScopedCheckpointAnchorActorIdBody>(bytes);
    bounded::body::<CheckpointAttestationUnsigned>(bytes);
    bounded::body::<SignedCheckpointAttestation>(bytes);
}));

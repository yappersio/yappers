use hub_core::room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest};

signed_body! {
    SignedRoomTargetJoinRequest, RoomTargetJoinRequestUnsigned, RoomTargetJoinRequest, device_signature;
    validate_shape, InvalidProtocolBody; sign_room_target_join_request; pub verify_room_target_join_request_signature;
    [] []
}

// Checks canonical shape and the supplied key's signature only.
// Invite, account/device authority and intake freshness require separate admission.

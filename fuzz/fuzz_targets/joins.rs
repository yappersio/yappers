#![no_main]
mod bounded;
use hub_core::{
    room_scoped_control::{
        RoomScopedControlAction, RoomTargetInviteAcceptanceAction, RoomTargetInviteAction,
    },
    room_scoped_session::RoomScopedFrame,
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    scoped_link::{InviteLinkParts, JoinLinkParts},
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if let Ok(link) = InviteLinkParts::parse(text) {
            assert_eq!(link.encode().expect("a parsed link encodes"), text);
        }
        if let Ok(link) = JoinLinkParts::parse(text) {
            assert!(link.encode().expect("a parsed link encodes") == text);
        }
    }
    bounded::body::<RoomTargetJoinRequestUnsigned>(bytes);
    bounded::body::<SignedRoomTargetJoinRequest>(bytes);
    bounded::body::<RoomTargetInviteAction>(bytes);
    bounded::body::<RoomTargetInviteAcceptanceAction>(bytes);
    bounded::body::<RoomScopedControlAction>(bytes);
    bounded::body::<RoomScopedFrame>(bytes);
}));

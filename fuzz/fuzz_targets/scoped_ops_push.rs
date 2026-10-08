#![no_main]
mod bounded;
use hub_core::{
    room_scoped_operation::SignedRoomScopedOperation, room_scoped_session::RoomScopedFrame,
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<RoomScopedFrame>(bytes); // OpsPush entries, object bounds and extension region
    bounded::body::<SignedRoomScopedOperation>(bytes);
}));

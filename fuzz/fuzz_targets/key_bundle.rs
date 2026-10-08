#![no_main]
mod bounded;
use hub_core::{
    key_bundle::{KeyBundleChunk, KeyBundleHeader},
    room_scoped_session::RoomScopedFrame,
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<KeyBundleHeader>(bytes);
    bounded::body::<KeyBundleChunk>(bytes);
    bounded::body::<RoomScopedFrame>(bytes);
}));

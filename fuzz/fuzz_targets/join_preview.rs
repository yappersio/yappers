#![no_main]
mod bounded;
use hub_core::{
    codec::decode_canonical_body,
    frame::decode_frame,
    room_join_preview::{RoomJoinPreviewRequest, RoomJoinPreviewResponse, RoomJoinPreviewStatus},
};
// The join-link preview exchange (hub-app `scoped_room::join_preview`): the request a Space
// member's device reads from anyone holding a link, and the response the asking device
// reads back, each inside one `RoomScoped` frame.
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<RoomJoinPreviewRequest>(bytes);
    bounded::body::<RoomJoinPreviewResponse>(bytes);
    for body in [
        Some(bytes),
        decode_frame(bytes).ok().map(|frame| frame.body),
    ]
    .into_iter()
    .flatten()
    {
        // A preview is carried exactly when the link is open.
        if let Ok(response) = decode_canonical_body::<RoomJoinPreviewResponse>(body) {
            assert_eq!(
                response.preview.is_some(),
                response.status == RoomJoinPreviewStatus::OPEN
            );
        }
    }
}));

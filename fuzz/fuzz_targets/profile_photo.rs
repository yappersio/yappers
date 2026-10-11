#![no_main]
mod bounded;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    frame::decode_frame,
    profile_avatar::{ProfileAvatarBlobRef, inspect_small_avatar},
    profile_photo::{ProfilePhotoRequest, ProfilePhotoResponse},
};
// A photo request and its response (hub-app `profile_photo::protocol`), and the container
// header walk every small avatar passes before anything decodes pixels: PNG chunks, RIFF
// WebP chunks and JPEG markers (`inspect_small_avatar`), as a response's shape check and the
// custody check run it. No image library decodes pixels here.
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<ProfilePhotoRequest>(bytes);
    bounded::body::<ProfilePhotoResponse>(bytes);
    image(bytes);
    for body in [
        Some(bytes),
        decode_frame(bytes).ok().map(|frame| frame.body),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(response) = decode_canonical_body::<ProfilePhotoResponse>(body)
            && let Some(photo) = &response.photo
        {
            assert!(
                inspect_small_avatar(photo.as_slice()).is_ok(),
                "an accepted response carries an accepted image"
            );
            image(photo.as_slice());
            assert_eq!(
                encode_canonical_body(&response).expect("accepted response re-encodes"),
                body
            );
        }
    }
}));

fn image(bytes: &[u8]) {
    if let Ok(image) = inspect_small_avatar(bytes) {
        assert!(image.pixel_width >= 1 && image.pixel_height >= 1);
        let blob = ProfileAvatarBlobRef::of(bytes).expect("an accepted image is addressable");
        assert!(blob.validate_shape().is_ok());
        assert_eq!(blob.bytes, bytes.len() as u64);
    }
}

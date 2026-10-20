use hub_core::audio_media::{MediaKeyGrantUnsigned, SignedMediaKeyGrant};

signed_body! {
    SignedMediaKeyGrant, MediaKeyGrantUnsigned, MediaKeyGrant, device_signature;
    validate_shape, InvalidProtocolBody; sign_media_key_grant; pub verify_media_key_grant_signature;
    [] []
}

// Checks shape and the supplied key's signature, not account, room, or session authority.

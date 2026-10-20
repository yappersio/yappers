use hub_core::channel_object_grant::{ChannelObjectKeyGrant, ChannelObjectKeyGrantUnsigned};

signed_body! {
    ChannelObjectKeyGrant, ChannelObjectKeyGrantUnsigned, ChannelObjectKeyGrant, device_signature;
    validate_shape, InvalidProtocolBody; sign_channel_object_key_grant; pub verify_channel_object_key_grant_signature;
    [] []
}

// Checks shape and the supplied key's signature, not account or room authority.

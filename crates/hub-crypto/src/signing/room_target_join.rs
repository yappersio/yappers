use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    wire::{Ed25519PublicKey, WireVersion},
};

pub(crate) fn sign_room_target_join_request(
    key: &SigningSecret,
    unsigned: RoomTargetJoinRequestUnsigned,
) -> Result<SignedRoomTargetJoinRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        super::sign_canonical(key, SignatureDomain::RoomTargetJoinRequest, &unsigned)?;
    Ok(SignedRoomTargetJoinRequest {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks canonical shape and the supplied key's signature only.
/// Invite, account/device authority and intake freshness require separate admission.
pub fn verify_room_target_join_request_signature(
    public_key: Ed25519PublicKey,
    request: &SignedRoomTargetJoinRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        SignatureDomain::RoomTargetJoinRequest,
        &request.unsigned,
        request.device_signature,
    )
}

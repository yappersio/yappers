#![no_main]

use hub_core::{
    codec::{
        CanonicalBody, WireBody, decode_canonical_body, decode_wire_frame, encode_canonical_body,
        encode_wire_frame,
    },
    control::PairingBody,
    device_sync::DeviceSyncBody,
    frame::decode_frame,
    friend_code::FriendCode,
    governance::{
        DeviceAuthorizedPayload, DeviceRevokedWithLanesPayload, DocumentIdBody, GovernanceOpIdBody,
        OperationIdBody, GovernanceEnvelope, GovernanceUnsigned, ScopeIdBody,
        SignedOpUnsigned, SignedOp,
    },
    hub_card::{HubCardUnsigned, HubCard},
    manifest::{
        DeviceManifestCheckpointUnsigned, DeviceManifestCheckpoint, DeviceManifest,
        DeviceRouteEnvelope, DeviceRouteUnsigned, ManifestGovernanceProof, ManifestIdBody,
    },
    packet::{
        KeySlotAad, PacketAad, PacketEnvelope, PacketIdBody, PacketSignable,
        PayloadDescriptor,
    },
    receipt::{ReceiptUnsigned, Receipt},
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    exercise(data);
    if let Some(decoded) = decode_hex_seed(data) {
        exercise(&decoded);
    }
});

fn exercise(data: &[u8]) {
    let _ = decode_frame(data);
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = FriendCode::parse(text);
    }

    decode_body::<DeviceSyncBody>(data);
    decode_body::<PairingBody>(data);
    decode_body::<hub_core::mailbox::ops::MailboxFrame>(data);
    decode_body::<DeviceAuthorizedPayload>(data);
    decode_body::<DeviceRevokedWithLanesPayload>(data);
    decode_body::<GovernanceOpIdBody>(data);
    decode_body::<GovernanceUnsigned>(data);
    decode_body::<GovernanceEnvelope>(data);
    decode_body::<ScopeIdBody>(data);
    decode_body::<DocumentIdBody>(data);
    decode_body::<OperationIdBody>(data);
    decode_body::<SignedOpUnsigned>(data);
    decode_body::<SignedOp>(data);
    decode_body::<HubCardUnsigned>(data);
    decode_body::<HubCard>(data);
    decode_body::<DeviceRouteUnsigned>(data);
    decode_body::<DeviceRouteEnvelope>(data);
    decode_body::<ManifestIdBody>(data);
    decode_body::<DeviceManifest>(data);
    decode_body::<DeviceManifestCheckpointUnsigned>(data);
    decode_body::<DeviceManifestCheckpoint>(data);
    decode_body::<ManifestGovernanceProof>(data);
    decode_body::<PacketAad>(data);
    decode_body::<KeySlotAad>(data);
    decode_body::<PacketIdBody>(data);
    decode_body::<PacketSignable>(data);
    decode_body::<PacketEnvelope>(data);
    decode_body::<PayloadDescriptor>(data);
    decode_body::<ReceiptUnsigned>(data);
    decode_body::<Receipt>(data);

    decode_wire::<DeviceSyncBody>(data);
    decode_wire::<PairingBody>(data);
    decode_wire::<hub_core::mailbox::ops::MailboxFrame>(data);
    decode_wire::<GovernanceEnvelope>(data);
    decode_wire::<SignedOp>(data);
    decode_wire::<HubCard>(data);
    decode_wire::<DeviceRouteEnvelope>(data);
    decode_wire::<DeviceManifest>(data);
    decode_wire::<PacketEnvelope>(data);
    decode_wire::<Receipt>(data);
}

fn decode_body<T: CanonicalBody>(data: &[u8]) {
    if let Ok(value) = decode_canonical_body::<T>(data) {
        let encoded = encode_canonical_body(&value).expect("decoded body must re-encode");
        assert_eq!(encoded, data, "canonical body changed after decoding");
    }
}

fn decode_wire<T: WireBody>(data: &[u8]) {
    if let Ok(value) = decode_wire_frame::<T>(data) {
        let encoded = encode_wire_frame(&value).expect("decoded frame must re-encode");
        assert_eq!(encoded, data, "canonical frame changed after decoding");
    }
}

fn decode_hex_seed(data: &[u8]) -> Option<Vec<u8>> {
    let mut encoded = data.strip_prefix(b"hex:")?;
    while matches!(encoded.last(), Some(b'\r' | b'\n')) {
        encoded = &encoded[..encoded.len() - 1];
    }
    let (pairs, remainder) = encoded.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }

    let mut decoded = Vec::with_capacity(encoded.len() / 2);
    for pair in pairs {
        decoded.push(hex_nibble(pair[0])? << 4 | hex_nibble(pair[1])?);
    }
    Some(decoded)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

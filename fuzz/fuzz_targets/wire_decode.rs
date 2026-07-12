#![no_main]

use hub_core::{
    codec::{
        CanonicalBodyV1, CanonicalBodyV2, WireBodyV1, WireBodyV2, decode_canonical_body,
        decode_canonical_body_v2, decode_v1_frame, decode_v2_frame, encode_canonical_body,
        encode_canonical_body_v2, encode_v1_frame, encode_v2_frame,
    },
    control::{MailboxCommand, PairingBodyV1},
    device_sync::DeviceSyncBody,
    frame::decode_frame,
    friend_code::FriendCodeV1,
    governance::{
        DeviceAuthorizedPayloadV1, DeviceRevokedPayloadV1, DocumentIdBodyV1, GovernanceOpIdBodyV1,
        OperationIdBodyV1, RootGovernanceEnvelopeV1, RootGovernanceUnsignedV1, ScopeIdBodyV1,
        SignedOpUnsignedV1, SignedOpV1,
    },
    hub_card::{HubCardUnsignedV1, HubCardV1},
    manifest::{
        DeviceManifestCheckpointUnsignedV1, DeviceManifestCheckpointV1, DeviceManifestV1,
        ManifestGovernanceProofV1, ManifestIdBodyV1, TransportBindingUnsignedV1,
        TransportBindingV1,
    },
    packet::{
        KeySlotAadV1, PacketAadV1, PacketEnvelopeV1, PacketIdBodyV1, PacketSignableV1,
        PayloadDescriptorV1,
    },
    receipt::{ReceiptUnsignedV1, ReceiptV1},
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
        let _ = FriendCodeV1::parse(text);
    }

    decode_body_v2::<DeviceSyncBody>(data);
    decode_body::<PairingBodyV1>(data);
    decode_body::<MailboxCommand>(data);
    decode_body::<DeviceAuthorizedPayloadV1>(data);
    decode_body::<DeviceRevokedPayloadV1>(data);
    decode_body::<GovernanceOpIdBodyV1>(data);
    decode_body::<RootGovernanceUnsignedV1>(data);
    decode_body::<RootGovernanceEnvelopeV1>(data);
    decode_body::<ScopeIdBodyV1>(data);
    decode_body::<DocumentIdBodyV1>(data);
    decode_body::<OperationIdBodyV1>(data);
    decode_body::<SignedOpUnsignedV1>(data);
    decode_body::<SignedOpV1>(data);
    decode_body::<HubCardUnsignedV1>(data);
    decode_body::<HubCardV1>(data);
    decode_body::<TransportBindingUnsignedV1>(data);
    decode_body::<TransportBindingV1>(data);
    decode_body::<ManifestIdBodyV1>(data);
    decode_body::<DeviceManifestV1>(data);
    decode_body::<DeviceManifestCheckpointUnsignedV1>(data);
    decode_body::<DeviceManifestCheckpointV1>(data);
    decode_body::<ManifestGovernanceProofV1>(data);
    decode_body::<PacketAadV1>(data);
    decode_body::<KeySlotAadV1>(data);
    decode_body::<PacketIdBodyV1>(data);
    decode_body::<PacketSignableV1>(data);
    decode_body::<PacketEnvelopeV1>(data);
    decode_body::<PayloadDescriptorV1>(data);
    decode_body::<ReceiptUnsignedV1>(data);
    decode_body::<ReceiptV1>(data);

    decode_wire_v2::<DeviceSyncBody>(data);
    decode_wire::<PairingBodyV1>(data);
    decode_wire::<MailboxCommand>(data);
    decode_wire::<RootGovernanceEnvelopeV1>(data);
    decode_wire::<SignedOpV1>(data);
    decode_wire::<HubCardV1>(data);
    decode_wire::<TransportBindingV1>(data);
    decode_wire::<DeviceManifestV1>(data);
    decode_wire::<PacketEnvelopeV1>(data);
    decode_wire::<ReceiptV1>(data);
}

fn decode_body<T: CanonicalBodyV1>(data: &[u8]) {
    if let Ok(value) = decode_canonical_body::<T>(data) {
        let encoded = encode_canonical_body(&value).expect("decoded body must re-encode");
        assert_eq!(encoded, data, "canonical body changed after decoding");
    }
}

fn decode_wire<T: WireBodyV1>(data: &[u8]) {
    if let Ok(value) = decode_v1_frame::<T>(data) {
        let encoded = encode_v1_frame(&value).expect("decoded frame must re-encode");
        assert_eq!(encoded, data, "canonical frame changed after decoding");
    }
}

fn decode_body_v2<T: CanonicalBodyV2>(data: &[u8]) {
    if let Ok(value) = decode_canonical_body_v2::<T>(data) {
        let encoded = encode_canonical_body_v2(&value).expect("decoded body must re-encode");
        assert_eq!(encoded, data, "canonical body changed after decoding");
    }
}

fn decode_wire_v2<T: WireBodyV2>(data: &[u8]) {
    if let Ok(value) = decode_v2_frame::<T>(data) {
        let encoded = encode_v2_frame(&value).expect("decoded frame must re-encode");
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

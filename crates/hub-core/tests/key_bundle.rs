//! P-KEY-BUNDLE formats: the announcement's history and key bundle fields,
//! the Space key line, and the key bundle header and chunks.

use hub_core::{
    bounded::BoundedVec,
    channel_epoch_key_grant::{CompactKeyGrantDevice, CompactKeyGrantGroup, KeyGrantor},
    channel_key_epoch::ChannelKeyEpochIdBody,
    codec::{
        CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId,
    },
    key_bundle::{
        KeyBundle, KeyBundleChunk, KeyBundleChunkRef, KeyBundleEntry, KeyBundleHeader,
        KeyBundleIdentity, derive_key_bundle_hash, header_matches,
    },
    limits::{
        CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES, CHANNEL_KEY_EPOCH_EXTENSION_BYTES,
        KEY_BUNDLE_CHUNK_BYTES, KEY_BUNDLE_CHUNK_DEVICES, KEY_BUNDLE_HEADER_BYTES,
        MAX_KEY_BUNDLE_CHUNKS,
    },
    room_scoped_control::{
        ChannelKeyBundleCommitment, ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind,
        ChannelKeyHistory, derive_space_key_line_id,
    },
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
    wire::{ChannelKeyHistoryLink, ContentKeyCiphertext, HpkeEncapsulation, WireVersion},
};

fn rotated() -> ChannelKeyEpochAnnouncementAction {
    ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: ChannelKeyEpochIdBody {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            epoch: u32::MAX,
            issuer_account_id: AccountId::from_bytes([3; 32]),
            issuer_device_id: DeviceId::from_bytes([4; 32]),
            issuer_device_generation: u32::MAX,
            nonce: [5; 32],
            previous_epoch_id: Some(ChannelKeyEpochId::from_bytes([9; 32])),
            key_commitment: [13; 32],
        },
        reason: ChannelKeyEpochReasonKind::ROTATED,
        ext: Default::default(),
    }
}

/// A maximal announcement with both P-KEY-BUNDLE fields: its core at its
/// frozen bound, then a region of field 2 (history, with its link) and field 4
/// (the bundle at its largest), well inside the governance action's cap.
#[test]
fn announcement_history_and_bundle_fields_round_trip_inside_the_region_cap() {
    let mut action = rotated();
    action.ext.history = Some(ChannelKeyHistory {
        key_commitment: [14; 32],
        link: Some(ChannelKeyHistoryLink::from_bytes(
            [15; ChannelKeyHistoryLink::BYTE_LEN],
        )),
    });
    action.ext.key_bundle = Some(ChannelKeyBundleCommitment {
        hash: [16; 32],
        bytes: u32::MAX,
        chunks: u16::try_from(MAX_KEY_BUNDLE_CHUNKS).unwrap(),
    });
    let encoded = encode_canonical_body(&action).unwrap();
    assert_eq!(
        encoded.len(),
        CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES + 183
    );
    assert!(encoded.len() <= ChannelKeyEpochAnnouncementAction::MAX_BODY_BYTES);
    assert_eq!(
        ChannelKeyEpochAnnouncementAction::MAX_BODY_BYTES,
        CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES + CHANNEL_KEY_EPOCH_EXTENSION_BYTES
    );
    assert_eq!(
        decode_canonical_body::<ChannelKeyEpochAnnouncementAction>(&encoded).unwrap(),
        action
    );

    // Independently assembled region: its two-byte length (181), field 2's
    // 137 bytes (including the nonce), field 4's 39; the core is unchanged.
    let mut region = vec![0xb5, 0x01, 2, 0x89, 0x01];
    region.extend_from_slice(&[14; 32]);
    region.push(1);
    region.extend_from_slice(&[15; 104]);
    region.extend_from_slice(&[4, 39]);
    region.extend_from_slice(&[16; 32]);
    region.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0x0f, 0x80, 0x08]);
    assert_eq!(
        &encoded[CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES..],
        region.as_slice()
    );
    let core = encode_canonical_body(&rotated()).unwrap();
    assert_eq!(
        &encoded[..CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES],
        core.as_slice()
    );
}

/// Both fields are ignorable, so a later even field rides along unread and an
/// odd one makes the announcement unknown, never malformed.
#[test]
fn announcement_region_keeps_later_even_fields_and_stops_at_odd_ones() {
    let core = encode_canonical_body(&rotated()).unwrap();
    let mut even = core.clone();
    even.extend_from_slice(&[3, 6, 1, 7]);
    let decoded = decode_canonical_body::<ChannelKeyEpochAnnouncementAction>(&even).unwrap();
    assert!(decoded.ext.history.is_none() && decoded.ext.key_bundle.is_none());
    assert_eq!(decoded.ext.unknown.len(), 1);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), even);

    let mut odd = core;
    odd.extend_from_slice(&[3, 7, 1, 7]);
    assert!(matches!(
        decode_canonical_body::<ChannelKeyEpochAnnouncementAction>(&odd),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(7)))
    ));
}

#[test]
fn announcement_rejects_zero_history_and_out_of_range_bundles() {
    let mut zero_history = rotated();
    zero_history.ext.history = Some(ChannelKeyHistory {
        key_commitment: [0; 32],
        link: None,
    });
    assert!(encode_canonical_body(&zero_history).is_err());

    let bundle = |hash: [u8; 32], bytes: u32, chunks: u16| {
        let mut action = rotated();
        action.ext.key_bundle = Some(ChannelKeyBundleCommitment {
            hash,
            bytes,
            chunks,
        });
        encode_canonical_body(&action)
    };
    assert!(bundle([1; 32], 1, 1).is_ok());
    assert!(bundle([0; 32], 1, 1).is_err());
    assert!(bundle([1; 32], 0, 1).is_err());
    assert!(bundle([1; 32], 1, 0).is_err());
    let over = u16::try_from(MAX_KEY_BUNDLE_CHUNKS + 1).unwrap();
    assert!(bundle([1; 32], 1, over).is_err());
}

#[test]
fn space_key_line_id_matches_its_vector_and_differs_per_room() {
    let line = derive_space_key_line_id(RoomId::from_bytes([1; 32]));
    let hex: String = line
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hex,
        "5db6db8d39a95995896daeb5afb20538e8a839fd975fc86b4a99df3aa3de8ddf"
    );
    assert_ne!(derive_space_key_line_id(RoomId::from_bytes([2; 32])), line);
}

fn device_id(index: u32) -> DeviceId {
    let mut bytes = [7_u8; 32];
    bytes[..4].copy_from_slice(&index.to_be_bytes());
    DeviceId::from_bytes(bytes)
}

fn account_id(index: u32) -> AccountId {
    let mut bytes = [8_u8; 32];
    bytes[..4].copy_from_slice(&index.to_be_bytes());
    AccountId::from_bytes(bytes)
}

/// A maximal grant to `device`.
fn grant(device: DeviceId) -> CompactKeyGrantDevice {
    CompactKeyGrantDevice {
        device_id: device,
        device_generation: u32::MAX,
        hpke_enc: HpkeEncapsulation::from_bytes([44; 32]),
        wrapped_key: ContentKeyCiphertext::from_bytes([45; 48]),
        wrapped_history_key: Some(ContentKeyCiphertext::from_bytes([46; 48])),
    }
}

fn entry(account: u32, device: u32) -> KeyBundleEntry {
    KeyBundleEntry {
        target_account_id: account_id(account),
        recipient_membership_operation_id: RoomOperationId::from_bytes([20; 32]),
        target_manifest_id: ManifestId::from_bytes([21; 32]),
        device: grant(device_id(device)),
    }
}

fn identity() -> KeyBundleIdentity {
    KeyBundleIdentity {
        room_id: RoomId::from_bytes([1; 32]),
        line_id: derive_space_key_line_id(RoomId::from_bytes([1; 32])),
        epoch_id: ChannelKeyEpochId::from_bytes([10; 32]),
        sealer: KeyGrantor {
            account_id: AccountId::from_bytes([3; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
            manifest_id: ManifestId::from_bytes([5; 32]),
        },
    }
}

/// Sixty accounts of five devices: three chunks by device id, each device in
/// exactly the chunk its range names, and the commitment adds up.
#[test]
fn a_bundle_chunks_by_device_id_and_commits_to_its_header() {
    let entries: Vec<KeyBundleEntry> = (0..300).map(|device| entry(device % 60, device)).collect();
    let bundle = KeyBundle::assemble(identity(), entries).unwrap();
    let chunks = bundle.header.chunks.as_slice();
    assert_eq!(
        chunks
            .iter()
            .map(|chunk| chunk.devices)
            .collect::<Vec<u16>>(),
        vec![128, 128, 44]
    );
    assert_eq!(bundle.header.entry_count, 300);
    for device in 0..300 {
        let index = bundle.header.chunk_for(device_id(device)).unwrap();
        let chunk: KeyBundleChunk = decode_canonical_body(&bundle.chunks[index]).unwrap();
        assert!(chunk.matches(&bundle.header, index, &bundle.chunks[index]));
        let (group, grant) = chunk.entry(device_id(device)).unwrap();
        assert_eq!(group.target_account_id, account_id(device % 60));
        assert_eq!(grant.device_id, device_id(device));
    }
    assert!(bundle.header.chunk_for(device_id(300)).is_none());

    let commitment = bundle.commitment().unwrap();
    assert_eq!(
        commitment.hash,
        derive_key_bundle_hash(&bundle.header_bytes)
    );
    assert_eq!(commitment.chunks, 3);
    let total: usize =
        bundle.header_bytes.len() + bundle.chunks.iter().map(Vec::len).sum::<usize>();
    assert_eq!(commitment.bytes as usize, total);
    let header: KeyBundleHeader = decode_canonical_body(&bundle.header_bytes).unwrap();
    assert!(header_matches(&header, &bundle.header_bytes, &commitment));

    // One device may not appear twice.
    assert!(KeyBundle::assemble(identity(), vec![entry(0, 1), entry(1, 1)]).is_err());
}

/// 0.0.3: one account's sixth device in a chunk failed the whole bundle, and with it the
/// Space's key rotation. The chunk ends before it, and every device still finds its key.
#[test]
fn a_chunk_ends_before_an_accounts_sixth_device() {
    // Account 0 has eleven devices among 200 accounts of one.
    let entries: Vec<KeyBundleEntry> = (0..211)
        .map(|device| entry(if device % 20 == 0 { 0 } else { device }, device))
        .collect();
    let bundle = KeyBundle::assemble(identity(), entries).unwrap();
    assert_eq!(
        bundle
            .header
            .chunks
            .as_slice()
            .iter()
            .map(|chunk| chunk.devices)
            .collect::<Vec<u16>>(),
        vec![100, 100, 11]
    );
    let header: KeyBundleHeader = decode_canonical_body(&bundle.header_bytes).unwrap();
    for device in 0..211 {
        let index = header.chunk_for(device_id(device)).unwrap();
        let chunk: KeyBundleChunk = decode_canonical_body(&bundle.chunks[index]).unwrap();
        assert!(chunk.matches(&header, index, &bundle.chunks[index]));
        assert!(chunk.entry(device_id(device)).is_some());
    }
}

/// The chunk and header bounds are exact: a chunk of 128 one-device groups,
/// and a header of 1,024 full chunks, each at its largest.
#[test]
fn bundle_header_and_chunk_fill_their_bounds_exactly() {
    let groups: Vec<CompactKeyGrantGroup> = (0..KEY_BUNDLE_CHUNK_DEVICES as u32)
        .map(|index| CompactKeyGrantGroup {
            target_account_id: account_id(index),
            recipient_membership_operation_id: RoomOperationId::from_bytes([20; 32]),
            target_manifest_id: ManifestId::from_bytes([21; 32]),
            devices: BoundedVec::new(vec![grant(device_id(index))]).unwrap(),
        })
        .collect();
    let chunk = KeyBundleChunk {
        version: WireVersion::new(),
        epoch_id: ChannelKeyEpochId::from_bytes([10; 32]),
        groups: BoundedVec::new(groups).unwrap(),
        ext: Default::default(),
    };
    assert_eq!(
        encode_canonical_body(&chunk).unwrap().len(),
        KEY_BUNDLE_CHUNK_BYTES
    );
    assert_eq!(KEY_BUNDLE_CHUNK_BYTES, 33_699);

    let refs: Vec<KeyBundleChunkRef> = (0..MAX_KEY_BUNDLE_CHUNKS as u32)
        .map(|index| KeyBundleChunkRef {
            first_device_id: device_id(2 * index + 1),
            last_device_id: device_id(2 * index + 2),
            devices: KEY_BUNDLE_CHUNK_DEVICES as u16,
            bytes: u32::MAX,
            hash: [22; 32],
        })
        .collect();
    let header = KeyBundleHeader {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        line_id: RoomChannelId::from_bytes([2; 32]),
        epoch_id: ChannelKeyEpochId::from_bytes([10; 32]),
        sealer_account_id: AccountId::from_bytes([3; 32]),
        sealer_device_id: DeviceId::from_bytes([4; 32]),
        sealer_device_generation: u32::MAX,
        sealer_manifest_id: ManifestId::from_bytes([5; 32]),
        entry_count: (MAX_KEY_BUNDLE_CHUNKS * KEY_BUNDLE_CHUNK_DEVICES) as u32,
        chunks: BoundedVec::new(refs).unwrap(),
        ext: Default::default(),
    };
    assert_eq!(
        encode_canonical_body(&header).unwrap().len(),
        KEY_BUNDLE_HEADER_BYTES
    );
    assert_eq!(KEY_BUNDLE_HEADER_BYTES, 105_675);

    // Overlapping ranges, or counts that do not add up, are no header.
    let mut overlapping = header.clone();
    let mut refs = overlapping.chunks.as_slice().to_vec();
    refs[1].first_device_id = refs[0].last_device_id;
    overlapping.chunks = BoundedVec::new(refs).unwrap();
    assert!(overlapping.validate_shape().is_err());
    let mut miscounted = header;
    miscounted.entry_count -= 1;
    assert!(miscounted.validate_shape().is_err());
}

/// The bundle-part frames (tags 49 and 50) round-trip and refuse an empty or
/// unsorted ask; a part may be as large as a whole header.
#[test]
fn key_bundle_frames_round_trip_and_refuse_empty_asks() {
    let frame = |kind| RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    };
    let fetch = frame(RoomScopedFrameKind::KeyBundleFetch {
        hash: [3; 32],
        parts: BoundedVec::new(vec![0, 4]).unwrap(),
    });
    let encoded = encode_canonical_body(&fetch).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        fetch
    );

    let part = frame(RoomScopedFrameKind::KeyBundlePart {
        hash: [3; 32],
        index: 4,
        bytes: hub_core::bounded::BoundedBytes::new(vec![9; KEY_BUNDLE_HEADER_BYTES]).unwrap(),
    });
    let encoded = encode_canonical_body(&part).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        part
    );

    for parts in [vec![], vec![4, 0], vec![1, 1]] {
        let ask = frame(RoomScopedFrameKind::KeyBundleFetch {
            hash: [3; 32],
            parts: BoundedVec::new(parts).unwrap(),
        });
        assert!(encode_canonical_body(&ask).is_err());
    }
    let unnamed = frame(RoomScopedFrameKind::KeyBundleFetch {
        hash: [0; 32],
        parts: BoundedVec::new(vec![0]).unwrap(),
    });
    assert!(encode_canonical_body(&unnamed).is_err());
}

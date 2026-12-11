//! Note 33, S3: the mini app DM state wire.

use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DirectMessageAttachment, DirectMessageAttachments,
        DirectMessageAttachmentsExt, DirectMessageAttachmentsText, DirectMessageContentKey,
    },
    dm_history::{
        DM_HISTORY_ENTRY_PAYLOAD_BYTES, DecodedDmHistoryEntry, DmHistoryAppUpdate, DmHistoryEntry,
        DmHistoryEntryKind,
    },
    ids::{AccountId, CiphertextBlobHash, ContentId, DeviceId},
    webxdc::{
        DirectMessageAppUpdate, WEBXDC_MAX_SEEN, WEBXDC_MAX_SUMMARY_BYTES, WEBXDC_MAX_UPDATE_BYTES,
        WEBXDC_UPDATE_BODY_BYTES, WebxdcAppMeta, WebxdcSeen,
    },
    wire::{ContentType, WireVersion},
};

fn seen(account: u8, device: u8, serial: u64) -> WebxdcSeen {
    WebxdcSeen {
        account: AccountId::from_bytes([account; 32]),
        device: DeviceId::from_bytes([device; 32]),
        serial,
    }
}

fn update() -> DirectMessageAppUpdate {
    DirectMessageAppUpdate {
        version: WireVersion::new(),
        instance: [7; 16],
        serial: 3,
        payload: hub_core::bounded::BoundedBytes::new(br#"{"votes":["a","b"]}"#.to_vec()).unwrap(),
        summary: hub_core::bounded::BoundedString::new("a vote".to_owned()).unwrap(),
        seen: BoundedVec::new(vec![seen(1, 2, 4), seen(1, 3, 1)]).unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn an_update_round_trips_and_holds_the_author_sequence_and_causal_set() {
    let body = update();
    let encoded = encode_canonical_body(&body).unwrap();
    let decoded = decode_canonical_body::<DirectMessageAppUpdate>(&encoded).unwrap();
    assert_eq!(decoded, body);
    assert_eq!(decoded.serial, 3);
    assert_eq!(decoded.seen.as_slice().len(), 2);
    assert!(encoded.len() <= WEBXDC_UPDATE_BODY_BYTES);
    assert!(encoded.len() <= DM_HISTORY_ENTRY_PAYLOAD_BYTES);
}

#[test]
fn an_update_is_bounded_by_the_standard_size_and_shape() {
    assert!(
        DirectMessageAppUpdate::encode(
            [7; 16],
            1,
            &vec![b'x'; WEBXDC_MAX_UPDATE_BYTES + 1],
            "",
            Vec::new(),
            0,
        )
        .is_err()
    );
    assert!(
        DirectMessageAppUpdate::encode(
            [7; 16],
            1,
            b"{}",
            &"x".repeat(WEBXDC_MAX_SUMMARY_BYTES + 1),
            Vec::new(),
            0,
        )
        .is_err()
    );
    assert!(
        DirectMessageAppUpdate::encode(
            [7; 16],
            1,
            b"{}",
            "",
            (0..WEBXDC_MAX_SEEN as u8 + 1)
                .map(|index| seen(2, index, u64::from(index) + 1))
                .collect(),
            0,
        )
        .is_err()
    );
    for invalid in [
        DirectMessageAppUpdate {
            instance: [0; 16],
            ..update()
        },
        DirectMessageAppUpdate {
            serial: 0,
            ..update()
        },
        // Duplicate causal entries for one device are refused.
        DirectMessageAppUpdate {
            seen: BoundedVec::new(vec![seen(1, 2, 4), seen(1, 2, 5)]).unwrap(),
            ..update()
        },
    ] {
        assert!(encode_canonical_body(&invalid).is_err());
    }
}

#[test]
fn an_app_instance_is_a_plain_attachment_to_a_build_that_ignores_its_extension() {
    let attachment = DirectMessageAttachment {
        content_id: ContentId::from_bytes([9; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([10; 32]),
        ciphertext_bytes: 200,
        plaintext_bytes: 100,
        content_key: DirectMessageContentKey::from_bytes([11; 32]),
        file_name: hub_core::content::ContentFileName::new("app.xdc".to_owned()).unwrap(),
        media_type: ContentType::new("application/x-webxdc".to_owned()).unwrap(),
        provider_device_id: DeviceId::from_bytes([12; 32]),
        provider_device_generation: 1,
        ext: Default::default(),
    };
    let app = WebxdcAppMeta {
        instance: [13; 16],
        salt: [14; 32],
        content_id: attachment.content_id,
        manifest_name: hub_core::bounded::BoundedString::new("Shared list".to_owned()).unwrap(),
        icon_hash: Some([15; 32]),
        bundle_hash: [16; 32],
    };
    let body = DirectMessageAttachments {
        version: WireVersion::new(),
        id_salt: [12; 16],
        reply_to: None,
        text: DirectMessageAttachmentsText::new(String::new()).unwrap(),
        attachments: BoundedVec::new(vec![attachment.clone()]).unwrap(),
        ext: DirectMessageAttachmentsExt {
            app: Some(app.clone()),
            ..Default::default()
        },
    };
    let encoded = encode_canonical_body(&body).unwrap();
    let decoded = decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap();
    assert_eq!(decoded, body);
    assert_eq!(decoded.ext.app, Some(app));
    // Every build knows the content type and the file; only field 4 is new.
    assert_eq!(
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
        "application/vnd.hub.direct-message-attachments.v1"
    );

    let mut missing_bundle = body;
    missing_bundle.ext.app = Some(WebxdcAppMeta {
        content_id: ContentId::from_bytes([16; 32]),
        ..missing_bundle.ext.app.clone().unwrap()
    });
    assert!(encode_canonical_body(&missing_bundle).is_err());
}

#[test]
fn the_meta_carries_the_plaintext_bundle_hash_and_rejects_a_zero_one() {
    let mut app = WebxdcAppMeta {
        instance: [13; 16],
        salt: [14; 32],
        content_id: ContentId::from_bytes([9; 32]),
        manifest_name: hub_core::bounded::BoundedString::new("Shared list".to_owned()).unwrap(),
        icon_hash: None,
        bundle_hash: [0x42; 32],
    };
    let bytes = postcard::to_allocvec(&app).unwrap();
    let decoded: WebxdcAppMeta = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(decoded.bundle_hash, [0x42; 32]);
    app.bundle_hash = [0; 32];
    assert!(app.validate_shape().is_err());
}

#[test]
fn an_old_meta_without_the_bundle_hash_does_not_decode() {
    let app = WebxdcAppMeta {
        instance: [13; 16],
        salt: [14; 32],
        content_id: ContentId::from_bytes([9; 32]),
        manifest_name: hub_core::bounded::BoundedString::new("Shared list".to_owned()).unwrap(),
        icon_hash: None,
        bundle_hash: [0x42; 32],
    };
    let mut old = postcard::to_allocvec(&app).unwrap();
    old.truncate(old.len() - 32);
    assert!(postcard::from_bytes::<WebxdcAppMeta>(&old).is_err());
}

#[test]
fn the_history_log_carries_an_update_as_kind_20_even() {
    assert_eq!(DmHistoryEntryKind::APP_UPDATE.code(), 20);
    assert_eq!(DmHistoryEntryKind::APP_UPDATE.code() % 2, 0);
    assert!(DmHistoryEntryKind::APP_UPDATE.is_known());
    let body = DmHistoryAppUpdate::new(
        AccountId::from_bytes([21; 32]),
        DeviceId::from_bytes([22; 32]),
        1_000,
        &update(),
    )
    .unwrap();
    let entry = DmHistoryEntry::encode(
        4,
        AccountId::from_bytes([21; 32]),
        &DecodedDmHistoryEntry::AppUpdate(body.clone()),
    )
    .unwrap();
    assert_eq!(entry.kind, DmHistoryEntryKind::APP_UPDATE);
    assert_eq!(
        entry.decode().unwrap(),
        DecodedDmHistoryEntry::AppUpdate(body.clone())
    );
    assert_eq!(body.update().unwrap(), update());
    // An older sibling keeps the payload and moves past it: kind 20 is even.
    let unknown = postcard::from_bytes::<DmHistoryEntryKind>(&[20]).unwrap();
    assert_eq!(unknown, DmHistoryEntryKind::APP_UPDATE);
    // The worst-case update -- the largest payload and summary and every seen entry --
    // still fits one entry with its author fields, and one sibling copy.
    let largest = DirectMessageAppUpdate {
        payload: hub_core::bounded::BoundedBytes::new(vec![b'x'; WEBXDC_MAX_UPDATE_BYTES]).unwrap(),
        summary: hub_core::bounded::BoundedString::new("s".repeat(WEBXDC_MAX_SUMMARY_BYTES))
            .unwrap(),
        seen: hub_core::bounded::BoundedVec::new(
            (0..WEBXDC_MAX_SEEN as u8)
                .map(|index| WebxdcSeen {
                    account: AccountId::from_bytes([index + 1; 32]),
                    device: DeviceId::from_bytes([index + 1; 32]),
                    serial: u64::MAX,
                })
                .collect(),
        )
        .unwrap(),
        ..update()
    };
    let largest = DmHistoryAppUpdate::new(
        AccountId::from_bytes([21; 32]),
        DeviceId::from_bytes([22; 32]),
        u64::MAX,
        &largest,
    )
    .unwrap();
    assert!(
        DmHistoryEntry::encode(
            5,
            AccountId::from_bytes([21; 32]),
            &DecodedDmHistoryEntry::AppUpdate(largest),
        )
        .is_ok()
    );
}

/// Golden bytes of a DM history app-update entry body (contract 4.4): author
/// account, author device, signed time, the update's canonical body, then
/// an empty extension region.
#[test]
fn a_history_app_update_entry_matches_its_golden_bytes() {
    let inner = hub_core::codec::encode_canonical_body(&update()).unwrap();
    let body = DmHistoryAppUpdate::new(
        AccountId::from_bytes([0x21; 32]),
        DeviceId::from_bytes([0x22; 32]),
        1_000,
        &update(),
    )
    .unwrap();
    let mut golden = vec![0x21; 32];
    golden.extend([0x22; 32]);
    golden.extend([0xe8, 0x07]);
    // The update's length as a varint, then its bytes; an empty extension region adds none.
    let mut length = inner.len();
    while length >= 0x80 {
        golden.push(u8::try_from(length & 0x7f).unwrap() | 0x80);
        length >>= 7;
    }
    golden.push(u8::try_from(length).unwrap());
    golden.extend(&inner);
    assert_eq!(
        hub_core::codec::encode_canonical_body(&body).unwrap(),
        golden
    );
    assert_eq!(
        hub_core::codec::decode_canonical_body::<DmHistoryAppUpdate>(&golden).unwrap(),
        body
    );
}

/// Final audit 2026-12-10: ext field 4 names the author device's newest checkpoint. It rides the
/// signed body, an update naming its own sequence is the checkpoint, and a value of 0 or past
/// the update's own sequence is refused.
#[test]
fn an_update_names_its_author_device_s_newest_checkpoint_in_ext_field_4() {
    let plain = DirectMessageAppUpdate::encode([7; 16], 5, b"{}", "", Vec::new(), 0).unwrap();
    let plain = decode_canonical_body::<DirectMessageAppUpdate>(&plain).unwrap();
    assert_eq!(plain.checkpoint(), 0);
    assert_eq!(plain.ext.checkpoint, None);

    let checkpoint = DirectMessageAppUpdate::encode([7; 16], 5, b"{}", "", Vec::new(), 5).unwrap();
    let decoded = decode_canonical_body::<DirectMessageAppUpdate>(&checkpoint).unwrap();
    assert_eq!(decoded.checkpoint(), 5);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), checkpoint);

    let after = DirectMessageAppUpdate::encode([7; 16], 9, b"{}", "", Vec::new(), 5).unwrap();
    assert_eq!(
        decode_canonical_body::<DirectMessageAppUpdate>(&after)
            .unwrap()
            .checkpoint(),
        5
    );

    assert!(DirectMessageAppUpdate::encode([7; 16], 5, b"{}", "", Vec::new(), 6).is_err());
    for invalid in [Some(0), Some(4)] {
        let mut body = update();
        body.ext.checkpoint = invalid;
        assert!(encode_canonical_body(&body).is_err(), "{invalid:?}");
    }
    let mut body = update();
    body.ext.checkpoint = Some(3);
    let encoded = encode_canonical_body(&body).unwrap();
    assert!(encoded.len() <= WEBXDC_UPDATE_BODY_BYTES);
}

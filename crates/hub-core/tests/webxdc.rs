//! Note 33, S3: the mini app DM state wire.

use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DirectMessageAttachment, DirectMessageAttachments,
        DirectMessageAttachmentsExt, DirectMessageAttachmentsText, DirectMessageContentKey,
    },
    dm_history::{
        DM_HISTORY_ENTRY_PAYLOAD_BYTES, DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryEntryKind,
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
    let body = update();
    let entry = DmHistoryEntry::encode(
        4,
        AccountId::from_bytes([21; 32]),
        &DecodedDmHistoryEntry::AppUpdate(body.clone()),
    )
    .unwrap();
    assert_eq!(entry.kind, DmHistoryEntryKind::APP_UPDATE);
    assert_eq!(
        entry.decode().unwrap(),
        DecodedDmHistoryEntry::AppUpdate(body)
    );
    // An older sibling keeps the payload and moves past it: kind 20 is even.
    let unknown = postcard::from_bytes::<DmHistoryEntryKind>(&[20]).unwrap();
    assert_eq!(unknown, DmHistoryEntryKind::APP_UPDATE);
    let largest = DirectMessageAppUpdate {
        payload: hub_core::bounded::BoundedBytes::new(vec![b'x'; WEBXDC_MAX_UPDATE_BYTES]).unwrap(),
        ..update()
    };
    assert!(
        DmHistoryEntry::encode(
            5,
            AccountId::from_bytes([21; 32]),
            &DecodedDmHistoryEntry::AppUpdate(largest),
        )
        .is_ok()
    );
}

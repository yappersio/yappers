use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    content::{CONTENT_MAX_CIPHERTEXT_BYTES, CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    direct_message::*,
    ids::{CiphertextBlobHash, ContentId, DeliveryId, DeviceId},
    limits::CONTENT_FILE_NAME_BYTES,
    wire::{ContentType, WireVersion},
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/direct-message-reply-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn reply(target: u8, text: &str) -> DirectMessageReply {
    DirectMessageReply {
        version: WireVersion::new(),
        reply_to: DeliveryId::from_bytes([target; 16]),
        text: DirectMessageText::new(text.to_owned()).unwrap(),
    }
}

#[test]
fn reply_vectors_round_trip_and_maximum_hits_the_exact_bound() {
    let maximum = reply(6, &"d".repeat(DIRECT_MESSAGE_TEXT_BYTES));
    for (name, value) in [
        ("value", reply(5, "on my way")),
        ("maximum", maximum.clone()),
    ] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, vector(&format!("reply.{name}")));
        assert_eq!(
            decode_canonical_body::<DirectMessageReply>(&encoded).unwrap(),
            value
        );
    }
    assert_eq!(
        encode_canonical_body(&maximum).unwrap().len(),
        DIRECT_MESSAGE_REPLY_BYTES
    );
}

#[test]
fn reply_rejects_a_zero_target_and_an_empty_or_over_long_text() {
    assert!(encode_canonical_body(&reply(0, "hello")).is_err());
    let mut empty = reply(5, "hello");
    empty.text = DirectMessageText::new(String::new()).unwrap();
    assert!(encode_canonical_body(&empty).is_err());
    assert!(DirectMessageText::new("d".repeat(DIRECT_MESSAGE_TEXT_BYTES + 1)).is_err());
}

#[test]
fn reply_rejects_unknown_version_and_noncanonical_or_truncated_encodings() {
    let raw = vector("reply.value");
    let mut bad = raw.clone();
    bad[0] = 2;
    assert!(decode_canonical_body::<DirectMessageReply>(&bad).is_err());

    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<DirectMessageReply>(&bad).is_err());

    let mut bad = raw.clone();
    bad[1..17].fill(0);
    assert!(decode_canonical_body::<DirectMessageReply>(&bad).is_err());

    for end in 0..raw.len() {
        assert!(decode_canonical_body::<DirectMessageReply>(&raw[..end]).is_err());
    }
}

fn attachment(marker: u8) -> DirectMessageAttachment {
    DirectMessageAttachment {
        content_id: ContentId::from_bytes([marker; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([marker.wrapping_add(1); 32]),
        ciphertext_bytes: 300,
        plaintext_bytes: 12,
        content_key: DirectMessageContentKey::from_bytes([marker.wrapping_add(2); 32]),
        file_name: ContentFileName::new("photo.png".to_owned()).unwrap(),
        media_type: ContentType::new("image/png".to_owned()).unwrap(),
        provider_device_id: DeviceId::from_bytes([marker.wrapping_add(3); 32]),
        provider_device_generation: 1,
    }
}

fn attachments(
    reply_to: Option<u8>,
    text: &str,
    files: Vec<DirectMessageAttachment>,
) -> DirectMessageAttachments {
    DirectMessageAttachments {
        version: WireVersion::new(),
        reply_to: reply_to.map(|target| DeliveryId::from_bytes([target; 16])),
        text: DirectMessageAttachmentsText::new(text.to_owned()).unwrap(),
        attachments: BoundedVec::new(files).unwrap(),
    }
}

/// Test round 1, T29h: a DM with files round-trips, with or without a caption
/// or a reply, and the largest one encodes to exactly its stated bound, which
/// still archives as one DM.
#[test]
fn attachments_round_trip_and_maximum_hits_the_exact_bound() {
    for value in [
        attachments(None, "", vec![attachment(1)]),
        attachments(Some(9), "look", vec![attachment(1), attachment(2)]),
    ] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap(),
            value
        );
    }

    let largest = |marker: u8| DirectMessageAttachment {
        ciphertext_bytes: CONTENT_MAX_CIPHERTEXT_BYTES,
        plaintext_bytes: CONTENT_MAX_PLAINTEXT_BYTES,
        file_name: ContentFileName::new("f".repeat(CONTENT_FILE_NAME_BYTES)).unwrap(),
        media_type: ContentType::new("m".repeat(ContentType::MAX_BYTES)).unwrap(),
        provider_device_generation: u32::MAX,
        ..attachment(marker)
    };
    let maximum = attachments(
        Some(9),
        &"t".repeat(DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES),
        (1..=u8::try_from(DIRECT_MESSAGE_ATTACHMENTS).unwrap())
            .map(largest)
            .collect(),
    );
    let encoded = encode_canonical_body(&maximum).unwrap();
    assert_eq!(encoded.len(), DIRECT_MESSAGE_ATTACHMENTS_BYTES);
    assert!(encoded.len() <= DIRECT_MESSAGE_TEXT_BYTES);
    assert_eq!(
        decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap(),
        maximum
    );
    assert!(
        DirectMessageAttachmentsText::new("t".repeat(DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES + 1))
            .is_err()
    );
}

/// Test round 1, T29h: no file, one file twice, a zero id, key or device
/// generation, an empty name, sizes out of bounds and a zero reply target are
/// all refused.
#[test]
fn attachments_reject_empty_duplicate_or_malformed_files() {
    assert!(encode_canonical_body(&attachments(None, "hi", Vec::new())).is_err());
    assert!(
        encode_canonical_body(&attachments(None, "", vec![attachment(1), attachment(1)])).is_err()
    );
    assert!(encode_canonical_body(&attachments(Some(0), "", vec![attachment(1)])).is_err());

    let mut refused = Vec::new();
    let mut file = attachment(1);
    file.content_id = ContentId::from_bytes([0; 32]);
    refused.push(file);
    let mut file = attachment(1);
    file.content_key = DirectMessageContentKey::from_bytes([0; 32]);
    refused.push(file);
    let mut file = attachment(1);
    file.provider_device_generation = 0;
    refused.push(file);
    let mut file = attachment(1);
    file.file_name = ContentFileName::new(String::new()).unwrap();
    refused.push(file);
    let mut file = attachment(1);
    file.plaintext_bytes = file.ciphertext_bytes;
    refused.push(file);
    let mut file = attachment(1);
    file.ciphertext_bytes = CONTENT_MAX_CIPHERTEXT_BYTES + 1;
    refused.push(file);
    for file in refused {
        assert!(encode_canonical_body(&attachments(None, "", vec![file])).is_err());
    }
}

#[test]
fn attachments_reject_noncanonical_or_truncated_encodings() {
    let raw = encode_canonical_body(&attachments(Some(9), "look", vec![attachment(1)])).unwrap();
    let mut bad = raw.clone();
    bad[0] = 2;
    assert!(decode_canonical_body::<DirectMessageAttachments>(&bad).is_err());

    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<DirectMessageAttachments>(&bad).is_err());

    for end in 0..raw.len() {
        assert!(decode_canonical_body::<DirectMessageAttachments>(&raw[..end]).is_err());
    }
    assert!(format!("{:?}", attachment(1)).contains("[REDACTED]"));
}

#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    channel_message_payload::*,
    codec::decode_canonical_body,
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, CONTENT_MAX_PLAINTEXT_BYTES,
        ContentFileName, content_chunk_count,
    },
    giphy::{ChannelMessageGif, GiphyGif, GiphyGifId, GiphyMediaUrl, GiphyTitle},
    ids::{CiphertextBlobHash, ContentId, RoomOperationId},
    sticker::{StickerMarker, StickerTitle},
    wire::{ContentType, WireVersion},
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/channel-message-payload-vectors.txt")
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

#[test]
fn a_received_text_over_the_author_limit_decodes() {
    let value = payload(Some(&"a".repeat(4_001)), vec![]);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
        value
    );
}

#[test]
fn a_text_over_the_byte_bound_is_refused() {
    let encoded = encode_canonical_body(&payload(
        Some(&"a".repeat(CHANNEL_MESSAGE_TEXT_BYTES)),
        vec![],
    ))
    .unwrap();
    // Version, the `Some` tag, then the two-byte string length.
    let mut over = encoded.clone();
    let mut length = Vec::new();
    let mut value = CHANNEL_MESSAGE_TEXT_BYTES + 1;
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            length.push(byte);
            break;
        }
        length.push(byte | 0x80);
    }
    over.splice(2..4, length);
    over.push(b'a');
    assert!(decode_canonical_body::<ChannelMessagePayload>(&over).is_err());
}

fn reference_value() -> ChannelMessageAttachmentReference {
    ChannelMessageAttachmentReference {
        version: WireVersion::new(),
        origin_operation_id: RoomOperationId::from_bytes([1; 32]),
        content_id: ContentId::from_bytes([2; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([3; 32]),
        ciphertext_bytes: 1204,
        plaintext_bytes: 1000,
        file_name: ContentFileName::new("photo.png".to_owned()).unwrap(),
        media_type: ContentType::new("image/png".to_owned()).unwrap(),
        ext: Default::default(),
    }
}

/// Every variable-width field at its own worst case: proves
/// `CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES` for real rather than by
/// arithmetic alone.
fn reference_maximum() -> ChannelMessageAttachmentReference {
    let plaintext_bytes = CONTENT_MAX_PLAINTEXT_BYTES;
    let chunk_count = content_chunk_count(plaintext_bytes).unwrap();
    let ciphertext_bytes = CONTENT_CONTAINER_PREFIX_BYTES as u64
        + plaintext_bytes
        + chunk_count * CONTENT_AEAD_TAG_BYTES as u64;
    ChannelMessageAttachmentReference {
        version: WireVersion::new(),
        origin_operation_id: RoomOperationId::from_bytes([9; 32]),
        content_id: ContentId::from_bytes([10; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([11; 32]),
        ciphertext_bytes,
        plaintext_bytes,
        file_name: ContentFileName::new("f".repeat(255)).unwrap(),
        media_type: ContentType::new("m".repeat(127)).unwrap(),
        ext: full_region(CHANNEL_MESSAGE_ATTACHMENT_EXTENSION_BYTES),
    }
}

fn payload(
    text: Option<&str>,
    attachments: Vec<ChannelMessageAttachmentReference>,
) -> ChannelMessagePayload {
    ChannelMessagePayload {
        ext: Default::default(),
        version: WireVersion::new(),
        text: text.map(|value| ChannelMessageText::new(value.to_owned()).unwrap()),
        attachments: ChannelMessageAttachmentRefs::new(attachments).unwrap(),
    }
}

#[test]
fn reference_vectors_round_trip_and_hit_the_exact_maximum_bound() {
    for (name, value) in [
        ("value", reference_value()),
        ("maximum", reference_maximum()),
    ] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, vector(&format!("reference.{name}")));
        assert_eq!(
            decode_canonical_body::<ChannelMessageAttachmentReference>(&encoded).unwrap(),
            value
        );
    }
    assert_eq!(
        encode_canonical_body(&reference_maximum()).unwrap().len(),
        CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES
    );
}

#[test]
fn payload_vectors_round_trip_and_maximum_hits_the_exact_plaintext_ceiling() {
    let maximum = payload(
        Some(&maximum_text()),
        vec![reference_maximum(); CHANNEL_MESSAGE_ATTACHMENT_REFS],
    );
    let cases = [
        (
            "text_only",
            payload(Some("hello from ADR 0055 slice S23"), vec![]),
        ),
        ("attachment_only", payload(None, vec![reference_value()])),
        (
            "both",
            payload(Some("see attached"), vec![reference_value()]),
        ),
        ("maximum", maximum.clone()),
    ];
    for (name, value) in cases {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, vector(&format!("payload.{name}")));
        assert_eq!(
            decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
            value
        );
    }
    assert_eq!(
        encode_canonical_body(&maximum).unwrap().len(),
        CHANNEL_MESSAGE_PAYLOAD_CORE_BYTES
    );
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_channel_message_payload_vectors() {
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    for (name, value) in [
        ("value", reference_value()),
        ("maximum", reference_maximum()),
    ] {
        println!(
            "reference.{name}={}",
            hex(&encode_canonical_body(&value).unwrap())
        );
    }
    let maximum = payload(
        Some(&maximum_text()),
        vec![reference_maximum(); CHANNEL_MESSAGE_ATTACHMENT_REFS],
    );
    let cases = [
        (
            "text_only",
            payload(Some("hello from ADR 0055 slice S23"), vec![]),
        ),
        ("attachment_only", payload(None, vec![reference_value()])),
        (
            "both",
            payload(Some("see attached"), vec![reference_value()]),
        ),
        ("maximum", maximum.clone()),
    ];
    for (name, value) in &cases {
        println!(
            "payload.{name}={}",
            hex(&encode_canonical_body(value).unwrap())
        );
    }
    println!(
        "payload.refs={}",
        hex(&encode_canonical_body(&with_refs(
            "see #general and @Ana",
            vec![channel_ref(4, 8, 0x21)],
            vec![member_ref(17, 4, 0x22)],
        ))
        .unwrap())
    );
    for (name, payload) in [
        (
            "text_reply",
            payload(Some("hello from ADR 0055 slice S23"), vec![]),
        ),
        (
            "both_reply",
            payload(Some("see attached"), vec![reference_value()]),
        ),
    ] {
        let body = ChannelMessageBody {
            payload,
            reply_to: Some(reply_value()),
        };
        println!("body.{name}={}", hex(&body.encode().unwrap()));
    }
    println!(
        "reply.value={}",
        hex(&encode_canonical_body(&reply_value()).unwrap())
    );
}

fn gif() -> ChannelMessageGif {
    ChannelMessageGif {
        version: WireVersion::new(),
        gif: GiphyGif {
            id: GiphyGifId::parse("abc123").unwrap(),
            title: GiphyTitle::sanitized("A waving crab"),
            animated_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy.gif")
                .unwrap(),
            still_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy_s.gif")
                .unwrap(),
            width: 480,
            height: 270,
        },
    }
}

fn sticker() -> StickerMarker {
    StickerMarker {
        title: StickerTitle::sanitized("Party"),
        width: 160,
        height: 160,
        sticker_id: [7; 32],
        pack_item: Some(RoomOperationId::from_bytes([8; 32])),
        ext: Default::default(),
    }
}

/// The GIF and sticker markers sit in even fields (10 and 12), so an older
/// reader keeps them and shows the `GIF` text or the `.webp` attachment.
#[test]
fn gif_and_sticker_markers_round_trip_in_their_even_fields() {
    let mut with_gif = payload(Some("GIF"), vec![]);
    with_gif.ext.gif = Some(gif());
    let encoded = encode_canonical_body(&with_gif).unwrap();
    assert_eq!(
        decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
        with_gif
    );

    let mut with_sticker = payload(None, vec![reference_value()]);
    with_sticker.ext.sticker = Some(sticker());
    let encoded = encode_canonical_body(&with_sticker).unwrap();
    assert_eq!(
        decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
        with_sticker
    );
}

/// An unknown even field is kept byte for byte; an unknown odd field makes
/// the payload unknown rather than malformed.
#[test]
fn an_unknown_even_field_is_kept_and_an_unknown_odd_field_is_unknown() {
    let mut value = payload(Some("GIF"), vec![]);
    value.ext.gif = Some(gif());
    // Field 20: 8 to 18 are known (poll, GIF, sticker, mini app, its mode and carry).
    value.ext.unknown = postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[2, 20, 0])
        .unwrap()
        .unknown;
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap();
    assert_eq!(decoded, value);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);

    let mut critical = payload(Some("GIF"), vec![]);
    critical.ext.unknown = postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[2, 13, 0])
        .unwrap()
        .unknown;
    let raw = postcard::to_allocvec(&critical).unwrap();
    assert!(matches!(
        decode_canonical_body::<ChannelMessagePayload>(&raw),
        Err(hub_core::codec::CanonicalWireError::Unknown(_))
    ));
}

#[test]
fn payload_rejects_carrying_nothing_and_a_redundant_empty_text() {
    // Neither text nor any attachment: nothing for the message to carry.
    assert!(encode_canonical_body(&payload(None, vec![])).is_err());
    // `Some("")` is a second, redundant encoding of "no text" -- rejected
    // even though an attachment is present to satisfy the "carries
    // something" rule on its own.
    let mut empty_text = payload(None, vec![reference_value()]);
    empty_text.text = Some(ChannelMessageText::new(String::new()).unwrap());
    assert!(encode_canonical_body(&empty_text).is_err());
}

#[test]
fn payload_text_over_its_bound_cannot_even_be_constructed() {
    assert!(ChannelMessageText::new("m".repeat(CHANNEL_MESSAGE_TEXT_BYTES + 1)).is_err());
    ChannelMessageText::new("m".repeat(CHANNEL_MESSAGE_TEXT_BYTES)).unwrap();
}

#[test]
fn payload_rejects_more_than_the_attachment_reference_bound() {
    let over = vec![reference_value(); CHANNEL_MESSAGE_ATTACHMENT_REFS + 1];
    assert!(ChannelMessageAttachmentRefs::new(over).is_err());
    let exact = vec![reference_value(); CHANNEL_MESSAGE_ATTACHMENT_REFS];
    ChannelMessageAttachmentRefs::new(exact).unwrap();
}

#[test]
fn reference_file_name_rejects_empty_over_long_and_control_characters() {
    let mut bad = reference_value();
    bad.file_name = ContentFileName::new(String::new()).unwrap();
    assert!(encode_canonical_body(&bad).is_err());

    assert!(ContentFileName::new("f".repeat(256)).is_err());

    let mut bad = reference_value();
    bad.file_name = ContentFileName::new("bad\u{7}name.png".to_owned()).unwrap();
    assert!(encode_canonical_body(&bad).is_err());
}

#[test]
fn reference_media_type_rejects_malformed_values() {
    assert!(ContentType::new(String::new()).is_err());
    assert!(ContentType::new("caf\u{e9}".to_owned()).is_err());
    assert!(ContentType::new("x".repeat(128)).is_err());
    ContentType::new("image/png".to_owned()).unwrap();
}

#[test]
fn reference_rejects_zero_identity_selectors_and_inconsistent_sizes() {
    for index in 0..3 {
        let mut bad = reference_value();
        match index {
            0 => bad.origin_operation_id = RoomOperationId::from_bytes([0; 32]),
            1 => bad.content_id = ContentId::from_bytes([0; 32]),
            _ => bad.ciphertext_blob_hash = CiphertextBlobHash::from_bytes([0; 32]),
        }
        assert!(encode_canonical_body(&bad).is_err());
    }
    let mut zero_plaintext = reference_value();
    zero_plaintext.plaintext_bytes = 0;
    assert!(encode_canonical_body(&zero_plaintext).is_err());

    let mut over_max_plaintext = reference_value();
    over_max_plaintext.plaintext_bytes = CONTENT_MAX_PLAINTEXT_BYTES + 1;
    assert!(encode_canonical_body(&over_max_plaintext).is_err());

    let mut wrong_ciphertext = reference_value();
    wrong_ciphertext.ciphertext_bytes += 1;
    assert!(encode_canonical_body(&wrong_ciphertext).is_err());
    let mut wrong_ciphertext = reference_value();
    wrong_ciphertext.ciphertext_bytes -= 1;
    assert!(encode_canonical_body(&wrong_ciphertext).is_err());
}

#[test]
fn reference_rejects_unknown_version_and_noncanonical_or_truncated_encodings() {
    let raw = vector("reference.value");
    let mut bad = raw.clone();
    bad[0] = 2;
    assert!(decode_canonical_body::<ChannelMessageAttachmentReference>(&bad).is_err());

    let mut bad = raw.clone();
    bad.splice(0..1, [0x81, 0]);
    assert!(decode_canonical_body::<ChannelMessageAttachmentReference>(&bad).is_err());

    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<ChannelMessageAttachmentReference>(&bad).is_err());

    for end in 0..raw.len() {
        assert!(decode_canonical_body::<ChannelMessageAttachmentReference>(&raw[..end]).is_err());
    }
}

#[test]
fn payload_rejects_unknown_version_and_noncanonical_or_truncated_encodings() {
    let raw = vector("payload.both");
    let mut bad = raw.clone();
    bad[0] = 2;
    assert!(decode_canonical_body::<ChannelMessagePayload>(&bad).is_err());

    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<ChannelMessagePayload>(&bad).is_err());

    for end in 0..raw.len() {
        assert!(decode_canonical_body::<ChannelMessagePayload>(&raw[..end]).is_err());
    }
}

fn reply_value() -> ChannelMessageReplyReference {
    ChannelMessageReplyReference {
        ext: Default::default(),
        version: WireVersion::new(),
        target_operation_id: RoomOperationId::from_bytes([7; 32]),
    }
}

#[test]
fn reply_reference_vector_round_trips_at_its_exact_size() {
    let encoded = encode_canonical_body(&reply_value()).unwrap();
    assert_eq!(encoded, vector("reply.value"));
    assert_eq!(encoded.len(), CHANNEL_MESSAGE_REPLY_REFERENCE_BYTES);
    assert_eq!(
        decode_canonical_body::<ChannelMessageReplyReference>(&encoded).unwrap(),
        reply_value()
    );
}

#[test]
fn payload_and_reply_regions_have_separate_unambiguous_boundaries() {
    for payload_field in [false, true] {
        for reply_field in [false, true] {
            let mut body = ChannelMessageBody {
                payload: payload(Some("region boundary"), vec![]),
                reply_to: Some(reply_value()),
            };
            if payload_field {
                // Field 20: 8 to 18 are known (poll, GIF, sticker, mini app, its mode and carry).
                body.payload.ext = postcard::from_bytes(&[3, 20, 1, 0xa5]).unwrap();
            }
            if reply_field {
                body.reply_to.as_mut().unwrap().ext =
                    postcard::from_bytes(&[3, 4, 1, 0x5a]).unwrap();
            }
            let bytes = body.encode().unwrap();
            assert_eq!(ChannelMessageBody::decode(&bytes).unwrap(), body);
            body.reply_to = None;
            assert_eq!(
                ChannelMessageBody::decode(&body.encode().unwrap()).unwrap(),
                body
            );
        }
    }
}

#[test]
fn body_with_a_reply_trails_the_reference_after_the_payload() {
    let cases = [
        (
            "text_reply",
            payload(Some("hello from ADR 0055 slice S23"), vec![]),
        ),
        (
            "both_reply",
            payload(Some("see attached"), vec![reference_value()]),
        ),
    ];
    for (name, payload) in cases {
        let body = ChannelMessageBody {
            payload,
            reply_to: Some(reply_value()),
        };
        let encoded = body.encode().unwrap();
        assert_eq!(encoded, vector(&format!("body.{name}")));
        assert_eq!(ChannelMessageBody::decode(&encoded).unwrap(), body);
    }
}

/// T20: a message without a reply is its bare payload, byte for byte, and
/// decodes and re-encodes unchanged.
#[test]
fn body_without_a_reply_is_its_bare_payload_byte_for_byte() {
    for name in ["text_only", "attachment_only", "both", "maximum"] {
        let raw = vector(&format!("payload.{name}"));
        let body = ChannelMessageBody::decode(&raw).unwrap();
        assert_eq!(body.reply_to, None);
        assert_eq!(
            body.payload,
            decode_canonical_body::<ChannelMessagePayload>(&raw).unwrap()
        );
        assert_eq!(body.encode().unwrap(), raw);
    }
}

#[test]
fn body_rejects_a_malformed_reply_reference_and_bytes_after_it() {
    let raw = vector("body.text_reply");
    let reference_at = raw.len() - CHANNEL_MESSAGE_REPLY_REFERENCE_BYTES;

    let mut trailing = raw.clone();
    trailing.push(0);
    assert!(ChannelMessageBody::decode(&trailing).is_err());

    for cut in 1..CHANNEL_MESSAGE_REPLY_REFERENCE_BYTES {
        assert!(ChannelMessageBody::decode(&raw[..raw.len() - cut]).is_err());
    }

    let mut unknown_version = raw.clone();
    unknown_version[reference_at] = 2;
    assert!(ChannelMessageBody::decode(&unknown_version).is_err());

    let mut zero_target = raw.clone();
    zero_target[reference_at + 1..].fill(0);
    assert!(ChannelMessageBody::decode(&zero_target).is_err());

    let zero = ChannelMessageReplyReference {
        target_operation_id: RoomOperationId::from_bytes([0; 32]),
        ..reply_value()
    };
    assert!(encode_canonical_body(&zero).is_err());
    let body = ChannelMessageBody {
        payload: payload(Some("hello"), vec![]),
        reply_to: Some(zero),
    };
    assert!(body.encode().is_err());

    // A reply's bytes are no bare payload: the reference is not a payload
    // field, so a reader that ignores replies refuses them rather than
    // misreading them.
    assert!(decode_canonical_body::<ChannelMessagePayload>(&raw).is_err());
}

/// A region of exactly `encoded_len` bytes, its length prefix included,
/// holding one ignorable field this build does not know.
fn full_region<T: serde::de::DeserializeOwned>(encoded_len: usize) -> T {
    let entries = encoded_len - 2;
    let value = entries - 1 - 2;
    assert!((128..1 << 14).contains(&entries) && (128..1 << 14).contains(&value));
    let mut raw = Vec::new();
    for length in [entries, value] {
        raw.extend_from_slice(&[(length as u8) | 0x80, (length >> 7) as u8]);
        if length == entries {
            raw.push(100);
        }
    }
    raw.resize(raw.len() + value, 0x5a);
    postcard::from_bytes(&raw).unwrap()
}

fn push_varint(mut value: usize, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// An attachment region holding one unknown `field` with `value_len` bytes.
fn attachment_region(field: u16, value_len: usize) -> hub_core::codec::OpaqueExtensions {
    let mut content = Vec::new();
    push_varint(usize::from(field), &mut content);
    push_varint(value_len, &mut content);
    content.resize(content.len() + value_len, 0x5a);
    let mut framed = Vec::new();
    push_varint(content.len(), &mut framed);
    framed.extend_from_slice(&content);
    postcard::from_bytes(&framed).unwrap()
}

fn payload_with_attachment_region(ext: hub_core::codec::OpaqueExtensions) -> ChannelMessagePayload {
    let mut reference = reference_value();
    reference.ext = ext;
    payload(Some("hi"), vec![reference])
}

#[test]
fn an_attachment_keeps_an_unknown_ignorable_field() {
    let value = payload_with_attachment_region(attachment_region(60_000, 8));
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap();
    assert_eq!(decoded, value);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
}

#[test]
fn an_attachment_with_an_unknown_critical_field_makes_the_message_unknown() {
    let value = payload_with_attachment_region(attachment_region(60_001, 8));
    assert!(matches!(
        encode_canonical_body(&value),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::CriticalField(60_001)
        ))
    ));
}

#[test]
fn a_received_attachment_with_an_unknown_critical_field_is_unknown() {
    let value = payload_with_attachment_region(attachment_region(60_001, 8));
    let encoded = hub_core::codec::encode_canonical_body_preserving_unknown(&value).unwrap();
    assert!(matches!(
        decode_canonical_body::<ChannelMessagePayload>(&encoded),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::CriticalField(60_001)
        ))
    ));
}

#[test]
fn an_attachment_region_over_its_cap_is_refused() {
    let value = payload_with_attachment_region(attachment_region(
        60_000,
        CHANNEL_MESSAGE_ATTACHMENT_EXTENSION_BYTES - 3 - 2 + 1,
    ));
    assert!(matches!(
        encode_canonical_body(&value),
        Err(hub_core::codec::CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

/// Freeze bounds: the largest payload, with a full region, and a reply with
/// a full region of its own, encode together at exactly the body ceiling,
/// inside one channel object; one byte more in either region is refused.
#[test]
fn body_with_a_reply_and_full_regions_fits_one_channel_object() {
    let mut body = ChannelMessageBody {
        payload: payload(
            Some(&maximum_text()),
            vec![reference_maximum(); CHANNEL_MESSAGE_ATTACHMENT_REFS],
        ),
        reply_to: Some(reply_value()),
    };
    body.payload.ext = full_region(hub_core::limits::CHANNEL_MESSAGE_EXTENSION_BYTES);
    body.reply_to.as_mut().unwrap().ext = full_region(CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES);
    let encoded = body.encode().unwrap();
    assert_eq!(encoded.len(), CHANNEL_MESSAGE_BODY_BYTES);
    assert!(encoded.len() <= hub_core::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES);
    assert_eq!(ChannelMessageBody::decode(&encoded).unwrap(), body);

    let mut over = body.clone();
    over.payload.ext = full_region(hub_core::limits::CHANNEL_MESSAGE_EXTENSION_BYTES + 1);
    assert!(over.encode().is_err());
    let mut over = body;
    over.reply_to.as_mut().unwrap().ext = full_region(CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES + 1);
    assert!(over.encode().is_err());
}

/// The 4,000-character limit is the only one a user meets: 4,000 emoji
/// (four bytes each) or 4,000 CJK characters (three bytes each), with a reply
/// and eight attachments, encode and read back.
#[test]
fn four_thousand_emoji_or_cjk_characters_with_a_reply_and_eight_files_encode() {
    for character in ["\u{1f600}", "\u{754c}"] {
        let text = character.repeat(hub_core::limits::MESSAGE_TEXT_CHARS);
        let body = ChannelMessageBody {
            payload: payload(
                Some(&text),
                vec![reference_maximum(); CHANNEL_MESSAGE_ATTACHMENT_REFS],
            ),
            reply_to: Some(reply_value()),
        };
        let encoded = body.encode().unwrap();
        assert_eq!(ChannelMessageBody::decode(&encoded).unwrap(), body);
    }
}

fn maximum_text() -> String {
    "\u{1f980}".repeat(CHANNEL_MESSAGE_TEXT_BYTES / 4) + &"m".repeat(CHANNEL_MESSAGE_TEXT_BYTES % 4)
}

fn channel_ref(start: u16, len: u16, marker: u8) -> ChannelRef {
    ChannelRef {
        start,
        len,
        channel_id: hub_core::ids::RoomChannelId::from_bytes([marker; 32]),
    }
}

fn member_ref(start: u16, len: u16, marker: u8) -> MemberRef {
    MemberRef {
        start,
        len,
        account_id: hub_core::ids::AccountId::from_bytes([marker; 32]),
    }
}

fn with_refs(
    text: &str,
    channels: Vec<ChannelRef>,
    members: Vec<MemberRef>,
) -> ChannelMessagePayload {
    let mut value = payload(Some(text), vec![]);
    value.ext.channel_refs = (!channels.is_empty()).then(|| ChannelRefs::new(channels).unwrap());
    value.ext.member_refs = (!members.is_empty()).then(|| MemberRefs::new(members).unwrap());
    value
}

/// #220: the references vector, and round trips with none, one and the most
/// of each kind.
#[test]
fn references_round_trip_and_match_the_vector() {
    let value = with_refs(
        "see #general and @Ana",
        vec![channel_ref(4, 8, 0x21)],
        vec![member_ref(17, 4, 0x22)],
    );
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(encoded, vector("payload.refs"));
    assert_eq!(
        decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
        value
    );
    assert_eq!(
        valid_text_refs("see #general and @Ana", &value.ext),
        vec![
            TextRef {
                start: 4,
                end: 12,
                target: TextRefTarget::Channel(hub_core::ids::RoomChannelId::from_bytes(
                    [0x21; 32]
                )),
            },
            TextRef {
                start: 17,
                end: 21,
                target: TextRefTarget::Member(hub_core::ids::AccountId::from_bytes([0x22; 32])),
            },
        ]
    );

    let text =
        "#c ".repeat(CHANNEL_MESSAGE_CHANNEL_REFS) + &"@m ".repeat(CHANNEL_MESSAGE_MEMBER_REFS);
    let channels = (0..CHANNEL_MESSAGE_CHANNEL_REFS)
        .map(|index| channel_ref(u16::try_from(index * 3).unwrap(), 2, 1))
        .collect::<Vec<_>>();
    let members = (0..CHANNEL_MESSAGE_MEMBER_REFS)
        .map(|index| member_ref(u16::try_from(48 + index * 3).unwrap(), 2, 2))
        .collect::<Vec<_>>();
    let full = with_refs(&text, channels.clone(), members);
    let encoded = encode_canonical_body(&full).unwrap();
    assert_eq!(
        decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
        full
    );
    assert_eq!(valid_text_refs(&text, &full.ext).len(), 32);
    let mut over = channels;
    over.push(channel_ref(0, 2, 1));
    assert!(ChannelRefs::new(over).is_err());
}

/// #220: a reader without the reference fields (an older build) keeps the text
/// as typed: the fields are even, so the unknown region decodes and is ignored.
#[test]
fn a_reader_without_the_reference_fields_shows_the_text_as_typed() {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldPayload {
        version: WireVersion,
        text: Option<ChannelMessageText>,
        attachments: ChannelMessageAttachmentRefs,
        ext: hub_core::codec::OpaqueExtensions,
    }
    let value = with_refs(
        "see #general and @Ana",
        vec![channel_ref(4, 8, 0x21)],
        vec![member_ref(17, 4, 0x22)],
    );
    let encoded = encode_canonical_body(&value).unwrap();
    let old: OldPayload = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.text.unwrap().as_str(), "see #general and @Ana");
    let fields: Vec<u16> = old.ext.unknown.iter().map(|(field, _)| field).collect();
    assert_eq!(fields, vec![2, 4]);
    assert_eq!(
        hub_core::codec::ExtensionRegion::unknown_critical(&old.ext),
        None,
        "a reader without the references may ignore them"
    );
}

/// #220: the reference payload vector stays byte for byte.
#[test]
fn the_channel_reference_vector_is_frozen() {
    let value = with_refs(
        "see #general and @Ana",
        vec![channel_ref(4, 8, 0x21)],
        vec![member_ref(17, 4, 0x22)],
    );
    assert_eq!(
        encode_canonical_body(&value).unwrap(),
        vector("payload.refs")
    );
}

/// #220: every unusable reference is skipped and the rest kept: off a
/// character boundary, not at its sigil, overlapping, out of order, past the
/// end, too short, a zero id, and one kind overlapping another.
#[test]
fn unusable_references_are_skipped_and_the_rest_kept() {
    let text = "a\u{e9} #one #two @x";
    // "a" (0), "é" (1..3), " " (3), "#one" (4..8), " " (8), "#two" (9..13), " " (13), "@x" (14..16).
    let good = channel_ref(4, 4, 1);
    let cases = [
        channel_ref(2, 3, 1), // inside "é"
        channel_ref(3, 5, 1), // starts at a space
        channel_ref(5, 3, 1), // not at '#'
        channel_ref(9, 8, 1), // past the end
        channel_ref(9, 1, 1), // the sigil alone
        channel_ref(9, 4, 0), // zero id
    ];
    for bad in cases {
        let value = with_refs(text, vec![good, bad], vec![]);
        assert_eq!(valid_text_refs(text, &value.ext).len(), 1, "{bad:?}");
    }
    // Out of order and overlapping within a kind: the later one is skipped.
    let value = with_refs(text, vec![channel_ref(9, 4, 2), good], vec![]);
    assert_eq!(valid_text_refs(text, &value.ext).len(), 1);
    let value = with_refs(text, vec![good, channel_ref(6, 2, 2)], vec![]);
    assert_eq!(valid_text_refs(text, &value.ext).len(), 1);
    // A member reference may not start at '#', nor overlap a channel one.
    let value = with_refs(
        text,
        vec![good],
        vec![member_ref(4, 4, 3), member_ref(14, 2, 3)],
    );
    let kept = valid_text_refs(text, &value.ext);
    assert_eq!(kept.len(), 2);
    assert_eq!((kept[1].start, kept[1].end), (14, 16));
    // No text: nothing is usable.
    let mut none = payload(None, vec![reference_value()]);
    none.ext.channel_refs = Some(ChannelRefs::new(vec![good]).unwrap());
    assert!(valid_text_refs("", &none.ext).is_empty());
}

/// #220: an ignorable field a newer build adds beside the references
/// survives a decode and re-encode, a critical one makes the payload
/// unknown, and the author's setter keeps it and caps each kind.
#[test]
fn reference_region_keeps_unknown_fields_and_caps_each_kind() {
    let mut value = with_refs("#a", vec![channel_ref(0, 2, 1)], vec![]);
    let mut raw = encode_canonical_body(&value).unwrap();
    // Append field 20 (ignorable; 8 to 18 are known)
    // after field 2: rebuild the region by hand.
    let region_at = encode_canonical_body(&payload(Some("#a"), vec![]))
        .unwrap()
        .len();
    let mut entries = raw[region_at + 1..].to_vec();
    entries.extend_from_slice(&[20, 1, 0xa5]);
    raw.truncate(region_at);
    raw.push(u8::try_from(entries.len()).unwrap());
    raw.extend_from_slice(&entries);
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&raw).unwrap();
    assert_eq!(decoded.ext.unknown.len(), 1);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), raw);

    let mut critical = raw.clone();
    let field = critical.len() - 3;
    critical[field] = 21;
    assert!(matches!(
        decode_canonical_body::<ChannelMessagePayload>(&critical),
        Err(hub_core::codec::CanonicalWireError::Unknown(_))
    ));

    value.ext = decoded.ext;
    let refs = (0..CHANNEL_MESSAGE_ROLE_REFS + 1)
        .map(|_| TextRef {
            start: 0,
            end: 2,
            target: TextRefTarget::Role(hub_core::ids::RoomOperationId::from_bytes([3; 32])),
        })
        .collect::<Vec<_>>();
    value.ext.set_text_refs(&refs);
    assert_eq!(
        value.ext.role_refs.as_ref().unwrap().as_slice().len(),
        CHANNEL_MESSAGE_ROLE_REFS
    );
    assert!(value.ext.channel_refs.is_none() && value.ext.member_refs.is_none());
    assert_eq!(value.ext.unknown.len(), 1);
}

/// Webxdc S5: a message starts a mini app when its region's app field names
/// one of its own attachments as the bundle; an unusable field leaves a plain
/// message (the field is ignorable), and it survives a round trip.
#[test]
fn a_message_names_its_mini_app_only_through_its_own_bundle_attachment() {
    let app = |content_id: ContentId| hub_core::webxdc::WebxdcAppMeta {
        instance: [4; 16],
        salt: [5; 32],
        content_id,
        manifest_name: hub_core::bounded::BoundedString::new("Checklist".to_owned()).unwrap(),
        icon_hash: None,
        bundle_hash: [6; 32],
    };
    let mut value = payload(None, vec![reference_value()]);
    assert!(value.app().is_none());
    value.ext.app = Some(app(reference_value().content_id));
    assert_eq!(value.app(), value.ext.app.as_ref());
    let decoded: ChannelMessagePayload =
        decode_canonical_body(&encode_canonical_body(&value).unwrap()).unwrap();
    assert_eq!(decoded, value);
    assert!(decoded.app().is_some());

    value.ext.app = Some(app(ContentId::from_bytes([77; 32])));
    assert!(value.app().is_none(), "the bundle must be one of its files");
    let mut zero_instance = app(reference_value().content_id);
    zero_instance.instance = [0; 16];
    value.ext.app = Some(zero_instance);
    assert!(value.app().is_none());
}

/// A channel app message names its mode (field 16) and carried state (field 18) beside its
/// app; each round-trips with exact field numbers.
#[test]
fn a_channel_app_message_names_its_mode_and_carry_fields() {
    use hub_core::webxdc_records::{AppCarryRef, AppMode};
    let bundle = reference_value();
    let mut state = reference_value();
    state.content_id = ContentId::from_bytes([9; 32]);
    let mut value = payload(None, vec![bundle.clone(), state.clone()]);
    value.ext.app = Some(hub_core::webxdc::WebxdcAppMeta {
        instance: [4; 16],
        salt: [5; 32],
        content_id: bundle.content_id,
        manifest_name: hub_core::bounded::BoundedString::new("Shop".to_owned()).unwrap(),
        icon_hash: None,
        bundle_hash: [6; 32],
    });
    assert_eq!(
        value.app_mode(),
        AppMode::SHARED,
        "absent is the shared mode"
    );
    value.ext.app_mode = Some(AppMode::from_code(7));
    value.ext.app_carry = Some(AppCarryRef {
        content_id: state.content_id,
        hash: [8; 32],
        size: state.plaintext_bytes,
    });
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded: ChannelMessagePayload = decode_canonical_body(&encoded).unwrap();
    assert_eq!(decoded, value);
    assert_eq!(decoded.app_mode(), AppMode::from_code(7));
    assert!(!decoded.app_mode().is_supported());
    assert!(decoded.app_carry().is_some());
    assert!(
        encoded.windows(3).any(|window| window == [16, 1, 7]),
        "field 16, one byte, mode 7"
    );

    let mut on_bundle = value.clone();
    on_bundle.ext.app_carry = Some(AppCarryRef {
        content_id: bundle.content_id,
        hash: [8; 32],
        size: bundle.plaintext_bytes,
    });
    assert!(
        on_bundle.app_carry().is_none(),
        "the carry is never the bundle"
    );
    let mut elsewhere = value.clone();
    elsewhere.ext.app_carry.as_mut().unwrap().content_id = ContentId::from_bytes([0x5e; 32]);
    assert!(
        elsewhere.app_carry().is_none(),
        "the carry is one of the message's files"
    );
}

/// What the body decoder accepts, read explicitly: whether a body with one probe value in
/// extension field `field` decodes, for each of the probe values (empty, `[0]`, `[1, 0]`,
/// `[1, 1]`).
fn ext_verdicts(field: u8) -> [bool; 4] {
    let base = base_body();
    [&[][..], &[0][..], &[1, 0][..], &[1, 1][..]].map(|value| {
        let mut bytes = base.clone();
        let entry_len = 2 + value.len();
        bytes.push(u8::try_from(entry_len).unwrap());
        bytes.push(field);
        bytes.push(u8::try_from(value.len()).unwrap());
        bytes.extend_from_slice(value);
        ChannelMessageBody::decode(&bytes).is_ok()
    })
}

fn base_body() -> Vec<u8> {
    ChannelMessageBody {
        payload: ChannelMessagePayload {
            version: WireVersion::new(),
            text: Some(ChannelMessageText::new("x".to_owned()).unwrap()),
            attachments: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: ChannelMessagePayloadExt::default(),
        },
        reply_to: None,
    }
    .encode()
    .unwrap()
}

/// The extension fields the body decoder reads at [`BODY_RULES_VERSION`], by id, with the
/// probe values (see [`ext_verdicts`]) each accepts. Every other even field is ignored (all
/// accepted); every other odd field is critical and refused.
const KNOWN_EXT_FIELDS: &[(u8, &str, [bool; 4])] = &[
    (2, "channel_refs", [false, true, false, false]),
    (4, "member_refs", [false, true, false, false]),
    (6, "role_refs", [false, true, false, false]),
    (8, "poll", [false; 4]),
    (10, "gif", [false; 4]),
    (12, "sticker", [false; 4]),
    (14, "app", [false; 4]),
    (16, "app_mode", [false, true, false, false]),
    (18, "app_carry", [false; 4]),
    (24, "thread", [false, true, false, false]),
    (26, "bot_command", [false; 4]),
    (28, "embeds", [false, true, false, false]),
    (30, "components", [false, true, false, false]),
    (32, "forwarded", [true, false, false, false]),
    (34, "link_preview", [false; 4]),
    (36, "video_posters", [false, true, false, false]),
];
/// The text bounds the decoder holds a body to: characters, text bytes, attachment
/// references, body bytes.
const BOUNDS: (usize, usize, usize, usize) = (4_000, 16_000, 8, 32_534);
/// The payload versions the decoder reads.
const PAYLOAD_VERSIONS: &[u8] = &[1];
/// The reply versions the decoder reads.
const REPLY_VERSIONS: &[u8] = &[1];

/// `BODY_RULES_VERSION` moves with the decoder: the test lists what a body may be at this
/// version -- payload and reply versions, every known extension field with what it accepts,
/// how unknown fields are read, and the text bounds -- and is updated only together with a
/// bumped version, so an updated app fetches again what an older one could not read. Until the
/// first release every version stays 1 and the list moves alone (here for the link preview's
/// extension field 34).
#[test]
fn body_rules_version_is_pinned_to_the_decoder() {
    assert_eq!(
        BODY_RULES_VERSION, 1,
        "the message body rules changed: bump BODY_RULES_VERSION and update this test"
    );
    assert_eq!(
        (
            hub_core::limits::MESSAGE_TEXT_CHARS,
            CHANNEL_MESSAGE_TEXT_BYTES,
            CHANNEL_MESSAGE_ATTACHMENT_REFS,
            CHANNEL_MESSAGE_BODY_BYTES,
        ),
        BOUNDS
    );
    let base = base_body();
    let payload_versions: Vec<u8> = (0..4_u8)
        .filter(|version| {
            let mut bytes = base.clone();
            bytes[0] = *version;
            ChannelMessageBody::decode(&bytes).is_ok()
        })
        .collect();
    assert_eq!(payload_versions, PAYLOAD_VERSIONS, "payload versions");
    let reply_versions: Vec<u8> = (0..4_u8)
        .filter(|version| {
            let mut bytes = base.clone();
            bytes.push(*version);
            bytes.extend([7; 32]);
            ChannelMessageBody::decode(&bytes).is_ok()
        })
        .collect();
    assert_eq!(reply_versions, REPLY_VERSIONS, "reply versions");
    let mut actual = Vec::new();
    for field in 1..=64_u8 {
        let verdicts = ext_verdicts(field);
        let expected = KNOWN_EXT_FIELDS
            .iter()
            .find(|(id, _, _)| *id == field)
            .map_or([field % 2 == 0; 4], |(_, _, verdicts)| *verdicts);
        actual.push((field, verdicts));
        assert_eq!(verdicts, expected, "extension field {field}: {actual:?}");
    }
    for chars in [CHANNEL_MESSAGE_TEXT_BYTES, CHANNEL_MESSAGE_TEXT_BYTES + 1] {
        let fits = ChannelMessageText::new("a".repeat(chars)).is_ok();
        assert_eq!(
            fits,
            chars == CHANNEL_MESSAGE_TEXT_BYTES,
            "text of {chars} bytes"
        );
    }
}

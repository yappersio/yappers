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
    vector_in(
        include_str!("../../../testdata/wire-v1/direct-message-vectors.txt"),
        name,
    )
}

fn pin_vector(name: &str) -> Vec<u8> {
    vector_in(
        include_str!("../../../testdata/wire-v1/dm-pin-vectors.txt"),
        name,
    )
}

fn vector_in(source: &str, name: &str) -> Vec<u8> {
    let hex = source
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

/// The id salt every vector carries (A1).
const SALT: [u8; 16] = [0x5a; 16];

fn message(target: Option<u8>, text: &str) -> DirectMessage {
    DirectMessage {
        version: WireVersion::new(),
        id_salt: SALT,
        reply_to: target.map(|target| DeliveryId::from_bytes([target; 16])),
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: Default::default(),
    }
}

/// The golden vectors: a plain DM, a reply, the largest DM 4,000 characters
/// make, and one carrying an ignorable field, which reads back and
/// re-encodes byte for byte.
#[test]
fn message_vectors_round_trip_at_the_character_and_byte_bounds() {
    let maximum = message(Some(6), &"\u{1f980}".repeat(4_000));
    let mut extension = message(None, "on my way");
    extension.ext = postcard::from_bytes(&[3, 2, 1, 0xa5]).unwrap();
    for (name, value) in [
        ("plain", message(None, "on my way")),
        ("reply", message(Some(5), "on my way")),
        ("maximum", maximum.clone()),
        ("extension", extension),
    ] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, vector(&format!("message.{name}")), "{name}");
        assert_eq!(
            decode_canonical_body::<DirectMessage>(&encoded).unwrap(),
            value
        );
    }
    assert!(encode_canonical_body(&maximum).unwrap().len() <= DIRECT_MESSAGE_BYTES);
    assert_eq!(
        DirectMessage::encode_text("on my way", None, SALT).unwrap(),
        vector("message.plain")
    );
    assert_eq!(
        DirectMessage::encode_text("on my way", Some(DeliveryId::from_bytes([5; 16])), SALT)
            .unwrap(),
        vector("message.reply")
    );
}

#[test]
fn message_rejects_a_zero_target_and_an_empty_text() {
    assert!(encode_canonical_body(&message(Some(0), "hello")).is_err());
    assert!(DirectMessage::encode_text("", None, SALT).is_err());
    assert!(
        DirectMessage::encode_text(&"d".repeat(DIRECT_MESSAGE_TEXT_BYTES + 1), None, SALT).is_err()
    );
    assert!(DirectMessageText::new("d".repeat(DIRECT_MESSAGE_TEXT_BYTES + 1)).is_err());
}

#[test]
fn a_received_text_over_the_author_limit_decodes() {
    let value = message(None, &"a".repeat(4_001));
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<DirectMessage>(&encoded).unwrap(),
        value
    );
}

#[test]
fn a_text_over_the_byte_bound_is_refused() {
    let byte_bound = DIRECT_MESSAGE_TEXT_BYTES;
    let encoded = encode_canonical_body(&message(None, &"a".repeat(byte_bound))).unwrap();
    // Version, the id salt, the `None` tag, then the string length.
    let mut over = encoded.clone();
    let mut length = Vec::new();
    let mut value = byte_bound + 1;
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            length.push(byte);
            break;
        }
        length.push(byte | 0x80);
    }
    over.splice(18..20, length);
    over.push(b'a');
    assert!(decode_canonical_body::<DirectMessage>(&over).is_err());
}

#[test]
fn message_rejects_unknown_version_critical_fields_and_noncanonical_or_truncated_encodings() {
    let raw = vector("message.reply");
    let mut bad = raw.clone();
    bad[0] = 2;
    assert!(decode_canonical_body::<DirectMessage>(&bad).is_err());

    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<DirectMessage>(&bad).is_err());

    let mut bad = raw.clone();
    bad[18..34].fill(0);
    assert!(decode_canonical_body::<DirectMessage>(&bad).is_err());

    // An `Option` tag other than 0 or 1 is no DM.
    let mut bad = raw.clone();
    bad[17] = 2;
    assert!(decode_canonical_body::<DirectMessage>(&bad).is_err());

    for end in 0..raw.len() {
        assert!(decode_canonical_body::<DirectMessage>(&raw[..end]).is_err());
    }

    // A critical (odd) field this build does not know makes the DM unknown.
    let mut critical = vector("message.extension");
    let field = critical.len() - 3;
    critical[field] = 3;
    assert!(matches!(
        decode_canonical_body::<DirectMessage>(&critical),
        Err(hub_core::codec::CanonicalWireError::Unknown(_))
    ));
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
        ext: Default::default(),
    }
}

/// A region of exactly `encoded_len` bytes, its length prefix included,
/// holding one field `field` this build does not know.
fn region_bytes(encoded_len: usize, field: u8) -> Vec<u8> {
    let entries = encoded_len - 2;
    let value = entries - 1 - 2;
    assert!((128..1 << 14).contains(&entries) && (128..1 << 14).contains(&value));
    let mut raw = vec![(entries as u8) | 0x80, (entries >> 7) as u8, field];
    raw.extend_from_slice(&[(value as u8) | 0x80, (value >> 7) as u8]);
    raw.resize(raw.len() + value, 0x5a);
    raw
}

fn region(encoded_len: usize, field: u8) -> hub_core::codec::OpaqueExtensions {
    postcard::from_bytes(&region_bytes(encoded_len, field)).unwrap()
}

fn attachments(
    reply_to: Option<u8>,
    text: &str,
    files: Vec<DirectMessageAttachment>,
) -> DirectMessageAttachments {
    DirectMessageAttachments {
        version: WireVersion::new(),
        id_salt: SALT,
        reply_to: reply_to.map(|target| DeliveryId::from_bytes([target; 16])),
        text: DirectMessageAttachmentsText::new(text.to_owned()).unwrap(),
        attachments: BoundedVec::new(files).unwrap(),
        ext: Default::default(),
    }
}

/// Test round 1, T29h: a DM with files round-trips, with or without a caption
/// or a reply, and the largest one -- 4,000 four-byte characters, a reply
/// and eight files at their worst case -- stays within its stated bound, which
/// still archives as one DM. Each file carries a full extension region. The
/// text's byte bound sits above what 4,000 characters can fill, so the bound
/// itself is never reached.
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
        ext: region(DIRECT_MESSAGE_ATTACHMENT_EXTENSION_BYTES, 100),
        ..attachment(marker)
    };
    let maximum = attachments(
        Some(9),
        &"\u{1f980}".repeat(hub_core::limits::MESSAGE_TEXT_CHARS),
        (1..=u8::try_from(DIRECT_MESSAGE_ATTACHMENTS).unwrap())
            .map(largest)
            .collect(),
    );
    let encoded = encode_canonical_body(&maximum).unwrap();
    assert_eq!(
        encoded.len(),
        DIRECT_MESSAGE_ATTACHMENTS_BYTES
            - (DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES - 4 * hub_core::limits::MESSAGE_TEXT_CHARS)
            - 1,
        "16,000 bytes of text, whose length is a two-byte varint"
    );
    assert!(encoded.len() <= DIRECT_MESSAGE_BODY_BYTES);
    assert_eq!(
        decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap(),
        maximum
    );
    assert!(
        DirectMessageAttachmentsText::new("t".repeat(DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES + 1))
            .is_err()
    );
}

/// A file's own extension region: an ignorable field survives a round trip,
/// a region over its cap is refused, and a critical field this build does
/// not know makes the whole DM unknown.
#[test]
fn attachment_regions_keep_ignorable_fields_and_refuse_critical_or_oversized_ones() {
    let mut kept = attachment(1);
    kept.ext = postcard::from_bytes(&[3, 2, 1, 0xa5]).unwrap();
    let value = attachments(None, "look", vec![kept, attachment(2)]);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap(),
        value
    );

    let mut over = attachments(None, "", vec![attachment(1)]);
    over.ext = postcard::from_bytes(&region_bytes(
        hub_core::limits::FRAME_EXTENSION_BYTES + 1,
        100,
    ))
    .unwrap();
    assert!(encode_canonical_body(&over).is_err());

    let mut critical = attachments(None, "", vec![attachment(1)]);
    critical.ext = postcard::from_bytes(&[3, 3, 1, 0xa5]).unwrap();
    let raw = postcard::to_allocvec(&critical).unwrap();
    assert!(matches!(
        decode_canonical_body::<DirectMessageAttachments>(&raw),
        Err(hub_core::codec::CanonicalWireError::Unknown(_))
    ));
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

fn edit(target: u8, text: &str) -> DirectMessageEdit {
    DirectMessageEdit {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([target; 16]),
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: Default::default(),
    }
}

fn delete(target: u8) -> DirectMessageDelete {
    DirectMessageDelete {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([target; 16]),
        ext: Default::default(),
    }
}

/// P-MULTI-DEVICE-DM, MD1: an edit and a delete match their golden bytes,
/// round-trip, and the largest edit encodes to exactly its stated bound.
#[test]
fn edit_and_delete_match_golden_bytes_and_round_trip() {
    assert_eq!(
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        "application/vnd.hub.direct-message-edit.v1"
    );
    assert_eq!(
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        "application/vnd.hub.direct-message-delete.v1"
    );

    let golden_edit = format!("01{}056669786564", "05".repeat(16));
    let encoded = encode_canonical_body(&edit(5, "fixed")).unwrap();
    assert_eq!(hex(&encoded), golden_edit);
    assert_eq!(
        decode_canonical_body::<DirectMessageEdit>(&encoded).unwrap(),
        edit(5, "fixed")
    );

    let maximum = edit(6, &"\u{1f980}".repeat(4_000));
    let encoded = encode_canonical_body(&maximum).unwrap();
    assert!(encoded.len() <= DIRECT_MESSAGE_EDIT_BYTES);
    assert_eq!(
        decode_canonical_body::<DirectMessageEdit>(&encoded).unwrap(),
        maximum
    );

    let encoded = encode_canonical_body(&delete(5)).unwrap();
    assert_eq!(hex(&encoded), format!("01{}", "05".repeat(16)));
    assert_eq!(encoded.len(), DIRECT_MESSAGE_DELETE_BYTES);
    assert_eq!(
        decode_canonical_body::<DirectMessageDelete>(&encoded).unwrap(),
        delete(5)
    );
    let set = |emojis: &[&str]| {
        hub_core::direct_message::DirectMessageReactionSet::new(
            emojis
                .iter()
                .map(|emoji| {
                    hub_core::channel_reaction::ChannelReactionEmoji::new((*emoji).to_owned())
                        .unwrap()
                })
                .collect(),
        )
        .unwrap()
    };
    let reaction = DirectMessageReaction {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([5; 16]),
        emojis: set(&["👍"]),
        revision: 1,
        ext: Default::default(),
    };
    assert_eq!(
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        "application/vnd.hub.direct-message-reaction.v1"
    );
    let encoded = encode_canonical_body(&reaction).unwrap();
    assert_eq!(
        hex(&encoded),
        format!("01{}0104f09f918d01", "05".repeat(16))
    );
    assert_eq!(
        decode_canonical_body::<DirectMessageReaction>(&encoded).unwrap(),
        reaction
    );
    // D1-01: a withdrawal is the whole set without the emoji.
    let mut withdrawn = reaction.clone();
    withdrawn.emojis = set(&[]);
    withdrawn.revision = 2;
    assert_eq!(
        hex(&encode_canonical_body(&withdrawn).unwrap()),
        format!("01{}0002", "05".repeat(16))
    );
    let mut even = encoded.clone();
    even.extend([3, 2, 1, 0xaa]);
    let preserved = decode_canonical_body::<DirectMessageReaction>(&even).unwrap();
    assert_eq!(encode_canonical_body(&preserved).unwrap(), even);
    let mut critical = encoded;
    critical.extend([2, 3, 0]);
    assert!(matches!(
        decode_canonical_body::<DirectMessageReaction>(&critical),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::CriticalField(3)
        ))
    ));
    let mut zero = reaction.clone();
    zero.target = DeliveryId::from_bytes([0; 16]);
    assert!(encode_canonical_body(&zero).is_err());
    let mut unrevised = reaction.clone();
    unrevised.revision = 0;
    assert!(encode_canonical_body(&unrevised).is_err());
    for emoji in ["", " ", "👍👍", "\n"] {
        let mut invalid = reaction.clone();
        invalid.emojis = set(&[emoji]);
        assert!(encode_canonical_body(&invalid).is_err());
    }
    for unordered in [&["b", "a"][..], &["a", "a"][..]] {
        let mut invalid = reaction.clone();
        invalid.emojis = set(unordered);
        assert!(encode_canonical_body(&invalid).is_err(), "{unordered:?}");
    }
    assert!(hub_core::channel_reaction::ChannelReactionEmoji::new("x".repeat(65)).is_err());
    let widest: Vec<String> = (b'a'..)
        .take(hub_core::direct_message::MAX_DM_REACTION_EMOJI)
        .map(|first| format!("{}{}", first as char, "\u{20dd}".repeat(21)))
        .collect();
    assert!(widest.iter().all(|emoji| emoji.len() == 64));
    let mut maximum = reaction;
    maximum.emojis = set(&widest.iter().map(String::as_str).collect::<Vec<_>>());
    // REL-9: a revision past the bound is refused; the widest record at the bound fits.
    maximum.revision = u64::MAX;
    assert!(encode_canonical_body(&maximum).is_err());
    maximum.revision = hub_core::direct_message::MAX_REACTION_REVISION;
    assert!(encode_canonical_body(&maximum).unwrap().len() <= DIRECT_MESSAGE_REACTION_BYTES);
}

/// #142: a pin record names its target and carries the pin flag, pinned or
/// unpinned, with an ignorable extension region.
#[test]
fn a_direct_message_pin_round_trips_and_names_its_target() {
    assert_eq!(
        DIRECT_MESSAGE_PIN_CONTENT_TYPE,
        "application/vnd.hub.direct-message-pin.v1"
    );
    for pinned in [true, false] {
        let pin = DirectMessagePin {
            version: WireVersion::new(),
            target: DeliveryId::from_bytes([5; 16]),
            pinned,
            ext: Default::default(),
        };
        let encoded = encode_canonical_body(&pin).unwrap();
        assert_eq!(encoded.len(), DIRECT_MESSAGE_PIN_BYTES);
        assert_eq!(
            encoded,
            pin_vector(if pinned { "pin.pinned" } else { "pin.unpinned" })
        );
        assert_eq!(
            decode_canonical_body::<DirectMessagePin>(&encoded).unwrap(),
            pin
        );
        let mut even = encoded;
        even.extend([3, 2, 1, 0xaa]);
        let preserved = decode_canonical_body::<DirectMessagePin>(&even).unwrap();
        assert_eq!(encode_canonical_body(&preserved).unwrap(), even);
    }
    let mut critical = encode_canonical_body(&DirectMessagePin {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([5; 16]),
        pinned: true,
        ext: Default::default(),
    })
    .unwrap();
    critical.extend([2, 3, 0]);
    assert!(matches!(
        decode_canonical_body::<DirectMessagePin>(&critical),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::CriticalField(3)
        ))
    ));
}

/// #142: a pin of no delivery is invalid on encode and decode.
#[test]
fn a_direct_message_pin_with_a_zero_target_is_invalid() {
    let pin = DirectMessagePin {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([0; 16]),
        pinned: true,
        ext: Default::default(),
    };
    assert_eq!(
        pin.validate_shape(),
        Err(DirectMessagePinError::InvalidTarget)
    );
    assert!(encode_canonical_body(&pin).is_err());
    let bytes = postcard::to_allocvec(&pin).unwrap();
    assert!(decode_canonical_body::<DirectMessagePin>(&bytes).is_err());
}

#[test]
fn edit_rejects_a_zero_target_and_an_empty_blank_or_over_long_text() {
    assert!(encode_canonical_body(&edit(0, "fixed")).is_err());
    assert!(encode_canonical_body(&edit(5, "")).is_err());
    assert!(encode_canonical_body(&edit(5, " \n\t")).is_err());
    assert!(DirectMessageText::new("e".repeat(DIRECT_MESSAGE_TEXT_BYTES + 1)).is_err());
    let over = postcard::to_allocvec(&(
        WireVersion::new(),
        DeliveryId::from_bytes([5; 16]),
        "e".repeat(DIRECT_MESSAGE_TEXT_BYTES + 1),
    ))
    .unwrap();
    assert!(decode_canonical_body::<DirectMessageEdit>(&over).is_err());
    let blank = postcard::to_allocvec(&(WireVersion::new(), DeliveryId::from_bytes([5; 16]), "  "))
        .unwrap();
    assert!(decode_canonical_body::<DirectMessageEdit>(&blank).is_err());

    assert!(encode_canonical_body(&delete(0)).is_err());
}

#[test]
fn edit_and_delete_reject_unknown_version_and_trailing_or_truncated_bytes() {
    let encodings = [
        encode_canonical_body(&edit(5, "fixed")).unwrap(),
        encode_canonical_body(&delete(5)).unwrap(),
        encode_canonical_body(&DirectMessageReaction {
            version: WireVersion::new(),
            target: DeliveryId::from_bytes([5; 16]),
            emojis: hub_core::direct_message::DirectMessageReactionSet::new(vec![
                hub_core::channel_reaction::ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
            ])
            .unwrap(),
            revision: 1,
            ext: Default::default(),
        })
        .unwrap(),
    ];
    let decoders: [fn(&[u8]) -> bool; 3] = [
        |bytes| decode_canonical_body::<DirectMessageEdit>(bytes).is_ok(),
        |bytes| decode_canonical_body::<DirectMessageDelete>(bytes).is_ok(),
        |bytes| decode_canonical_body::<DirectMessageReaction>(bytes).is_ok(),
    ];
    for (raw, decodes) in encodings.iter().zip(decoders) {
        assert!(decodes(raw));
        let mut bad = raw.clone();
        bad[0] = 2;
        assert!(!decodes(&bad));
        let mut bad = raw.clone();
        bad.push(0);
        assert!(!decodes(&bad));
        for end in 0..raw.len() {
            assert!(!decodes(&raw[..end]));
        }
    }
}

fn poll_question(text: &str) -> PollQuestion {
    PollQuestion::new(text.to_owned()).unwrap()
}

fn poll_option(text: &str) -> PollOption {
    PollOption::new(text.to_owned()).unwrap()
}

fn poll(options: Vec<&str>) -> DirectMessagePoll {
    DirectMessagePoll {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([5; 16]),
        question: poll_question("Lunch?"),
        options: PollOptions::new(options.into_iter().map(poll_option).collect()).unwrap(),
        multiple: false,
        show_voters: true,
        ends_at_ms: None,
        ext: Default::default(),
    }
}

/// Polls: the marker's field 8 is even, so a decoder that does not know polls
/// reads the fallback text and keeps the marker as an ignorable field.
#[test]
fn a_poll_marker_keeps_the_fallback_readable_to_an_older_decoder() {
    let text = poll_fallback_text("Lunch?");
    let value = DirectMessage {
        version: WireVersion::new(),
        id_salt: SALT,
        reply_to: None,
        text: DirectMessageText::new(text.clone()).unwrap(),
        ext: DirectMessageExt {
            poll: Some(PollMarker {
                version: WireVersion::new(),
            }),
            ..Default::default()
        },
    };
    let encoded = encode_canonical_body(&value).unwrap();
    let mut expected = vec![1];
    expected.extend(SALT);
    expected.extend([0, u8::try_from(text.len()).unwrap()]);
    expected.extend(text.as_bytes());
    expected.extend([3, 8, 1, 1]);
    assert_eq!(encoded, expected);
    assert_eq!(
        decode_canonical_body::<DirectMessage>(&encoded).unwrap(),
        value
    );

    // The shape an older build reads: field 8 is an unknown even field.
    #[derive(serde::Deserialize)]
    struct OldDirectMessage {
        version: WireVersion,
        id_salt: [u8; 16],
        reply_to: Option<DeliveryId>,
        text: String,
        ext: hub_core::codec::OpaqueExtensions,
    }
    let old: OldDirectMessage = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.version.code(), WireVersion::new().code());
    assert_eq!(old.id_salt, SALT);
    assert_eq!(old.reply_to, None);
    assert_eq!(old.text, text);
    assert_eq!(
        old.ext
            .unknown
            .iter()
            .map(|(field, _)| field)
            .collect::<Vec<_>>(),
        vec![8]
    );

    let mut critical = encoded;
    let field = critical.len() - 3;
    critical[field] = 9;
    assert!(matches!(
        decode_canonical_body::<DirectMessage>(&critical),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::CriticalField(9)
        ))
    ));
}

/// Polls: a definition round-trips, its core and full ceilings are exact, and
/// the question, option count and option bounds are enforced.
#[test]
fn a_poll_definition_hits_its_exact_bound_and_refuses_out_of_bounds_shapes() {
    assert_eq!(
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        "application/vnd.hub.direct-message-poll.v1"
    );
    let value = poll(vec!["Pizza", "Sushi"]);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<DirectMessagePoll>(&encoded).unwrap(),
        value
    );

    let maximum = DirectMessagePoll {
        question: poll_question(&"🦀".repeat(300)),
        options: PollOptions::new(
            (1..=10_u32)
                .map(|index| {
                    poll_option(
                        &char::from_u32(0x1f400 + index)
                            .unwrap()
                            .to_string()
                            .repeat(80),
                    )
                })
                .collect(),
        )
        .unwrap(),
        ends_at_ms: Some(u64::MAX),
        ..poll(Vec::new())
    };
    let encoded = encode_canonical_body(&maximum).unwrap();
    assert_eq!(encoded.len(), DIRECT_MESSAGE_POLL_CORE_BYTES);
    let mut with_region = maximum.clone();
    with_region.ext = postcard::from_bytes(
        &postcard::to_allocvec(&region(
            DIRECT_MESSAGE_POLL_BYTES - DIRECT_MESSAGE_POLL_CORE_BYTES,
            100,
        ))
        .unwrap(),
    )
    .unwrap();
    let encoded = encode_canonical_body(&with_region).unwrap();
    assert_eq!(encoded.len(), DIRECT_MESSAGE_POLL_BYTES);
    assert_eq!(
        decode_canonical_body::<DirectMessagePoll>(&encoded).unwrap(),
        with_region
    );

    assert!(
        encode_canonical_body(&DirectMessagePoll {
            question: poll_question(&"q".repeat(301)),
            ..poll(vec!["a", "b"])
        })
        .is_err()
    );
    assert!(
        encode_canonical_body(&DirectMessagePoll {
            options: PollOptions::new(vec![poll_option(&"o".repeat(81)); 2]).unwrap(),
            ..poll(Vec::new())
        })
        .is_err()
    );
    assert!(PollOptions::new((0..11).map(|_| poll_option("option")).collect()).is_err());
    assert!(
        encode_canonical_body(&poll(vec![
            "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"
        ]))
        .is_ok()
    );
    assert!(encode_canonical_body(&poll(vec!["same", "same"])).is_err());
    assert!(encode_canonical_body(&poll(vec!["only"])).is_err());
    assert!(encode_canonical_body(&poll(vec!["", "two"])).is_err());
    assert!(
        encode_canonical_body(&DirectMessagePoll {
            target: DeliveryId::from_bytes([0; 16]),
            ..poll(vec!["a", "b"])
        })
        .is_err()
    );
    assert!(
        encode_canonical_body(&DirectMessagePoll {
            ends_at_ms: Some(0),
            ..poll(vec!["a", "b"])
        })
        .is_err()
    );
    assert!(PollQuestion::new("q".repeat(1_201)).is_err());
    assert!(PollOption::new("o".repeat(321)).is_err());
    assert_eq!(
        poll_question_from_fallback(&poll_fallback_text("Lunch?")),
        Some("Lunch?")
    );
    assert_eq!(poll_question_from_fallback("Poll: x"), None);
}

/// Polls: a vote is a 19-byte core, empty means withdrawal, and a bit past
/// the ten options is refused.
#[test]
fn a_poll_vote_names_its_target_and_only_the_ten_option_bits() {
    assert_eq!(
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        "application/vnd.hub.direct-message-poll-vote.v1"
    );
    let vote = |choices| DirectMessagePollVote {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([5; 16]),
        choices,
        ext: Default::default(),
    };
    for choices in [0, 1, 1 << 9] {
        let value = vote(choices);
        let encoded = encode_canonical_body(&value).unwrap();
        assert!(encoded.len() <= DIRECT_MESSAGE_POLL_VOTE_CORE_BYTES);
        assert_eq!(
            decode_canonical_body::<DirectMessagePollVote>(&encoded).unwrap(),
            value
        );
    }
    assert_eq!(
        encode_canonical_body(&vote((1 << 10) - 1)).unwrap().len(),
        DIRECT_MESSAGE_POLL_VOTE_CORE_BYTES
    );
    assert_eq!(
        vote(1 << 10).validate_shape(),
        Err(DirectMessagePollVoteError::InvalidChoices)
    );
    assert!(encode_canonical_body(&vote(1 << 10)).is_err());
    assert!(
        encode_canonical_body(&DirectMessagePollVote {
            target: DeliveryId::from_bytes([0; 16]),
            ..vote(1)
        })
        .is_err()
    );
}

/// Polls: an end names the poll message it closes in a 17-byte core.
#[test]
fn a_poll_end_names_its_target() {
    assert_eq!(
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        "application/vnd.hub.direct-message-poll-end.v1"
    );
    let value = DirectMessagePollEnd {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([5; 16]),
        ext: Default::default(),
    };
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(encoded.len(), DIRECT_MESSAGE_POLL_END_CORE_BYTES);
    assert_eq!(
        decode_canonical_body::<DirectMessagePollEnd>(&encoded).unwrap(),
        value
    );
    assert!(
        encode_canonical_body(&DirectMessagePollEnd {
            target: DeliveryId::from_bytes([0; 16]),
            ..value
        })
        .is_err()
    );
}

fn gif() -> hub_core::giphy::GiphyGif {
    hub_core::giphy::GiphyGif {
        id: hub_core::giphy::GiphyGifId::parse("abc123").unwrap(),
        title: hub_core::giphy::GiphyTitle::sanitized("A waving crab"),
        animated_url: hub_core::giphy::GiphyMediaUrl::parse(
            "https://media.giphy.com/media/abc123/giphy.gif",
        )
        .unwrap(),
        still_url: hub_core::giphy::GiphyMediaUrl::parse(
            "https://media.giphy.com/media/abc123/giphy_s.gif",
        )
        .unwrap(),
        width: 480,
        height: 270,
    }
}

fn gif_message(target: Option<u8>) -> DirectMessageGif {
    DirectMessageGif {
        version: WireVersion::new(),
        id_salt: SALT,
        reply_to: target.map(|target| DeliveryId::from_bytes([target; 16])),
        gif: gif(),
        ext: Default::default(),
    }
}

/// A DM GIF keeps the dotted content type, matches its golden bytes, and the
/// largest body stays inside the DM body bound.
#[test]
fn gif_matches_golden_bytes_and_round_trips() {
    assert_eq!(
        DIRECT_MESSAGE_GIF_CONTENT_TYPE,
        "application/vnd.hub.direct-message.gif.v1"
    );
    for (name, value) in [
        ("gif.plain", gif_message(None)),
        ("gif.reply", gif_message(Some(5))),
    ] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, vector(name), "{name}");
        assert_eq!(
            decode_canonical_body::<DirectMessageGif>(&encoded).unwrap(),
            value
        );
    }
    let maximum = gif_message(Some(9));
    assert!(encode_canonical_body(&maximum).unwrap().len() <= DIRECT_MESSAGE_GIF_BYTES);
}

#[test]
fn gif_rejects_a_zero_reply_target() {
    assert_eq!(
        gif_message(Some(0)).validate_shape(),
        Err(DirectMessageError::InvalidTarget)
    );
    assert!(encode_canonical_body(&gif_message(Some(0))).is_err());
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_direct_message_gif_vectors() {
    for (name, value) in [
        ("gif.plain", gif_message(None)),
        ("gif.reply", gif_message(Some(5))),
    ] {
        println!("{name}={}", hex(&encode_canonical_body(&value).unwrap()));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A1: a message-creating DM's delivery id commits to its author and the body's salt, so
/// the same salt under the other side's account names another delivery.
#[test]
fn a_message_delivery_id_is_bound_to_its_author_and_salt() {
    use hub_core::ids::AccountId;
    let author = AccountId::from_bytes([1; 32]);
    let other = AccountId::from_bytes([2; 32]);
    let id = dm_delivery_id(author, &SALT);
    assert_eq!(id, dm_delivery_id(author, &SALT));
    assert_ne!(id, dm_delivery_id(other, &SALT));
    assert_ne!(id, dm_delivery_id(author, &[0x5b; 16]));
    let text = DirectMessage::encode_text("on my way", None, SALT).unwrap();
    assert_eq!(
        bound_delivery_id(DIRECT_MESSAGE_CONTENT_TYPE, author, &text).unwrap(),
        Some(id)
    );
    let gif = encode_canonical_body(&gif_message(None)).unwrap();
    assert_eq!(
        bound_delivery_id(DIRECT_MESSAGE_GIF_CONTENT_TYPE, other, &gif).unwrap(),
        Some(dm_delivery_id(other, &SALT))
    );
    assert_eq!(
        bound_delivery_id(DIRECT_MESSAGE_DELETE_CONTENT_TYPE, author, &text).unwrap(),
        None
    );
}

/// The golden vector of field 38, the signed AI-sent mark (`AiSentMark`): the bot's account id
/// 0x04..04 and its name "Claude" in a DM's extension region, re-encoded byte for byte.
#[test]
fn an_ai_sent_dm_matches_its_golden_vector() {
    use hub_core::direct_message::{AiSentBotName, AiSentMark};
    let mut marked = message(None, "on my way");
    marked.ext.ai_sent = Some(AiSentMark {
        bot: hub_core::ids::AccountId::from_bytes([4; 32]),
        bot_name: AiSentBotName::new("Claude".to_owned()).unwrap(),
    });
    let encoded = encode_canonical_body(&marked).unwrap();
    assert_eq!(encoded, vector("message.ai_sent"));
    assert_eq!(
        decode_canonical_body::<DirectMessage>(&encoded).unwrap(),
        marked
    );
}

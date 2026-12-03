//! The forwarded label (even field 32 of a channel message's and a DM's extension region): it
//! round-trips, and a reader that does not know it -- an older build -- decodes the message,
//! keeps the field verbatim as an unknown ignorable one and shows the message without the label.

use hub_core::{
    channel_message_payload::{
        ChannelMessageAttachmentRefs, ChannelMessagePayload, ChannelMessageText,
    },
    codec::{ExtensionRegion, OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    direct_message::{
        DirectMessage, DirectMessageAttachmentsExt, DirectMessageExt, DirectMessageText,
    },
    wire::WireVersion,
};

const FORWARDED_FIELD: u16 = 32;

fn forwarded_payload() -> ChannelMessagePayload {
    let mut payload = ChannelMessagePayload {
        version: WireVersion::new(),
        text: Some(ChannelMessageText::new("look at this".to_owned()).unwrap()),
        attachments: ChannelMessageAttachmentRefs::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    payload.ext.forwarded = Some(());
    payload
}

fn forwarded_dm() -> DirectMessage {
    DirectMessage {
        version: WireVersion::new(),
        id_salt: [7; 16],
        reply_to: None,
        text: DirectMessageText::new("look at this".to_owned()).unwrap(),
        ext: DirectMessageExt {
            forwarded: Some(()),
            ..Default::default()
        },
    }
}

/// The unknown fields an older reader keeps of a region, by number.
fn unknown_fields(region: &OpaqueExtensions) -> Vec<u16> {
    region.unknown.iter().map(|(field, _)| field).collect()
}

#[test]
fn a_forwarded_channel_message_round_trips_and_an_unforwarded_one_carries_no_field() {
    let value = forwarded_payload();
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap();
    assert_eq!(decoded.ext.forwarded, Some(()));
    assert_eq!(decoded, value);

    let mut plain = value.clone();
    plain.ext.forwarded = None;
    let plain_encoded = encode_canonical_body(&plain).unwrap();
    assert_eq!(
        decode_canonical_body::<ChannelMessagePayload>(&plain_encoded)
            .unwrap()
            .ext
            .forwarded,
        None
    );
    assert!(plain_encoded.len() < encoded.len());
}

#[test]
fn a_reader_without_the_forwarded_field_shows_the_channel_message_as_typed() {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldPayload {
        version: WireVersion,
        text: Option<ChannelMessageText>,
        attachments: ChannelMessageAttachmentRefs,
        ext: OpaqueExtensions,
    }
    let encoded = encode_canonical_body(&forwarded_payload()).unwrap();
    let old: OldPayload = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.text.unwrap().as_str(), "look at this");
    assert_eq!(unknown_fields(&old.ext), vec![FORWARDED_FIELD]);
    assert_eq!(
        old.ext.unknown_critical(),
        None,
        "an older reader may ignore the label"
    );
}

#[test]
fn a_forwarded_dm_round_trips_and_an_older_reader_ignores_the_label() {
    let value = forwarded_dm();
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<DirectMessage>(&encoded).unwrap();
    assert_eq!(decoded.ext.forwarded, Some(()));
    assert!(decoded.validate_shape().is_ok());

    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldDirectMessage {
        version: WireVersion,
        id_salt: [u8; 16],
        reply_to: Option<hub_core::ids::DeliveryId>,
        text: DirectMessageText,
        ext: OpaqueExtensions,
    }
    let old: OldDirectMessage = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.text.as_str(), "look at this");
    assert_eq!(unknown_fields(&old.ext), vec![FORWARDED_FIELD]);
    assert_eq!(old.ext.unknown_critical(), None);
}

#[test]
fn a_forwarded_dm_with_files_keeps_the_label_in_its_own_region() {
    let region = DirectMessageAttachmentsExt {
        forwarded: Some(()),
        ..Default::default()
    };
    let encoded = postcard::to_allocvec(&region).unwrap();
    let decoded: DirectMessageAttachmentsExt = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(decoded.forwarded, Some(()));
    assert!(decoded.unknown.is_empty());

    let old: OpaqueExtensions = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(unknown_fields(&old), vec![FORWARDED_FIELD]);
    assert_eq!(old.unknown_critical(), None);
    // Kept byte for byte: an older build that re-encodes the region keeps the label.
    assert_eq!(postcard::to_allocvec(&old).unwrap(), encoded);
}

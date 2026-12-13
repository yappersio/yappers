//! The AI-sent mark (even field 38 of a text DM's extension region): it round-trips inside the
//! signed body, and a reader that does not know it -- an older build -- decodes the DM, keeps
//! the field verbatim as an unknown ignorable one and shows the text alone.

use hub_core::{
    codec::{ExtensionRegion, OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    direct_message::{
        AI_SENT_BOT_NAME_BYTES, AiSentBotName, AiSentMark, DIRECT_MESSAGE_AI_SENT_FIELD,
        DirectMessage, DirectMessageExt, DirectMessageText,
    },
    ids::AccountId,
    wire::WireVersion,
};

fn marked_dm(name: &str) -> DirectMessage {
    DirectMessage {
        version: WireVersion::new(),
        id_salt: [9; 16],
        reply_to: None,
        text: DirectMessageText::new("on my way".to_owned()).unwrap(),
        ext: DirectMessageExt {
            ai_sent: Some(AiSentMark {
                bot: AccountId::from_bytes([4; 32]),
                bot_name: AiSentBotName::new(name.to_owned()).unwrap(),
            }),
            ..Default::default()
        },
    }
}

#[test]
fn a_marked_dm_round_trips_with_the_bot_and_its_name() {
    let value = marked_dm("Claude");
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<DirectMessage>(&encoded).unwrap();
    let mark = decoded.ext.ai_sent.as_ref().unwrap();
    assert_eq!(mark.bot, AccountId::from_bytes([4; 32]));
    assert_eq!(mark.bot_name.as_str(), "Claude");
    assert_eq!(decoded, value);
    assert!(decoded.validate_shape().is_ok());

    let mut plain = value.clone();
    plain.ext.ai_sent = None;
    let plain_encoded = encode_canonical_body(&plain).unwrap();
    assert!(
        decode_canonical_body::<DirectMessage>(&plain_encoded)
            .unwrap()
            .ext
            .ai_sent
            .is_none()
    );
}

#[test]
fn the_longest_bot_name_fits_and_a_longer_one_is_refused() {
    let longest = "x".repeat(AI_SENT_BOT_NAME_BYTES);
    let encoded = encode_canonical_body(&marked_dm(&longest)).unwrap();
    assert!(decode_canonical_body::<DirectMessage>(&encoded).is_ok());
    assert!(AiSentBotName::new("x".repeat(AI_SENT_BOT_NAME_BYTES + 1)).is_err());
}

#[test]
fn an_older_reader_shows_the_text_and_keeps_the_mark_as_an_ignorable_field() {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldDirectMessage {
        version: WireVersion,
        id_salt: [u8; 16],
        reply_to: Option<hub_core::ids::DeliveryId>,
        text: DirectMessageText,
        ext: OpaqueExtensions,
    }
    let encoded = encode_canonical_body(&marked_dm("Claude")).unwrap();
    let old: OldDirectMessage = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.text.as_str(), "on my way");
    let fields: Vec<u16> = old.ext.unknown.iter().map(|(field, _)| field).collect();
    assert_eq!(fields, vec![DIRECT_MESSAGE_AI_SENT_FIELD]);
    assert_eq!(old.ext.unknown_critical(), None);
}

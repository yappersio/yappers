//! Forwarding a DM: a draft labelled forwarded carries the even field 32 and keeps its id salt
//! (so its delivery id), and only a DM with text or with files takes the label.

use hub_app::{DirectMessageDraft, MessageHistoryError};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    direct_message::{
        DIRECT_MESSAGE_CONTENT_TYPE, DIRECT_MESSAGE_GIF_CONTENT_TYPE, DirectMessage,
        DirectMessageExt, DirectMessageText, PollMarker,
    },
    wire::{ContentType, WireVersion},
};

fn text_draft(ext: DirectMessageExt) -> DirectMessageDraft {
    DirectMessageDraft {
        content_type: ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        payload: encode_canonical_body(&DirectMessage {
            version: WireVersion::new(),
            id_salt: [9; 16],
            reply_to: None,
            text: DirectMessageText::new("look at this".to_owned()).unwrap(),
            ext,
        })
        .unwrap(),
    }
}

#[test]
fn a_forwarded_dm_draft_carries_the_label_and_keeps_its_delivery_salt() {
    let plain = text_draft(DirectMessageExt::default());
    let forwarded = plain.clone().into_forwarded().unwrap();
    assert_eq!(forwarded.content_type, plain.content_type);
    let body = decode_canonical_body::<DirectMessage>(&forwarded.payload).unwrap();
    assert_eq!(body.ext.forwarded, Some(()));
    assert_eq!(body.id_salt, [9; 16]);
    assert_eq!(body.text.as_str(), "look at this");
    assert_eq!(
        decode_canonical_body::<DirectMessage>(&plain.payload)
            .unwrap()
            .ext
            .forwarded,
        None
    );
}

#[test]
fn a_poll_fallback_or_another_content_type_is_not_forwardable() {
    let poll = text_draft(DirectMessageExt {
        poll: Some(PollMarker {
            version: WireVersion::new(),
        }),
        ..Default::default()
    });
    assert!(matches!(
        poll.into_forwarded(),
        Err(MessageHistoryError::NotForwardable)
    ));
    let gif = DirectMessageDraft {
        content_type: ContentType::new(DIRECT_MESSAGE_GIF_CONTENT_TYPE.to_owned()).unwrap(),
        payload: Vec::new(),
    };
    assert!(matches!(
        gif.into_forwarded(),
        Err(MessageHistoryError::NotForwardable)
    ));
}

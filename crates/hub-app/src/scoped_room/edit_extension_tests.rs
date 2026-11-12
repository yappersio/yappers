//! An edit changes a message's text only: the extension region the message
//! shows -- a newer build's fields included -- survives the edit on the
//! author's side (`super::edited_body`) and on every reader's
//! (`super::projection::shown_revision`).

use hub_core::{
    bounded::BoundedVec,
    channel_message_payload::{
        ChannelMessageBody, ChannelMessagePayload, ChannelMessageReplyReference,
        ChannelMessageText,
    },
    codec::OpaqueExtensions,
    ids::RoomOperationId,
    wire::WireVersion,
};

use super::{edited_body, projection::shown_revision};

/// A region holding one ignorable field (2) this build does not know.
fn region(marker: u8) -> OpaqueExtensions {
    postcard::from_bytes(&[3, 2, 1, marker]).unwrap()
}

fn payload(text: &str, ext: OpaqueExtensions) -> ChannelMessagePayload {
    ChannelMessagePayload {
        version: WireVersion::new(),
        text: Some(ChannelMessageText::new(text.to_owned()).unwrap()),
        attachments: BoundedVec::new(Vec::new()).unwrap(),
        ext,
    }
}

fn reply() -> ChannelMessageReplyReference {
    ChannelMessageReplyReference {
        version: WireVersion::new(),
        target_operation_id: RoomOperationId::from_bytes([7; 32]),
        ext: OpaqueExtensions::default(),
    }
}

#[test]
fn an_edit_carries_the_shown_region_and_reply_with_its_new_text() {
    let shown = ChannelMessageBody {
        payload: payload("before", region(0xa5)),
        reply_to: Some(reply()),
    };
    let edited = edited_body(payload("after", OpaqueExtensions::default()), Some(shown));
    assert_eq!(edited.payload.text.unwrap().as_str(), "after");
    assert_eq!(edited.payload.ext, region(0xa5));
    assert_eq!(edited.reply_to, Some(reply()));

    let unopened = edited_body(payload("after", OpaqueExtensions::default()), None);
    assert!(unopened.payload.ext.unknown.is_empty() && unopened.reply_to.is_none());
}

#[test]
fn a_reader_shows_the_edits_region_over_the_creates_parts() {
    let create = ChannelMessageBody {
        payload: payload("before", region(0xa5)),
        reply_to: Some(reply()),
    };
    let edit = ChannelMessageBody {
        payload: payload("after", region(0x5a)),
        reply_to: None,
    };
    let shown = shown_revision(create, edit);
    assert_eq!(shown.payload.text.unwrap().as_str(), "after");
    assert_eq!(shown.payload.ext, region(0x5a));
    assert_eq!(shown.reply_to, Some(reply()));
}

/// The whole round: what an edit writes encodes and decodes with the
/// region, and a reader shows it.
#[test]
fn an_edited_message_keeps_its_extension_fields_through_the_wire() {
    let create = ChannelMessageBody {
        payload: payload("before", region(0xa5)),
        reply_to: Some(reply()),
    };
    let edit = edited_body(
        payload("after", OpaqueExtensions::default()),
        Some(create.clone()),
    );
    let wire = ChannelMessageBody::decode(&edit.encode().unwrap()).unwrap();
    let shown = shown_revision(create, wire);
    assert_eq!(shown.payload.ext, region(0xa5));
    assert_eq!(shown.payload.text.unwrap().as_str(), "after");
}

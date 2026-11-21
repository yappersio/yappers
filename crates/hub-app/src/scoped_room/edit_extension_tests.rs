//! An edit changes a message's text only: the extension region the message
//! shows -- a newer build's fields included -- survives the edit on the
//! author's side (`super::edited_body`) and on every reader's
//! (`super::projection::shown_revision`).

use hub_core::{
    bounded::BoundedVec,
    channel_message_payload::{
        ChannelMessageBody, ChannelMessagePayload, ChannelMessagePayloadExt,
        ChannelMessageReplyReference, ChannelMessageText, TextRef, TextRefTarget,
    },
    codec::OpaqueExtensions,
    ids::RoomOperationId,
    wire::WireVersion,
};

use super::{edited_body, projection::shown_revision};

/// A region holding one ignorable field (16) this build does not know (8 is
/// the poll marker, 10 the GIF, 12 the sticker and 14 the mini app).
fn region(marker: u8) -> ChannelMessagePayloadExt {
    postcard::from_bytes(&[3, 16, 1, marker]).unwrap()
}

fn payload(text: &str, ext: ChannelMessagePayloadExt) -> ChannelMessagePayload {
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
    let edited = edited_body(
        payload("after", ChannelMessagePayloadExt::default()),
        Some(shown),
    );
    assert_eq!(edited.payload.text.unwrap().as_str(), "after");
    assert_eq!(edited.payload.ext, region(0xa5));
    assert_eq!(edited.reply_to, Some(reply()));

    let unopened = edited_body(payload("after", ChannelMessagePayloadExt::default()), None);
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
        payload("after", ChannelMessagePayloadExt::default()),
        Some(create.clone()),
    );
    let wire = ChannelMessageBody::decode(&edit.encode().unwrap()).unwrap();
    let shown = shown_revision(create, wire);
    assert_eq!(shown.payload.ext, region(0xa5));
    assert_eq!(shown.payload.text.unwrap().as_str(), "after");
}

/// #220: the edit's own references replace the message's, while a newer
/// build's fields stay.
#[test]
fn an_edit_replaces_the_references_and_keeps_the_rest_of_the_region() {
    let mut create_ext = region(0xa5);
    create_ext.set_text_refs(&[TextRef {
        start: 0,
        end: 2,
        target: TextRefTarget::Member(hub_core::ids::AccountId::from_bytes([4; 32])),
    }]);
    let shown = ChannelMessageBody {
        payload: payload("@a before", create_ext),
        reply_to: None,
    };
    let mut edit_ext = ChannelMessagePayloadExt::default();
    edit_ext.set_text_refs(&[TextRef {
        start: 0,
        end: 2,
        target: TextRefTarget::Role(RoomOperationId::from_bytes([5; 32])),
    }]);
    let edited = edited_body(payload("@r after", edit_ext.clone()), Some(shown));
    assert_eq!(edited.payload.ext.member_refs, None);
    assert_eq!(edited.payload.ext.role_refs, edit_ext.role_refs);
    assert_eq!(edited.payload.ext.unknown, region(0xa5).unknown);
}

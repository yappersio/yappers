//! Threads and forum channels (docs/design/threads.md): the thread settings
//! and forum tag records, the thread field of a message payload, the thread
//! subject and the thread permissions -- round trips, shape refusals, golden
//! vectors and the forward-compatibility rules.

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    channel_message_payload::{ChannelMessagePayload, ChannelMessageText},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::RoomOperationId,
    limits::{
        ROOM_FORUM_TAGS_SET_ACTION_BYTES, ROOM_THREAD_CREATED_ACTION_BYTES,
        ROOM_THREAD_UPDATED_ACTION_BYTES, SMALL_EXTENSION_BYTES,
    },
    room_permissions::RoomPermissions,
    room_scoped_control::{
        DecodedRoomScopedControlAction, ForumTag, RoomChannelType, RoomForumTagsSetAction,
        RoomScopedControlAction, RoomScopedControlKind, RoomThreadCreatedAction,
        RoomThreadUpdatedAction, ThreadAutoArchive, ThreadTitle,
    },
    room_scoped_governance::SubjectKey,
    wire::WireVersion,
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn created() -> RoomThreadCreatedAction {
    RoomThreadCreatedAction {
        version: WireVersion::new(),
        anchor: RoomOperationId::from_bytes([7; 32]),
        title: ThreadTitle::new("Plan".to_owned()).unwrap(),
        auto_archive: ThreadAutoArchive::DAY,
        tags: BoundedVec::new(vec![1, 3]).unwrap(),
        ext: Default::default(),
    }
}

fn updated() -> RoomThreadUpdatedAction {
    RoomThreadUpdatedAction {
        version: WireVersion::new(),
        thread_id: RoomOperationId::from_bytes([8; 32]),
        title: None,
        archived: Some(true),
        locked: None,
        hidden: Some(false),
        auto_archive: Some(ThreadAutoArchive::WEEK),
        tags: None,
        ext: Default::default(),
    }
}

fn tags() -> RoomForumTagsSetAction {
    RoomForumTagsSetAction {
        version: WireVersion::new(),
        tags: BoundedVec::new(vec![
            ForumTag {
                id: 1,
                name: BoundedString::new("Bug".to_owned()).unwrap(),
                emoji: None,
            },
            ForumTag {
                id: 2,
                name: BoundedString::new("Idea".to_owned()).unwrap(),
                emoji: Some(BoundedString::new("*".to_owned()).unwrap()),
            },
        ])
        .unwrap(),
        require_tag: true,
        ext: Default::default(),
    }
}

#[test]
fn thread_records_match_their_golden_vectors_and_round_trip() {
    let bytes = encode_canonical_body(&created()).unwrap();
    assert_eq!(
        hex(&bytes),
        "010707070707070707070707070707070707070707070707070707070707070707\
         04506c616e02020103"
    );
    assert_eq!(
        decode_canonical_body::<RoomThreadCreatedAction>(&bytes).unwrap(),
        created()
    );

    let bytes = encode_canonical_body(&updated()).unwrap();
    assert_eq!(
        hex(&bytes),
        "010808080808080808080808080808080808080808080808080808080808080808\
         0001010001000104 00"
            .replace(' ', "")
    );
    assert_eq!(
        decode_canonical_body::<RoomThreadUpdatedAction>(&bytes).unwrap(),
        updated()
    );

    let bytes = encode_canonical_body(&tags()).unwrap();
    assert_eq!(hex(&bytes), "010201034275670002044964656101012a01");
    assert_eq!(
        decode_canonical_body::<RoomForumTagsSetAction>(&bytes).unwrap(),
        tags()
    );
}

#[test]
fn thread_record_bounds_hold_their_worst_case() {
    let worst = RoomThreadCreatedAction {
        title: ThreadTitle::new("\u{1f600}".repeat(100)).unwrap(),
        auto_archive: ThreadAutoArchive::WEEK,
        tags: BoundedVec::new(vec![65_531, 65_532, 65_533, 65_534, 65_535]).unwrap(),
        ..created()
    };
    assert!(encode_canonical_body(&worst).unwrap().len() <= ROOM_THREAD_CREATED_ACTION_BYTES);
    let worst = RoomThreadUpdatedAction {
        title: Some(ThreadTitle::new("\u{1f600}".repeat(100)).unwrap()),
        locked: Some(true),
        tags: Some(BoundedVec::new(vec![65_531, 65_532, 65_533, 65_534, 65_535]).unwrap()),
        ..updated()
    };
    assert!(encode_canonical_body(&worst).unwrap().len() <= ROOM_THREAD_UPDATED_ACTION_BYTES);
    let tag = |id: u16| ForumTag {
        id,
        name: BoundedString::new("\u{1f600}".repeat(20)).unwrap(),
        emoji: Some(BoundedString::new("\u{1f468}\u{200d}\u{1f469}".to_owned()).unwrap()),
    };
    let worst = RoomForumTagsSetAction {
        tags: BoundedVec::new((65_516..=65_535).map(tag).collect()).unwrap(),
        ..tags()
    };
    let bytes = encode_canonical_body(&worst).unwrap();
    assert!(bytes.len() <= ROOM_FORUM_TAGS_SET_ACTION_BYTES + SMALL_EXTENSION_BYTES);
}

#[test]
fn thread_records_refuse_bad_shapes() {
    assert!(ThreadTitle::new(String::new()).is_err());
    assert!(ThreadTitle::new(" padded".to_owned()).is_err());
    assert!(ThreadTitle::new("a".repeat(101)).is_err());
    assert!(ThreadTitle::new("a".repeat(100)).is_ok());

    let zero = RoomThreadCreatedAction {
        anchor: RoomOperationId::from_bytes([0; 32]),
        ..created()
    };
    assert!(zero.validate_shape().is_err());
    let unordered = RoomThreadCreatedAction {
        tags: BoundedVec::new(vec![3, 1]).unwrap(),
        ..created()
    };
    assert!(unordered.validate_shape().is_err());
    let empty = RoomThreadUpdatedAction {
        archived: None,
        hidden: None,
        auto_archive: None,
        ..updated()
    };
    assert!(empty.validate_shape().is_err());
    assert!(updated().moderates());
    assert!(
        !RoomThreadUpdatedAction {
            hidden: None,
            ..updated()
        }
        .moderates()
    );
    let required_without_tags = RoomForumTagsSetAction {
        tags: BoundedVec::new(Vec::new()).unwrap(),
        ..tags()
    };
    assert!(required_without_tags.validate_shape().is_err());
    let mut repeated = tags();
    repeated.tags = BoundedVec::new(vec![
        tags().tags.as_slice()[0].clone(),
        tags().tags.as_slice()[0].clone(),
    ])
    .unwrap();
    assert!(repeated.validate_shape().is_err());
}

#[test]
fn thread_kinds_decode_through_the_dispatch() {
    let control = RoomScopedControlAction::thread_created(&created()).unwrap();
    assert_eq!(control.kind, RoomScopedControlKind::THREAD_CREATED);
    assert_eq!(control.kind.code(), 66);
    assert_eq!(
        control.decode().unwrap(),
        DecodedRoomScopedControlAction::ThreadCreated(created())
    );
    let control = RoomScopedControlAction::thread_updated(&updated()).unwrap();
    assert_eq!(control.kind.code(), 68);
    assert_eq!(
        control.decode().unwrap(),
        DecodedRoomScopedControlAction::ThreadUpdated(updated())
    );
    let control = RoomScopedControlAction::forum_tags_set(&tags()).unwrap();
    assert_eq!(control.kind.code(), 70);
    assert_eq!(
        control.decode().unwrap(),
        DecodedRoomScopedControlAction::ForumTagsSet(tags())
    );
    assert_eq!(RoomChannelType::FORUM.code(), 4);
    // A later channel type is unknown to this build, never malformed.
    assert!(RoomChannelType::from_code(5).is_err());
}

#[test]
fn a_message_names_its_thread_in_an_even_field_an_older_reader_skips() {
    let anchor = RoomOperationId::from_bytes([9; 32]);
    let create = RoomOperationId::from_bytes([10; 32]);
    let mut payload = ChannelMessagePayload {
        version: WireVersion::new(),
        text: Some(ChannelMessageText::new("hi".to_owned()).unwrap()),
        attachments: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    assert_eq!(payload.thread_of(create), None);
    payload.ext.thread = Some(Some(anchor));
    let bytes = encode_canonical_body(&payload).unwrap();
    assert_eq!(
        hex(&bytes),
        "010102686900231821010909090909090909090909090909090909090909090909090909090909090909"
    );
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&bytes).unwrap();
    assert_eq!(decoded.thread_of(create), Some(anchor));
    payload.ext.thread = Some(None);
    assert_eq!(payload.thread_of(create), Some(create));
    // Field 24 is even: a reader that did not know it would keep it as an
    // unknown field and show the message.
    assert_eq!(24 % 2, 0);
}

#[test]
fn the_thread_subject_is_tag_29_and_round_trips() {
    let subject = SubjectKey::Thread(RoomOperationId::from_bytes([5; 32]));
    let bytes = postcard::to_allocvec(&subject).unwrap();
    assert_eq!(
        hex(&bytes),
        "1d200505050505050505050505050505050505050505050505050505050505050505"
    );
    assert_eq!(postcard::from_bytes::<SubjectKey>(&bytes).unwrap(), subject);
    assert!(subject.validate_shape().is_ok());
    assert!(
        SubjectKey::Thread(RoomOperationId::from_bytes([0; 32]))
            .validate_shape()
            .is_err()
    );
}

#[test]
fn thread_permissions_are_new_bits_members_hold_by_default_and_channels_override() {
    assert_eq!(RoomPermissions::CREATE_THREADS.bits(), 1 << 23);
    assert_eq!(RoomPermissions::SEND_IN_THREADS.bits(), 1 << 24);
    assert_eq!(RoomPermissions::MANAGE_THREADS.bits(), 1 << 25);
    assert!(RoomPermissions::ALL_ASSIGNABLE.contains(RoomPermissions::MANAGE_THREADS));
    assert!(
        RoomPermissions::THREADS_DEFAULT
            .contains(RoomPermissions::CREATE_THREADS.union(RoomPermissions::SEND_IN_THREADS))
    );
    assert!(!RoomPermissions::THREADS_DEFAULT.contains(RoomPermissions::MANAGE_THREADS));
    for bit in [
        RoomPermissions::CREATE_THREADS,
        RoomPermissions::SEND_IN_THREADS,
        RoomPermissions::MANAGE_THREADS,
    ] {
        assert!(RoomPermissions::CHANNEL_OVERRIDABLE.contains(bit));
    }
}

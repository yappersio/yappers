//! P-MULTI-DEVICE-DM, slice MD1: the DM history session frames.

use hub_core::{
    ALPN_DM_HISTORY,
    bounded::BoundedVec,
    codec::{
        CanonicalWireError, UnknownPart, decode_canonical_body, decode_wire_frame,
        encode_canonical_body, encode_wire_frame,
    },
    direct_message::{DIRECT_MESSAGE_TEXT_BYTES, DirectMessageText},
    dm_history::*,
    ids::{AccountId, DeliveryId, PacketId},
    limits::{
        DM_HISTORY_HELLO_BODY_BYTES, DM_HISTORY_PAGE_BODY_BYTES, DM_HISTORY_PAGE_ENTRIES,
        DM_HISTORY_WANT_BODY_BYTES, FRAME_EXTENSION_BYTES, SMALL_EXTENSION_BYTES, max_body_bytes,
    },
    message::MessageType,
    wire::{ActivityDirection, ContentType, WireVersion},
};
use serde::{Deserialize, Serialize};

const LOG: DmHistoryLogId = [0x11; 16];

fn hex(value: &str) -> Vec<u8> {
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
        .collect()
}

fn pin_vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../../testdata/wire-v1/dm-pin-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    hex(value)
}

fn hello(head_seq: u64) -> DmHistoryHello {
    DmHistoryHello {
        version: WireVersion::new(),
        log_id: LOG,
        head_seq,
        ext: Default::default(),
    }
}

fn want(after_seq: u64, max_entries: u16) -> DmHistoryWant {
    DmHistoryWant {
        version: WireVersion::new(),
        log_id: LOG,
        after_seq,
        max_entries,
        ext: Default::default(),
    }
}

fn page(entries: Vec<DmHistoryEntry>, next_seq: u64, head_seq: u64) -> DmHistoryPage {
    DmHistoryPage {
        version: WireVersion::new(),
        log_id: LOG,
        entries: BoundedVec::new(entries).unwrap(),
        next_seq,
        head_seq,
        ext: Default::default(),
    }
}

fn peer() -> AccountId {
    AccountId::from_bytes([0x22; 32])
}

fn text_plain() -> ContentType {
    ContentType::new("text/plain; charset=utf-8".to_owned()).unwrap()
}

fn entry(seq: u64, record: DecodedDmHistoryEntry) -> DmHistoryEntry {
    DmHistoryEntry::encode(seq, peer(), &record).unwrap()
}

/// An entry carrying `payload` as is, whatever its kind and shape.
fn raw_entry(
    seq: u64,
    peer: AccountId,
    kind: DmHistoryEntryKind,
    payload: Vec<u8>,
) -> DmHistoryEntry {
    DmHistoryEntry {
        seq,
        peer,
        kind,
        payload: DmHistoryEntryPayload::new(payload).unwrap(),
    }
}

/// `body`'s bytes as the codec writes them, without its shape checked: the
/// empty extension region left off.
fn unchecked<T: Serialize>(body: &T) -> Vec<u8> {
    let mut bytes = postcard::to_allocvec(body).unwrap();
    assert_eq!(bytes.pop(), Some(0));
    bytes
}

fn message_record(
    direction: ActivityDirection,
    ids: (u8, u8),
    created_at_ms: u64,
    body_bytes: usize,
) -> DmHistoryMessage {
    DmHistoryMessage {
        direction,
        delivery_id: DeliveryId::from_bytes([ids.0; 16]),
        packet_id: PacketId::from_bytes([ids.1; 32]),
        created_at_ms,
        content_type: text_plain(),
        body: DmHistoryMessageBody::new(vec![b'm'; body_bytes]).unwrap(),
        ext: Default::default(),
    }
}

fn message(seq: u64, body_bytes: usize) -> DmHistoryEntry {
    entry(
        seq,
        DecodedDmHistoryEntry::Message(message_record(
            ActivityDirection::SENT,
            (0x33, 0x44),
            1_700_000_000_000,
            body_bytes,
        )),
    )
}

fn edit_record(text: &str) -> DmHistoryEdit {
    DmHistoryEdit {
        target: DeliveryId::from_bytes([0x33; 16]),
        edit_delivery_id: DeliveryId::from_bytes([0x55; 16]),
        edit_packet_id: PacketId::from_bytes([0x66; 32]),
        edited_at_ms: 1_700_000_000_500,
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn edit_direction_is_an_ignorable_field_older_readers_keep_byte_equal() {
    #[derive(Serialize, Deserialize)]
    struct OlderReaderEdit {
        target: DeliveryId,
        edit_delivery_id: DeliveryId,
        edit_packet_id: PacketId,
        edited_at_ms: u64,
        text: DirectMessageText,
        ext: hub_core::codec::OpaqueExtensions,
    }
    let legacy = edit_record("before optional direction");
    let stored = encode_canonical_body(&legacy).unwrap();
    let decoded = decode_canonical_body::<DmHistoryEdit>(&stored).unwrap();
    assert_eq!(decoded.ext.direction, None);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), stored);
    let mut hinted = legacy;
    hinted.ext.direction = Some(ActivityDirection::RECEIVED);
    let opaque: hub_core::codec::OpaqueExtensions = postcard::from_bytes(&[3, 6, 1, 9]).unwrap();
    hinted.ext.unknown = opaque.unknown;
    let encoded = encode_canonical_body(&hinted).unwrap();
    let old_reader: OlderReaderEdit = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(
        old_reader
            .ext
            .unknown
            .iter()
            .map(|(field, _)| field)
            .collect::<Vec<_>>(),
        vec![2, 6]
    );
    assert_eq!(postcard::to_allocvec(&old_reader).unwrap(), encoded);
    assert_eq!(
        decode_canonical_body::<DmHistoryEdit>(&encoded).unwrap(),
        hinted
    );
}

fn read(seq: u64) -> DmHistoryEntry {
    entry(
        seq,
        DecodedDmHistoryEntry::Read(DmHistoryRead {
            through_created_at_ms: 1_000,
            ext: Default::default(),
        }),
    )
}

/// #142: prints the pin friend-packet and history vectors.
#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_dm_pin_vectors() {
    use hub_core::direct_message::DirectMessagePin;

    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    for (name, pinned) in [("pin.pinned", true), ("pin.unpinned", false)] {
        let pin = DirectMessagePin {
            version: WireVersion::new(),
            target: DeliveryId::from_bytes([0x05; 16]),
            pinned,
            ext: Default::default(),
        };
        println!("{name}={}", hex(&encode_canonical_body(&pin).unwrap()));
    }
    let pin = DmHistoryPin {
        target: DeliveryId::from_bytes([0x05; 16]),
        pin_delivery_id: DeliveryId::from_bytes([0x06; 16]),
        actor: peer(),
        pinned: true,
        changed_at_ms: 1_700_000_000_000,
        ext: Default::default(),
    };
    println!("history.pin={}", hex(&encode_canonical_body(&pin).unwrap()));
    let entry = entry(8, DecodedDmHistoryEntry::Pin(pin));
    assert_eq!(entry.kind, DmHistoryEntryKind::PIN);
    println!(
        "history.entry_pin={}",
        hex(&postcard::to_allocvec(&entry).unwrap())
    );
}

fn every_entry() -> Vec<DmHistoryEntry> {
    vec![
        message(1, 5),
        entry(
            2,
            DecodedDmHistoryEntry::Message(message_record(
                ActivityDirection::RECEIVED,
                (0x34, 0x45),
                1_700_000_000_100,
                0,
            )),
        ),
        entry(3, DecodedDmHistoryEntry::Edit(edit_record("fixed"))),
        entry(
            4,
            DecodedDmHistoryEntry::Delete(DmHistoryDelete {
                target: DeliveryId::from_bytes([0x33; 16]),
                direction: ActivityDirection::SENT,
                deleted_at_ms: 1_700_000_001_000,
                ext: Default::default(),
            }),
        ),
        read(6),
        entry(
            7,
            DecodedDmHistoryEntry::Reaction(DmHistoryReaction {
                target: DeliveryId::from_bytes([0x33; 16]),
                reaction_delivery_id: DeliveryId::from_bytes([0x55; 16]),
                reactor: peer(),
                emojis: hub_core::direct_message::DirectMessageReactionSet::new(vec![
                    hub_core::channel_reaction::ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
                ])
                .unwrap(),
                revision: 1,
                reacted_at_ms: 1000,
                ext: Default::default(),
            }),
        ),
    ]
}

/// #142: a history pin is even kind 10; an older sibling of a kind it does
/// not know keeps the row as received and its page cursor moves past it.
#[test]
fn a_history_pin_entry_is_kind_ten_and_a_reader_without_it_moves_past() {
    assert_eq!(DmHistoryEntryKind::PIN.code(), 10);
    assert_eq!(DmHistoryEntryKind::PIN.code() % 2, 0);
    let pin = DmHistoryPin {
        target: DeliveryId::from_bytes([0x05; 16]),
        pin_delivery_id: DeliveryId::from_bytes([0x06; 16]),
        actor: peer(),
        pinned: true,
        changed_at_ms: 1_700_000_000_000,
        ext: Default::default(),
    };
    assert_eq!(
        encode_canonical_body(&pin).unwrap(),
        pin_vector("history.pin")
    );
    let row = entry(8, DecodedDmHistoryEntry::Pin(pin.clone()));
    assert_eq!(row.kind, DmHistoryEntryKind::PIN);
    assert_eq!(
        postcard::to_allocvec(&row).unwrap(),
        pin_vector("history.entry_pin")
    );
    assert_eq!(row.decode().unwrap(), DecodedDmHistoryEntry::Pin(pin));
    row.validate_shape().unwrap();

    // A kind this build does not know, even as 10 is, keeps its bytes and
    // still pages the cursor past it. 18 is the Space reads row and 20 the mini
    // app update now.
    let unknown_kind = postcard::from_bytes::<DmHistoryEntryKind>(&[22]).unwrap();
    let elsewhere = raw_entry(9, peer(), unknown_kind, vec![1, 2, 3]);
    assert!(matches!(
        elsewhere.decode(),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(22)))
    ));
    elsewhere.validate_shape().unwrap();
    page(vec![row, elsewhere], 9, 9).validate_shape().unwrap();
}

/// Frame header: magic, wire version 1, the message type, no flags, the body
/// length.
fn frame_header(code: u16, body_len: u32) -> Vec<u8> {
    let mut header = b"HUB\0".to_vec();
    header.extend_from_slice(&1_u16.to_be_bytes());
    header.extend_from_slice(&code.to_be_bytes());
    header.extend_from_slice(&0_u32.to_be_bytes());
    header.extend_from_slice(&body_len.to_be_bytes());
    header
}

#[test]
fn frames_match_golden_bytes_and_their_message_types() {
    let hello_body = hex(&format!("01{}05", "11".repeat(16)));
    let want_body = hex(&format!("01{}0340", "11".repeat(16)));
    // One entry: seq 4, the peer, kind READ (5), then its two-byte payload,
    // the time 1000; then the cursor and the head.
    let page_body = hex(&format!(
        "01{}0104{}0502e8070405",
        "11".repeat(16),
        "22".repeat(32)
    ));

    assert_eq!(encode_canonical_body(&hello(5)).unwrap(), hello_body);
    assert_eq!(encode_canonical_body(&want(3, 64)).unwrap(), want_body);
    let small_page = page(vec![read(4)], 4, 5);
    assert_eq!(encode_canonical_body(&small_page).unwrap(), page_body);

    let mut frame = frame_header(0x0022, 18);
    frame.extend_from_slice(&hello_body);
    assert_eq!(encode_wire_frame(&hello(5)).unwrap(), frame);
    assert_eq!(
        decode_wire_frame::<DmHistoryHello>(&frame).unwrap(),
        hello(5)
    );
    assert!(matches!(
        decode_wire_frame::<DmHistoryWant>(&frame),
        Err(CanonicalWireError::UnexpectedMessageType { .. })
    ));

    let mut frame = frame_header(0x0023, 19);
    frame.extend_from_slice(&want_body);
    assert_eq!(encode_wire_frame(&want(3, 64)).unwrap(), frame);
    assert_eq!(
        decode_wire_frame::<DmHistoryWant>(&frame).unwrap(),
        want(3, 64)
    );

    let mut frame = frame_header(0x0024, 57);
    frame.extend_from_slice(&page_body);
    assert_eq!(encode_wire_frame(&small_page).unwrap(), frame);
    assert_eq!(
        decode_wire_frame::<DmHistoryPage>(&frame).unwrap(),
        small_page
    );

    assert_eq!(ALPN_DM_HISTORY, b"/hub/dm-history/1");
    assert_eq!(
        max_body_bytes(MessageType::DmHistoryHello),
        DM_HISTORY_HELLO_BODY_BYTES
    );
    assert_eq!(
        max_body_bytes(MessageType::DmHistoryWant),
        DM_HISTORY_WANT_BODY_BYTES
    );
    assert_eq!(
        max_body_bytes(MessageType::DmHistoryPage),
        DM_HISTORY_PAGE_BODY_BYTES
    );
    assert_eq!(DM_HISTORY_PAGE_BODY_BYTES, 1_048_576);
    assert_eq!(DM_HISTORY_PAGE_ENTRIES, 64);
}

#[test]
fn every_body_and_entry_kind_round_trips() {
    for value in [hello(0), hello(u64::MAX)] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<DmHistoryHello>(&encoded).unwrap(),
            value
        );
    }
    // The bound leaves room for a whole extension region.
    assert_eq!(
        encode_canonical_body(&hello(u64::MAX)).unwrap().len(),
        DM_HISTORY_HELLO_BODY_BYTES - FRAME_EXTENSION_BYTES
    );

    for value in [want(0, 1), want(u64::MAX, 64)] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<DmHistoryWant>(&encoded).unwrap(),
            value
        );
    }
    assert_eq!(
        encode_canonical_body(&want(u64::MAX, 64)).unwrap().len(),
        DM_HISTORY_WANT_BODY_BYTES - FRAME_EXTENSION_BYTES
    );

    for value in [
        page(Vec::new(), 0, 0),
        page(Vec::new(), 7, 9),
        page(every_entry(), 7, 7),
        page(every_entry(), 8, 12),
    ] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<DmHistoryPage>(&encoded).unwrap(),
            value
        );
    }
    for entry in every_entry() {
        let seq = entry.seq;
        assert_eq!(entry.peer, peer());
        let record = entry.decode().unwrap();
        if let DecodedDmHistoryEntry::Reaction(reaction) = &record {
            let golden = hex(&format!(
                "{}{}{}0104f09f918d01e807",
                "33".repeat(16),
                "55".repeat(16),
                "22".repeat(32)
            ));
            assert_eq!(encode_canonical_body(reaction).unwrap(), golden);
            assert_eq!(entry.kind.code(), 6);
            assert!(entry.kind.is_known());
            assert_eq!(
                postcard::to_allocvec(&entry).unwrap(),
                hex(&format!(
                    "07{}0649{}{}{}0104f09f918d01e807",
                    "22".repeat(32),
                    "33".repeat(16),
                    "55".repeat(16),
                    "22".repeat(32)
                ))
            );
            let mut even = golden.clone();
            even.extend([2, 2, 0]);
            let preserved = decode_canonical_body::<DmHistoryReaction>(&even).unwrap();
            assert_eq!(encode_canonical_body(&preserved).unwrap(), even);
            let mut invalid = reaction.clone();
            invalid.target = DeliveryId::from_bytes([0; 16]);
            assert!(encode_canonical_body(&invalid).is_err());
            invalid = reaction.clone();
            invalid.emojis = hub_core::direct_message::DirectMessageReactionSet::new(vec![
                hub_core::channel_reaction::ChannelReactionEmoji::new("👍👍".to_owned()).unwrap(),
            ])
            .unwrap();
            assert!(encode_canonical_body(&invalid).is_err());
            invalid = reaction.clone();
            invalid.revision = 0;
            assert!(encode_canonical_body(&invalid).is_err());
            invalid = reaction.clone();
            invalid.reactor = AccountId::from_bytes([0; 32]);
            assert!(encode_canonical_body(&invalid).is_err());
            invalid = reaction.clone();
            invalid.reacted_at_ms = 0;
            assert!(encode_canonical_body(&invalid).is_err());
            let mut critical = golden;
            critical.extend([2, 3, 0]);
            assert!(matches!(
                decode_canonical_body::<DmHistoryReaction>(&critical),
                Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
            ));
        }
        assert_eq!(DmHistoryEntry::encode(seq, peer(), &record).unwrap(), entry);
        let value = page(vec![entry], seq, seq);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<DmHistoryPage>(&encoded).unwrap(),
            value
        );
    }
}

/// P-FORWARD-COMPAT: an entry of a kind this build does not know keeps the
/// page valid and its payload as received, and decodes as unknown; so does
/// a known kind's payload holding a critical field this build does not know.
#[test]
fn an_unknown_entry_keeps_its_page_and_decodes_as_unknown() {
    let kind = postcard::from_bytes::<DmHistoryEntryKind>(&[9]).unwrap();
    let unknown_kind = raw_entry(7, peer(), kind, vec![1, 2, 3]);
    assert!(!unknown_kind.kind.is_known());
    // A Read whose region holds critical field 3, a unit flag.
    let critical = raw_entry(
        8,
        peer(),
        DmHistoryEntryKind::READ,
        vec![0xe8, 0x07, 2, 3, 0],
    );
    let value = page(vec![read(6), unknown_kind.clone(), critical.clone()], 8, 8);
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<DmHistoryPage>(&encoded).unwrap();
    assert_eq!(decoded, value);
    assert!(matches!(
        unknown_kind.decode(),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(9)))
    ));
    assert!(matches!(
        critical.decode(),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    // An ignorable field is kept and ignored.
    let ignorable = raw_entry(
        9,
        peer(),
        DmHistoryEntryKind::READ,
        vec![0xe8, 0x07, 2, 4, 0],
    );
    let DecodedDmHistoryEntry::Read(record) = ignorable.decode().unwrap() else {
        panic!("a READ entry decodes as one");
    };
    assert_eq!(record.through_created_at_ms, 1_000);
    assert_eq!(
        encode_canonical_body(&record).unwrap(),
        [0xe8, 0x07, 2, 4, 0]
    );
}

#[test]
fn page_bounds_its_entries_and_its_bytes() {
    let full: Vec<_> = (1..=64).map(read).collect();
    assert!(encode_canonical_body(&page(full, 64, 64)).is_ok());
    let over: Vec<_> = (1..=65).map(read).collect();
    assert!(BoundedVec::<DmHistoryEntry, DM_HISTORY_PAGE_ENTRIES>::new(over.clone()).is_err());
    let raw = postcard::to_allocvec(&(WireVersion::new(), LOG, over, 65_u64, 65_u64)).unwrap();
    assert!(decode_canonical_body::<DmHistoryPage>(&raw).is_err());

    // Each largest message entry encodes to 23,839 bytes, so 43 fit a page
    // and 44 do not.
    let largest = |count: u64| {
        page(
            (1..=count)
                .map(|seq| message(seq, DM_HISTORY_MESSAGE_BODY_BYTES))
                .collect(),
            count,
            count,
        )
    };
    let fits = encode_canonical_body(&largest(43)).unwrap();
    assert!(fits.len() <= DM_HISTORY_PAGE_BODY_BYTES);
    let too_large = largest(44);
    assert!(matches!(
        encode_canonical_body(&too_large),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    let raw = postcard::to_allocvec(&too_large).unwrap();
    assert!(raw.len() > DM_HISTORY_PAGE_BODY_BYTES);
    assert!(matches!(
        decode_canonical_body::<DmHistoryPage>(&raw),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

#[test]
fn entry_body_and_edit_text_are_bounded() {
    assert!(DmHistoryMessageBody::new(vec![0; DM_HISTORY_MESSAGE_BODY_BYTES]).is_ok());
    assert!(DmHistoryMessageBody::new(vec![0; DM_HISTORY_MESSAGE_BODY_BYTES + 1]).is_err());
    assert!(DirectMessageText::new("e".repeat(DIRECT_MESSAGE_TEXT_BYTES + 1)).is_err());

    // A one-entry page laid out by hand around a Message body of any length:
    // entry count, seq, peer, kind MESSAGE and the payload -- direction,
    // delivery, packet, time, content type and body -- then the cursor and
    // the head.
    let raw = |body_bytes: usize| {
        let payload = postcard::to_allocvec(&(
            ActivityDirection::SENT,
            DeliveryId::from_bytes([0x33; 16]),
            PacketId::from_bytes([0x44; 32]),
            1_700_000_000_000_u64,
            text_plain(),
            vec![b'm'; body_bytes],
        ))
        .unwrap();
        postcard::to_allocvec(&(
            WireVersion::new(),
            LOG,
            1_u8,
            1_u8,
            peer(),
            1_u8,
            payload,
            1_u64,
            1_u64,
        ))
        .unwrap()
    };
    assert_eq!(
        decode_canonical_body::<DmHistoryPage>(&raw(DM_HISTORY_MESSAGE_BODY_BYTES)).unwrap(),
        page(vec![message(1, DM_HISTORY_MESSAGE_BODY_BYTES)], 1, 1)
    );
    let over = raw(DM_HISTORY_MESSAGE_BODY_BYTES + 1);
    assert!(decode_canonical_body::<DmHistoryPage>(&over).is_err());
}

#[test]
fn frames_refuse_wrong_versions_and_trailing_or_truncated_bytes() {
    let encodings = [
        encode_canonical_body(&hello(5)).unwrap(),
        encode_canonical_body(&want(3, 64)).unwrap(),
        encode_canonical_body(&page(every_entry(), 7, 7)).unwrap(),
    ];
    let decoders: [fn(&[u8]) -> bool; 3] = [
        |bytes| decode_canonical_body::<DmHistoryHello>(bytes).is_ok(),
        |bytes| decode_canonical_body::<DmHistoryWant>(bytes).is_ok(),
        |bytes| decode_canonical_body::<DmHistoryPage>(bytes).is_ok(),
    ];
    for (raw, decodes) in encodings.iter().zip(decoders) {
        assert!(decodes(raw));
        for version in [0, 2] {
            let mut bad = raw.clone();
            bad[0] = version;
            assert!(!decodes(&bad));
        }
        // An empty extension region written out is a second encoding.
        let mut bad = raw.clone();
        bad.push(0);
        assert!(!decodes(&bad));
        for end in 0..raw.len() {
            assert!(!decodes(&raw[..end]));
        }
    }
}

#[test]
fn want_refuses_zero_or_more_than_a_page_of_entries() {
    assert!(encode_canonical_body(&want(0, 0)).is_err());
    assert!(encode_canonical_body(&want(0, 65)).is_err());
    assert!(encode_canonical_body(&want(0, u16::MAX)).is_err());
    let raw = postcard::to_allocvec(&(WireVersion::new(), LOG, 0_u64, 65_u16)).unwrap();
    assert!(decode_canonical_body::<DmHistoryWant>(&raw).is_err());
    let raw = postcard::to_allocvec(&(WireVersion::new(), LOG, 0_u64, 0_u16)).unwrap();
    assert!(decode_canonical_body::<DmHistoryWant>(&raw).is_err());
}

#[test]
fn shapes_refuse_zero_ids_unordered_entries_and_bad_cursors() {
    let mut zero_log = hello(1);
    zero_log.log_id = [0; 16];
    assert!(encode_canonical_body(&zero_log).is_err());
    let mut zero_log = want(1, 1);
    zero_log.log_id = [0; 16];
    assert!(encode_canonical_body(&zero_log).is_err());

    // Entries strictly ascend, and the cursor sits between the last one and
    // the head.
    assert!(encode_canonical_body(&page(vec![read(2), read(2)], 2, 2)).is_err());
    assert!(encode_canonical_body(&page(vec![read(3), read(2)], 3, 3)).is_err());
    assert!(encode_canonical_body(&page(vec![read(3)], 2, 3)).is_err());
    assert!(encode_canonical_body(&page(vec![read(3)], 4, 3)).is_err());
    assert!(encode_canonical_body(&page(Vec::new(), 4, 3)).is_err());

    let read_payload = |through_created_at_ms| {
        unchecked(&DmHistoryRead {
            through_created_at_ms,
            ext: Default::default(),
        })
    };
    let message_payload = |ids, created_at_ms| {
        unchecked(&message_record(
            ActivityDirection::SENT,
            ids,
            created_at_ms,
            1,
        ))
    };
    let edit_payload = |edit: DmHistoryEdit| unchecked(&edit);
    let delete_payload = |target: u8, deleted_at_ms| {
        unchecked(&DmHistoryDelete {
            target: DeliveryId::from_bytes([target; 16]),
            direction: ActivityDirection::SENT,
            deleted_at_ms,
            ext: Default::default(),
        })
    };
    let refused = [
        raw_entry(0, peer(), DmHistoryEntryKind::READ, read_payload(1_000)),
        raw_entry(
            1,
            AccountId::from_bytes([0; 32]),
            DmHistoryEntryKind::READ,
            read_payload(1),
        ),
        raw_entry(1, peer(), DmHistoryEntryKind::READ, read_payload(0)),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::MESSAGE,
            message_payload((0, 0x44), 1),
        ),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::MESSAGE,
            message_payload((0x33, 0), 1),
        ),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::MESSAGE,
            message_payload((0x33, 0x44), 0),
        ),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::EDIT,
            edit_payload(edit_record("")),
        ),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::EDIT,
            edit_payload(edit_record(" \n\t")),
        ),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::EDIT,
            edit_payload(DmHistoryEdit {
                target: DeliveryId::from_bytes([0x55; 16]),
                ..edit_record("self")
            }),
        ),
        raw_entry(1, peer(), DmHistoryEntryKind::DELETE, delete_payload(0, 1)),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::DELETE,
            delete_payload(0x33, 0),
        ),
        // A payload that is no READ at all.
        raw_entry(1, peer(), DmHistoryEntryKind::READ, vec![0x80]),
    ];
    for entry in refused {
        assert!(entry.validate_shape().is_err());
        assert!(encode_canonical_body(&page(vec![entry], 1, 1)).is_err());
    }
}

fn sibling_copy(entry: DmHistoryEntry) -> DmSiblingCopy {
    DmSiblingCopy {
        version: WireVersion::new(),
        entry,
        ext: Default::default(),
    }
}

/// P-SIBLING-MAILBOX-CARRIER SC1: a sibling copy carries one history entry exactly as a live
/// page does -- golden bytes for a small one, every kind, and a kind this build does not know --
/// and its largest entry, a message of the largest body at the largest sequence, fits its bound
/// with room left for a whole extension region.
#[test]
fn dm_sibling_copy_round_trips_at_its_largest_entry() {
    assert_eq!(
        DM_SIBLING_COPY_CONTENT_TYPE,
        "application/vnd.hub.dm-sibling-copy.v1"
    );
    assert!(ContentType::new(DM_SIBLING_COPY_CONTENT_TYPE.to_owned()).is_ok());

    // Version 1, then the entry: seq 4, the peer, kind READ (5) and its two-byte payload, the
    // time 1000. The empty extension region is left off.
    let golden = hex(&format!("0104{}0502e807", "22".repeat(32)));
    let small = sibling_copy(read(4));
    assert_eq!(encode_canonical_body(&small).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<DmSiblingCopy>(&golden).unwrap(),
        small
    );
    // An ignorable field of the copy's own region is kept as received.
    let mut even = golden;
    even.extend([2, 2, 0]);
    let preserved = decode_canonical_body::<DmSiblingCopy>(&even).unwrap();
    assert_eq!(preserved.entry, read(4));
    assert_eq!(encode_canonical_body(&preserved).unwrap(), even);

    let kind = postcard::from_bytes::<DmHistoryEntryKind>(&[9]).unwrap();
    let unknown = raw_entry(7, peer(), kind, vec![1, 2, 3]);
    for entry in every_entry().into_iter().chain([unknown]) {
        let value = sibling_copy(entry);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<DmSiblingCopy>(&encoded).unwrap(),
            value
        );
    }

    let largest = sibling_copy(message(u64::MAX, DM_HISTORY_MESSAGE_BODY_BYTES));
    let encoded = encode_canonical_body(&largest).unwrap();
    assert!(encoded.len() <= DM_SIBLING_COPY_BODY_BYTES - SMALL_EXTENSION_BYTES);
    const _: () = assert!(DM_SIBLING_COPY_BODY_BYTES < 32 * 1024);
    let decoded = decode_canonical_body::<DmSiblingCopy>(&encoded).unwrap();
    assert_eq!(decoded, largest);
    assert_eq!(
        decoded.entry.decode().unwrap(),
        DecodedDmHistoryEntry::Message(message_record(
            ActivityDirection::SENT,
            (0x33, 0x44),
            1_700_000_000_000,
            DM_HISTORY_MESSAGE_BODY_BYTES,
        ))
    );
}

/// SC1: a copy is the one canonical encoding of one entry a live page could carry. A byte past
/// it, a cut, another version, an unknown critical field, an entry without a sequence,
/// conversation or valid payload, or a payload past the entry bound is refused.
#[test]
fn dm_sibling_copy_refuses_trailing_bytes_and_an_invalid_entry() {
    let encoded = encode_canonical_body(&sibling_copy(message(3, 5))).unwrap();
    assert!(decode_canonical_body::<DmSiblingCopy>(&encoded).is_ok());
    // An empty extension region written out is a second encoding.
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<DmSiblingCopy>(&trailing).is_err());
    for end in 0..encoded.len() {
        assert!(decode_canonical_body::<DmSiblingCopy>(&encoded[..end]).is_err());
    }
    for version in [0, 2] {
        let mut other = encoded.clone();
        other[0] = version;
        assert!(decode_canonical_body::<DmSiblingCopy>(&other).is_err());
    }
    let mut critical = encoded;
    critical.extend([2, 3, 0]);
    assert!(matches!(
        decode_canonical_body::<DmSiblingCopy>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));

    let read_payload = |through_created_at_ms| {
        unchecked(&DmHistoryRead {
            through_created_at_ms,
            ext: Default::default(),
        })
    };
    let refused = [
        raw_entry(0, peer(), DmHistoryEntryKind::READ, read_payload(1_000)),
        raw_entry(
            1,
            AccountId::from_bytes([0; 32]),
            DmHistoryEntryKind::READ,
            read_payload(1_000),
        ),
        raw_entry(1, peer(), DmHistoryEntryKind::READ, read_payload(0)),
        raw_entry(1, peer(), DmHistoryEntryKind::MESSAGE, vec![0x80]),
        raw_entry(
            1,
            peer(),
            DmHistoryEntryKind::EDIT,
            unchecked(&edit_record(" ")),
        ),
    ];
    for entry in refused {
        let value = sibling_copy(entry.clone());
        assert!(value.validate_shape().is_err());
        assert!(encode_canonical_body(&value).is_err());
        let raw = postcard::to_allocvec(&(WireVersion::new(), &entry)).unwrap();
        assert!(decode_canonical_body::<DmSiblingCopy>(&raw).is_err());
    }

    let raw = |payload_bytes: usize| {
        postcard::to_allocvec(&(
            WireVersion::new(),
            1_u64,
            peer(),
            DmHistoryEntryKind::MESSAGE,
            vec![0_u8; payload_bytes],
        ))
        .unwrap()
    };
    // A payload past the entry bound is refused while it is read, before its kind is looked at.
    assert!(matches!(
        decode_canonical_body::<DmSiblingCopy>(&raw(DM_HISTORY_ENTRY_PAYLOAD_BYTES + 1)),
        Err(CanonicalWireError::Decode(_))
    ));
}

#[test]
fn cleared_conversations_have_no_shared_wire_kind() {
    let removed = raw_entry(
        1,
        peer(),
        postcard::from_bytes::<DmHistoryEntryKind>(&[4]).unwrap(),
        vec![1],
    );
    assert!(!removed.kind.is_known());
    assert!(matches!(
        removed.decode(),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(4)))
    ));
}

/// Polls: the three new history rows round-trip under even, skippable kinds,
/// and each refuses a zero or self-named target.
#[test]
fn poll_history_entries_round_trip_under_even_kinds() {
    use hub_core::direct_message::{PollOption, PollOptions, PollQuestion};

    let poll = DmHistoryPoll {
        target: DeliveryId::from_bytes([1; 16]),
        definition_delivery_id: DeliveryId::from_bytes([2; 16]),
        author: AccountId::from_bytes([3; 32]),
        question: PollQuestion::new("Lunch?".to_owned()).unwrap(),
        options: PollOptions::new(vec![
            PollOption::new("Pizza".to_owned()).unwrap(),
            PollOption::new("Sushi".to_owned()).unwrap(),
        ])
        .unwrap(),
        multiple: false,
        show_voters: true,
        ends_at_ms: Some(5_000),
        created_at_ms: 1_000,
        ext: Default::default(),
    };
    let vote = DmHistoryPollVote {
        target: DeliveryId::from_bytes([1; 16]),
        vote_delivery_id: DeliveryId::from_bytes([4; 16]),
        voter: AccountId::from_bytes([5; 32]),
        choices: 0b11,
        voted_at_ms: 2_000,
        ext: Default::default(),
    };
    let end = DmHistoryPollEnd {
        target: DeliveryId::from_bytes([1; 16]),
        end_delivery_id: DeliveryId::from_bytes([6; 16]),
        author: AccountId::from_bytes([3; 32]),
        ended_at_ms: 3_000,
        ext: Default::default(),
    };
    for (entry, kind) in [
        (
            DecodedDmHistoryEntry::Poll(poll.clone()),
            DmHistoryEntryKind::POLL,
        ),
        (
            DecodedDmHistoryEntry::PollVote(vote.clone()),
            DmHistoryEntryKind::POLL_VOTE,
        ),
        (
            DecodedDmHistoryEntry::PollEnd(end.clone()),
            DmHistoryEntryKind::POLL_END,
        ),
    ] {
        assert_eq!(
            kind.code() % 2,
            0,
            "an older sibling must be able to skip it"
        );
        let row = DmHistoryEntry::encode(1, AccountId::from_bytes([9; 32]), &entry).unwrap();
        assert_eq!(row.kind, kind);
        assert_eq!(row.decode().unwrap(), entry);
        assert!(row.validate_shape().is_ok());
    }

    let mut refused = poll;
    refused.target = DeliveryId::from_bytes([0; 16]);
    assert!(refused.validate_shape().is_err());
    let mut refused = vote;
    refused.vote_delivery_id = refused.target;
    assert!(refused.validate_shape().is_err());
    let mut refused = end;
    refused.ended_at_ms = 0;
    assert!(refused.validate_shape().is_err());
}

/// The own-account Space reads row (owner decision 2026-11-21): kind 18, even so an older
/// sibling skips it, a [`hub_core::sibling_wake::SiblingWakeReads`] payload, and fixed bytes.
/// A build that does not know it pages past it as an unknown kind (P-FORWARD-COMPAT), and an
/// unknown even field in its payload is ignored.
#[test]
fn space_reads_rows_are_even_round_trip_and_match_their_golden_bytes() {
    use hub_core::{
        bounded::BoundedVec,
        ids::{RoomChannelId, RoomId, RoomOperationId},
        sibling_wake::{SiblingWakeReads, WakeRead},
    };
    let reads = SiblingWakeReads {
        version: WireVersion::new(),
        reads: BoundedVec::new(vec![
            WakeRead {
                room: RoomId::from_bytes([1; 32]),
                channel: RoomChannelId::from_bytes([2; 32]),
                created_at_ms: 1_700_000_000_000,
                operation: RoomOperationId::from_bytes([3; 32]),
            },
            WakeRead {
                room: RoomId::from_bytes([1; 32]),
                channel: RoomChannelId::from_bytes([4; 32]),
                created_at_ms: 1_700_000_000_500,
                operation: RoomOperationId::from_bytes([5; 32]),
            },
        ])
        .unwrap(),
        ext: Default::default(),
    };
    let own = AccountId::from_bytes([9; 32]);
    let row =
        DmHistoryEntry::encode(7, own, &DecodedDmHistoryEntry::SpaceReads(reads.clone())).unwrap();
    assert_eq!(row.kind, DmHistoryEntryKind::SPACE_READS);
    assert_eq!(row.kind.code(), 18);
    assert_eq!(
        row.kind.code() % 2,
        0,
        "an older sibling must be able to skip it"
    );
    assert!(row.kind.is_known());
    assert_eq!(row.peer, own);
    assert_eq!(
        postcard::to_allocvec(&row).unwrap(),
        hex(SPACE_READS_ROW_HEX),
        "golden bytes of the Space reads row"
    );
    assert_eq!(
        row.decode().unwrap(),
        DecodedDmHistoryEntry::SpaceReads(reads)
    );
    row.validate_shape().unwrap();

    // An unknown even field in its payload is ignorable: the row still decodes. An empty
    // extension region is left off, so the field's region follows the reads.
    let mut payload = row.payload.as_slice().to_vec();
    payload.extend_from_slice(&[3, 2, 1, 9]);
    let future = raw_entry(7, own, DmHistoryEntryKind::SPACE_READS, payload);
    assert!(matches!(
        future.decode(),
        Ok(DecodedDmHistoryEntry::SpaceReads(_))
    ));
    // An unknown odd field is critical: the row decodes as unknown, and still pages.
    let mut payload = row.payload.as_slice().to_vec();
    payload.extend_from_slice(&[3, 3, 1, 9]);
    let critical = raw_entry(7, own, DmHistoryEntryKind::SPACE_READS, payload);
    assert!(matches!(
        critical.decode(),
        Err(CanonicalWireError::Unknown(_))
    ));
    critical.validate_shape().unwrap();
}

const SPACE_READS_ROW_HEX: &str = concat!(
    "0709090909090909090909090909090909090909090909090909090909090909",
    "0912ce0101020101010101010101010101010101010101010101010101010101",
    "0101010101010202020202020202020202020202020202020202020202020202",
    "02020202020280d095ffbc310303030303030303030303030303030303030303",
    "0303030303030303030303030101010101010101010101010101010101010101",
    "0101010101010101010101010404040404040404040404040404040404040404",
    "040404040404040404040404f4d395ffbc310505050505050505050505050505",
    "050505050505050505050505050505050505",
);

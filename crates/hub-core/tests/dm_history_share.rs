//! #182: the DM-history share bodies, grant, frames and sibling items.

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    dm_history::{
        DM_HISTORY_ENTRY_PAYLOAD_BYTES, DmHistoryEntry, DmHistoryEntryKind, DmHistoryMessage,
        DmHistoryMessageBody,
    },
    dm_history_share::*,
    ids::{AccountId, DeliveryId, PacketId},
    limits::{
        DM_HISTORY_SHARE_CLOSE_BYTES, DM_HISTORY_SHARE_CURSOR_BYTES,
        DM_HISTORY_SHARE_DECISION_BYTES, DM_HISTORY_SHARE_FRAME_BYTES,
        DM_HISTORY_SHARE_GRANT_BYTES, DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
        DM_HISTORY_SHARE_GRANT_PACKET_BYTES, DM_HISTORY_SHARE_GRANT_UNSIGNED_BYTES,
        DM_HISTORY_SHARE_HELLO_BYTES, DM_HISTORY_SHARE_PAGE_BYTES, DM_HISTORY_SHARE_REQUEST_BYTES,
        DM_HISTORY_SHARE_WANT_BYTES, SMALL_EXTENSION_BYTES, max_body_bytes,
    },
    message::MessageType,
    wire::{ActivityDirection, ContentType, Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

const VECTORS: &str = include_str!("../../../testdata/wire/dm-history-share-vectors.txt");

const GRANT_ID: [u8; 16] = [0x11; 16];
const REQUEST_ID: [u8; 16] = [0x12; 16];

fn owner() -> AccountId {
    AccountId::from_bytes([0x22; 32])
}

fn requester() -> AccountId {
    AccountId::from_bytes([0x33; 32])
}

fn owner_device() -> hub_core::ids::DeviceId {
    hub_core::ids::DeviceId::from_bytes([0x44; 32])
}

fn requester_device() -> hub_core::ids::DeviceId {
    hub_core::ids::DeviceId::from_bytes([0x55; 32])
}

fn until_ms() -> u64 {
    1_700_000_000_000
}

fn grant_unsigned() -> DmHistoryShareGrantUnsigned {
    DmHistoryShareGrantUnsigned {
        version: WireVersion::new(),
        grant_id: GRANT_ID,
        owner_account_id: owner(),
        signer_device_id: owner_device(),
        signer_device_generation: 3,
        requester_account_id: requester(),
        requester_device_id: requester_device(),
        requester_device_generation: 7,
        since_ms: until_ms() - 30 * 86_400_000,
        until_ms: until_ms(),
        issued_at_ms: until_ms(),
        expires_at_ms: until_ms() + DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
        ext: OpaqueExtensions::empty(),
    }
}

fn signed_grant() -> SignedDmHistoryShareGrant {
    SignedDmHistoryShareGrant {
        version: WireVersion::new(),
        device_signature: Ed25519Signature::from_bytes([0x5a; 64]),
        unsigned: grant_unsigned(),
    }
}

fn request() -> DmHistoryShareRequest {
    DmHistoryShareRequest {
        version: WireVersion::new(),
        request_id: REQUEST_ID,
        days: 30,
        ext: OpaqueExtensions::empty(),
    }
}

fn grant_packet() -> DmHistoryShareGrantPacket {
    DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant: signed_grant(),
        estimated_entries: 42,
        ext: OpaqueExtensions::empty(),
    }
}

fn cursor() -> DmHistoryShareCursor {
    DmHistoryShareCursor {
        created_at_ms: until_ms() - 5_000,
        seq: 17,
        app: None,
    }
}

fn message(origin: Option<u16>) -> DmHistoryMessage {
    DmHistoryMessage {
        direction: ActivityDirection::SENT,
        delivery_id: DeliveryId::from_bytes([0x66; 16]),
        packet_id: PacketId::from_bytes([0x77; 32]),
        created_at_ms: until_ms() - 10_000,
        content_type: ContentType::new("text/plain; charset=utf-8".to_owned()).unwrap(),
        body: DmHistoryMessageBody::new(b"shared message".to_vec()).unwrap(),
        ext: DmHistoryMessageExt {
            origin,
            ..Default::default()
        },
    }
}

fn message_entry() -> DmHistoryEntry {
    DmHistoryEntry::encode(
        5,
        requester(),
        &hub_core::dm_history::DecodedDmHistoryEntry::Message(message(None)),
    )
    .unwrap()
}

fn hello() -> DmHistoryShareHello {
    DmHistoryShareHello {
        grant: signed_grant(),
        ext: OpaqueExtensions::empty(),
    }
}

fn want() -> DmHistoryShareWant {
    DmHistoryShareWant {
        after: Some(cursor()),
        max_entries: 64,
        ext: OpaqueExtensions::empty(),
    }
}

fn page() -> DmHistorySharePage {
    DmHistorySharePage {
        entries: BoundedVec::new(vec![message_entry()]).unwrap(),
        next: Some(cursor()),
        done: false,
        ext: OpaqueExtensions::empty(),
    }
}

fn close() -> DmHistoryShareClose {
    DmHistoryShareClose {
        code: DmHistoryShareCloseCode::GONE,
        ext: OpaqueExtensions::empty(),
    }
}

fn decision() -> DmHistoryShareDecision {
    DmHistoryShareDecision {
        request_id: REQUEST_ID,
        decision: DmHistoryShareDecisionCode::APPROVED,
        decided_at_ms: until_ms(),
        ext: OpaqueExtensions::empty(),
    }
}

fn decision_entry() -> DmHistoryEntry {
    let payload = encode_canonical_body(&decision()).unwrap();
    DmHistoryEntry {
        seq: 9,
        peer: requester(),
        kind: DmHistoryEntryKind::SHARE_DECISION,
        payload: BoundedBytes::new(payload).unwrap(),
    }
}

/// Yapps lane 2: a cursor inside one app's updates.
fn app_cursor() -> DmHistoryShareCursor {
    DmHistoryShareCursor {
        app: Some(DmHistoryShareAppCursor {
            instance: [0x42; 16],
            after_serial: 300,
        }),
        ..cursor()
    }
}

/// Yapps lane 2: one app-update entry with its original author.
fn app_update_entry() -> DmHistoryEntry {
    let update = hub_core::webxdc::DirectMessageAppUpdate {
        version: hub_core::wire::WireVersion::new(),
        instance: [0x42; 16],
        serial: 7,
        payload: BoundedBytes::new(br#"{"n":7}"#.to_vec()).unwrap(),
        summary: hub_core::bounded::BoundedString::new(String::new()).unwrap(),
        seen: BoundedVec::new(Vec::new()).unwrap(),
        ext: OpaqueExtensions::empty(),
    };
    DmHistoryEntry::encode(
        3,
        requester(),
        &hub_core::dm_history::DecodedDmHistoryEntry::AppUpdate(
            hub_core::dm_history::DmHistoryAppUpdate::new(
                requester(),
                hub_core::ids::DeviceId::from_bytes([0x33; 32]),
                until_ms() - 1_000,
                &update,
            )
            .unwrap(),
        ),
    )
    .unwrap()
}

fn frames() -> [DmHistoryShareFrame; 4] {
    [
        DmHistoryShareFrame::hello(GRANT_ID, &hello()).unwrap(),
        DmHistoryShareFrame::want(GRANT_ID, &want()).unwrap(),
        DmHistoryShareFrame::page(GRANT_ID, &page()).unwrap(),
        DmHistoryShareFrame::close(GRANT_ID, &close()).unwrap(),
    ]
}

fn vectors() -> BTreeMap<&'static str, Vec<u8>> {
    let mut vectors = BTreeMap::new();
    let mut add = |name: &'static str, bytes: Vec<u8>| {
        assert!(vectors.insert(name, bytes).is_none(), "duplicate {name}");
    };
    add(
        "DM_HISTORY_SHARE_REQUEST",
        encode_canonical_body(&request()).unwrap(),
    );
    add(
        "DM_HISTORY_SHARE_GRANT_UNSIGNED",
        encode_canonical_body(&grant_unsigned()).unwrap(),
    );
    add(
        "DM_HISTORY_SHARE_GRANT_SIGNED",
        encode_canonical_body(&signed_grant()).unwrap(),
    );
    add(
        "DM_HISTORY_SHARE_GRANT_PACKET",
        encode_canonical_body(&grant_packet()).unwrap(),
    );
    for (name, frame) in [
        "DM_HISTORY_SHARE_FRAME_HELLO",
        "DM_HISTORY_SHARE_FRAME_WANT",
        "DM_HISTORY_SHARE_FRAME_PAGE",
        "DM_HISTORY_SHARE_FRAME_CLOSE",
    ]
    .into_iter()
    .zip(frames())
    {
        add(name, encode_canonical_body(&frame).unwrap());
    }
    add(
        "DM_HISTORY_SHARE_FRAME_WANT_IN_APP",
        encode_canonical_body(
            &DmHistoryShareFrame::want(
                GRANT_ID,
                &DmHistoryShareWant {
                    after: Some(app_cursor()),
                    ..want()
                },
            )
            .unwrap(),
        )
        .unwrap(),
    );
    add(
        "DM_HISTORY_SHARE_FRAME_PAGE_APP_UPDATES",
        encode_canonical_body(
            &DmHistoryShareFrame::page(
                GRANT_ID,
                &DmHistorySharePage {
                    entries: BoundedVec::new(vec![app_update_entry()]).unwrap(),
                    next: Some(app_cursor()),
                    done: false,
                    ext: OpaqueExtensions::empty(),
                },
            )
            .unwrap(),
        )
        .unwrap(),
    );
    add(
        "DM_HISTORY_SHARE_DECISION_ENTRY",
        postcard::to_allocvec(&decision_entry()).unwrap(),
    );
    add(
        "DM_HISTORY_MESSAGE_FRIEND_COPY",
        encode_canonical_body(&message(Some(DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY))).unwrap(),
    );
    vectors
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    let mut vectors = BTreeMap::new();
    for line in input.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, hex) = line.split_once('=').expect("golden NAME=HEX line");
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        assert!(vectors.insert(name, bytes).is_none(), "duplicate {name}");
    }
    vectors
}

#[test]
fn golden_vectors() {
    assert_eq!(parse_vectors(VECTORS), vectors());
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_dm_history_share_vectors() {
    let mut output = String::new();
    output.push_str(
        "# #182 DM-history share golden vectors. Names and bytes are protocol contracts.\n",
    );
    for (name, bytes) in vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).expect("write requested golden output");
    } else {
        print!("{output}");
    }
}

#[test]
fn every_body_round_trips_and_fits_its_bound() {
    let request_bytes = encode_canonical_body(&request()).unwrap();
    assert!(request_bytes.len() <= DM_HISTORY_SHARE_REQUEST_BYTES);
    assert_eq!(
        decode_canonical_body::<DmHistoryShareRequest>(&request_bytes).unwrap(),
        request()
    );

    let unsigned_bytes = encode_canonical_body(&grant_unsigned()).unwrap();
    assert!(unsigned_bytes.len() <= DM_HISTORY_SHARE_GRANT_UNSIGNED_BYTES);
    assert_eq!(
        decode_canonical_body::<DmHistoryShareGrantUnsigned>(&unsigned_bytes).unwrap(),
        grant_unsigned()
    );

    let signed_bytes = encode_canonical_body(&signed_grant()).unwrap();
    assert!(signed_bytes.len() <= DM_HISTORY_SHARE_GRANT_BYTES);
    assert_eq!(
        decode_canonical_body::<SignedDmHistoryShareGrant>(&signed_bytes).unwrap(),
        signed_grant()
    );

    let packet_bytes = encode_canonical_body(&grant_packet()).unwrap();
    assert!(packet_bytes.len() <= DM_HISTORY_SHARE_GRANT_PACKET_BYTES);
    assert_eq!(
        decode_canonical_body::<DmHistoryShareGrantPacket>(&packet_bytes).unwrap(),
        grant_packet()
    );

    assert!(encode_canonical_body(&hello()).unwrap().len() <= DM_HISTORY_SHARE_HELLO_BYTES);
    assert!(encode_canonical_body(&want()).unwrap().len() <= DM_HISTORY_SHARE_WANT_BYTES);
    assert!(encode_canonical_body(&page()).unwrap().len() <= DM_HISTORY_SHARE_PAGE_BYTES);
    assert!(encode_canonical_body(&close()).unwrap().len() <= DM_HISTORY_SHARE_CLOSE_BYTES);
    assert!(encode_canonical_body(&decision()).unwrap().len() <= DM_HISTORY_SHARE_DECISION_BYTES);
    assert!(DM_HISTORY_ENTRY_PAYLOAD_BYTES >= decision_entry().payload.len());
    assert_eq!(
        max_body_bytes(MessageType::DmHistoryShare),
        DM_HISTORY_SHARE_FRAME_BYTES
    );

    for (index, frame) in frames().into_iter().enumerate() {
        let bytes = encode_canonical_body(&frame).unwrap();
        let decoded = decode_canonical_body::<DmHistoryShareFrame>(&bytes).unwrap();
        assert_eq!(decoded, frame, "frame {index}");
        assert!(bytes.len() <= DM_HISTORY_SHARE_FRAME_BYTES);
    }
}

/// A resume after a device switch sends `seq = u64::MAX`, so both cursor halves are full-width
/// varints; the largest region the body allows must still fit the WANT bound.
#[test]
fn a_want_with_the_largest_cursor_and_region_fits_its_bound() {
    assert_eq!(DM_HISTORY_SHARE_CURSOR_BYTES, 47);
    // One unknown even field: field 2, a 251-byte value. Its entries are 254 bytes and the
    // region prefix two more, exactly SMALL_EXTENSION_BYTES.
    let mut region = vec![0xfe, 0x01, 2, 0xfb, 0x01];
    region.extend([0xaa; 251]);
    assert_eq!(region.len(), SMALL_EXTENSION_BYTES);
    let ext: OpaqueExtensions = postcard::from_bytes(&region).unwrap();
    let want = DmHistoryShareWant {
        after: Some(DmHistoryShareCursor {
            created_at_ms: u64::MAX,
            seq: u64::MAX,
            app: Some(DmHistoryShareAppCursor {
                instance: [0xff; 16],
                after_serial: u64::MAX,
            }),
        }),
        max_entries: 64,
        ext,
    };

    let bytes = encode_canonical_body(&want).unwrap();
    assert!(bytes.len() <= DM_HISTORY_SHARE_WANT_BYTES);
    assert_eq!(
        decode_canonical_body::<DmHistoryShareWant>(&bytes).unwrap(),
        want
    );
}

#[test]
fn frame_payloads_are_their_kinds_body() {
    let frames = frames();
    assert_eq!(
        frames[0].payload().unwrap(),
        DmHistorySharePayload::Hello(Box::new(hello()))
    );
    assert_eq!(
        frames[1].payload().unwrap(),
        DmHistorySharePayload::Want(want())
    );
    assert_eq!(
        frames[2].payload().unwrap(),
        DmHistorySharePayload::Page(page())
    );
    assert_eq!(
        frames[3].payload().unwrap(),
        DmHistorySharePayload::Close(close())
    );

    let mut wrong = frames[1].clone();
    wrong.payload = frames[0].payload.clone();
    assert!(wrong.validate_shape().is_err());
}

#[test]
fn unknown_frame_kinds_keep_their_parity() {
    for (code, critical) in [(2_u16, false), (9_u16, true)] {
        let mut frame = frames()[0].clone();
        frame.kind = DmHistoryShareKind::from_code(code).unwrap();
        frame.payload = BoundedBytes::new(Vec::new()).unwrap();
        let error = frame.validate_shape().unwrap_err();
        let part = error.unknown_part().expect("unknown kind");
        assert_eq!(part, UnknownPart::Kind(code));
        assert_eq!(part.is_critical(), critical);

        // `encode_canonical_body` refuses an unknown frame, as it must; a peer receives the
        // bytes and reports the same unknown part from the decoder.
        let mut raw = postcard::to_allocvec(&frame).unwrap();
        assert_eq!(raw.pop(), Some(0), "empty region trailer");
        assert!(matches!(
            decode_canonical_body::<DmHistoryShareFrame>(&raw),
            Err(CanonicalWireError::Unknown(part)) if part == UnknownPart::Kind(code)
        ));
    }
}

#[test]
fn unknown_close_code_decodes_and_reads_as_retry_later() {
    let mut close = close();
    close.code = DmHistoryShareCloseCode::from_code(9).unwrap();
    let bytes = encode_canonical_body(&close).unwrap();
    let decoded = decode_canonical_body::<DmHistoryShareClose>(&bytes).unwrap();
    assert_eq!(decoded.code.code(), 9);
    assert!(!decoded.code.is_known());
    assert_eq!(decoded.code, DmHistoryShareCloseCode::from_code(9).unwrap());
}

#[test]
fn a_share_decision_entry_is_an_even_known_kind() {
    let entry = decision_entry();
    assert_eq!(entry.kind, DmHistoryEntryKind::SHARE_DECISION);
    assert_eq!(entry.kind.code() % 2, 0);
    entry.validate_shape().unwrap();
    assert_eq!(
        entry.decode().unwrap(),
        hub_core::dm_history::DecodedDmHistoryEntry::ShareDecision(decision())
    );

    let bytes = postcard::to_allocvec(&entry).unwrap();
    let decoded: DmHistoryEntry = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, entry);
}

#[test]
fn a_grant_shape_is_checked() {
    grant_unsigned().validate_shape().unwrap();

    let mut same_account = grant_unsigned();
    same_account.requester_account_id = same_account.owner_account_id;
    assert_eq!(
        same_account.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidAccounts)
    );

    let mut zero_generation = grant_unsigned();
    zero_generation.signer_device_generation = 0;
    assert_eq!(
        zero_generation.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidGeneration)
    );

    let mut backwards = grant_unsigned();
    backwards.since_ms = backwards.until_ms;
    assert_eq!(
        backwards.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidRange)
    );

    let mut wrong_lifetime = grant_unsigned();
    wrong_lifetime.expires_at_ms += 1;
    assert_eq!(
        wrong_lifetime.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidLifetime)
    );

    let mut zero_id = grant_unsigned();
    zero_id.grant_id = [0; 16];
    assert_eq!(
        zero_id.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidGrant)
    );
}

#[test]
fn a_request_range_is_checked() {
    request().validate_shape().unwrap();
    for days in [0, 1, 3_650] {
        let mut value = request();
        value.days = days;
        value.validate_shape().unwrap();
    }
    let mut too_long = request();
    too_long.days = 3_651;
    assert_eq!(
        too_long.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidDays)
    );
    let mut zero_id = request();
    zero_id.request_id = [0; 16];
    assert_eq!(
        zero_id.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidRequestId)
    );
}

#[test]
fn a_page_cursor_and_done_agree() {
    page().validate_shape().unwrap();

    let mut done_with_cursor = page();
    done_with_cursor.done = true;
    assert_eq!(
        done_with_cursor.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidCursor)
    );

    let mut pending_without_cursor = page();
    pending_without_cursor.next = None;
    assert_eq!(
        pending_without_cursor.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidCursor)
    );

    let mut empty_want = want();
    empty_want.max_entries = 0;
    assert_eq!(
        empty_want.validate_shape(),
        Err(DmHistoryShareShapeError::InvalidMaxEntries)
    );
}

#[test]
fn a_message_without_origin_encodes_as_before() {
    let without_origin = message(None);
    let with_origin = message(Some(DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY));
    assert!(!without_origin.is_friend_copy());
    assert!(with_origin.is_friend_copy());

    let without = encode_canonical_body(&without_origin).unwrap();
    let with = encode_canonical_body(&with_origin).unwrap();
    assert_eq!(
        without.len() + 4,
        with.len(),
        "one region field adds four bytes"
    );
    assert_eq!(
        without.as_slice(),
        &with[..without.len()],
        "the body before the region is unchanged"
    );
}

#[derive(Serialize, Deserialize)]
struct LegacyDmHistoryMessage {
    direction: ActivityDirection,
    delivery_id: DeliveryId,
    packet_id: PacketId,
    created_at_ms: u64,
    content_type: ContentType,
    body: DmHistoryMessageBody,
    ext: OpaqueExtensions,
}

#[test]
fn an_older_reader_keeps_origin_and_reencodes_it() {
    let bytes = encode_canonical_body(&message(Some(DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY))).unwrap();
    let legacy: LegacyDmHistoryMessage = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(legacy.ext.unknown.len(), 1);
    assert_eq!(legacy.ext.unknown.iter().next().unwrap().0, 2);
    assert_eq!(postcard::to_allocvec(&legacy).unwrap(), bytes);

    let decoded = decode_canonical_body::<DmHistoryMessage>(&bytes).unwrap();
    assert_eq!(
        decoded.ext.origin,
        Some(DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY)
    );
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
}

/// Yapps lane 2: a page cursor moves on when it reaches an older message, or goes further into
/// the same app's updates, or leaves that app done; never back, and never into another app.
#[test]
fn an_app_cursor_moves_only_forward() {
    let message = cursor();
    let older = DmHistoryShareCursor {
        seq: message.seq - 1,
        ..message
    };
    let at = |instance: u8, after_serial: u64| DmHistoryShareCursor {
        app: Some(DmHistoryShareAppCursor {
            instance: [instance; 16],
            after_serial,
        }),
        ..message
    };
    assert!(older.moves_past(message));
    assert!(older.moves_past(at(1, 5)));
    assert!(at(1, 6).moves_past(at(1, 5)));
    assert!(message.moves_past(at(1, 5)), "the app's updates done");
    assert!(!at(1, 5).moves_past(at(1, 5)));
    assert!(!at(1, 4).moves_past(at(1, 5)));
    assert!(!at(2, 9).moves_past(at(1, 5)), "another app is no progress");
    assert!(
        !at(1, 0).moves_past(message),
        "never back into a finished message"
    );
    assert!(!message.moves_past(message));
}

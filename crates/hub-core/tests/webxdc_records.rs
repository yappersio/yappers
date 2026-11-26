//! Yapps 0.0.2 app records (contract 4.3) and instance-message fields (4.2): golden bytes,
//! bounds and shape refusals. Every body is frozen at the tag.

use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, ContentId, DeviceId, RoomChannelId, RoomOperationId},
    room_app_controls::RoomChannelAppFlags,
    webxdc_records::{
        APP_HOST_KEY_WRAPS, APP_REQUEST_SEALED_BYTES, APP_RESPONSE_JOURNAL_BYTES,
        APP_RESPONSE_REPLY_BYTES, APP_SEQUENCE_ENTRIES, AppCarry, AppCarryRef, AppCheckpoint,
        AppCommandRef, AppHostKey, AppHostKeyWrap, AppModeMeta, AppRequest, AppResponse,
        AppResultRef, AppSequence, AppSequenceEntry,
    },
    wire::WireVersion,
};

fn op(byte: u8) -> RoomOperationId {
    RoomOperationId::from_bytes([byte; 32])
}

fn request() -> AppRequest {
    AppRequest {
        version: WireVersion::new(),
        instance: op(1),
        request_id: [2; 16],
        reply_key: [3; 32],
        sealed: BoundedBytes::new(vec![4; 5]).unwrap(),
        ext: Default::default(),
    }
}

fn response() -> AppResponse {
    AppResponse {
        version: WireVersion::new(),
        instance: op(1),
        request_id: [2; 16],
        reply: BoundedBytes::new(vec![5; 3]).unwrap(),
        journal: BoundedBytes::new(vec![6; 2]).unwrap(),
        ext: Default::default(),
    }
}

fn host_key() -> AppHostKey {
    AppHostKey {
        version: WireVersion::new(),
        instance: op(1),
        host_key: [7; 32],
        wraps: BoundedVec::new(vec![AppHostKeyWrap {
            account: AccountId::from_bytes([8; 32]),
            device: DeviceId::from_bytes([9; 32]),
            sealed_secret: BoundedBytes::new(vec![10; 4]).unwrap(),
        }])
        .unwrap(),
        ext: Default::default(),
    }
}

fn sequence() -> AppSequence {
    AppSequence {
        version: WireVersion::new(),
        instance: op(1),
        first_index: 1,
        previous: [0; 32],
        entries: BoundedVec::new(vec![AppSequenceEntry {
            update: op(11),
            verdict: 1,
            result: BoundedString::new("ok".to_owned()).unwrap(),
        }])
        .unwrap(),
        state_hash: [12; 32],
        ext: Default::default(),
    }
}

fn checkpoint() -> AppCheckpoint {
    AppCheckpoint {
        version: WireVersion::new(),
        instance: op(1),
        index: 3,
        chain: [13; 32],
        state: AppCarry {
            message: op(14),
            hash: [15; 32],
            size: 200,
        },
        ext: Default::default(),
    }
}

fn bytes(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

#[test]
fn the_five_app_records_have_exact_golden_bytes() {
    let request_bytes = bytes(&[&[1], &[1; 32], &[2; 16], &[3; 32], &[5], &[4; 5]]);
    let response_bytes = bytes(&[&[1], &[1; 32], &[2; 16], &[3], &[5; 3], &[2], &[6; 2]]);
    let host_key_bytes = bytes(&[
        &[1],
        &[1; 32],
        &[7; 32],
        &[1],
        &[8; 32],
        &[9; 32],
        &[4],
        &[10; 4],
    ]);
    let sequence_bytes = bytes(&[
        &[1],
        &[1; 32],
        &[1],
        &[0; 32],
        &[1],
        &[11; 32],
        &[1],
        &[2],
        b"ok",
        &[12; 32],
    ]);
    let checkpoint_bytes = bytes(&[
        &[1],
        &[1; 32],
        &[3],
        &[13; 32],
        &[14; 32],
        &[15; 32],
        &[0xc8, 0x01],
    ]);
    assert_eq!(encode_canonical_body(&request()).unwrap(), request_bytes);
    assert_eq!(encode_canonical_body(&response()).unwrap(), response_bytes);
    assert_eq!(encode_canonical_body(&host_key()).unwrap(), host_key_bytes);
    assert_eq!(encode_canonical_body(&sequence()).unwrap(), sequence_bytes);
    assert_eq!(
        encode_canonical_body(&checkpoint()).unwrap(),
        checkpoint_bytes
    );
    assert_eq!(
        decode_canonical_body::<AppRequest>(&request_bytes).unwrap(),
        request()
    );
    assert_eq!(
        decode_canonical_body::<AppResponse>(&response_bytes).unwrap(),
        response()
    );
    assert_eq!(
        decode_canonical_body::<AppHostKey>(&host_key_bytes).unwrap(),
        host_key()
    );
    assert_eq!(
        decode_canonical_body::<AppSequence>(&sequence_bytes).unwrap(),
        sequence()
    );
    assert_eq!(
        decode_canonical_body::<AppCheckpoint>(&checkpoint_bytes).unwrap(),
        checkpoint()
    );
}

/// Each record at its bounds still encodes: the maximal one fits one channel object.
#[test]
fn maximal_app_records_encode() {
    let mut request = request();
    request.sealed = BoundedBytes::new(vec![4; APP_REQUEST_SEALED_BYTES]).unwrap();
    encode_canonical_body(&request).unwrap();
    let mut response = response();
    response.reply = BoundedBytes::new(vec![5; APP_RESPONSE_REPLY_BYTES]).unwrap();
    response.journal = BoundedBytes::new(vec![6; APP_RESPONSE_JOURNAL_BYTES]).unwrap();
    encode_canonical_body(&response).unwrap();
    let mut keys = host_key();
    keys.wraps = BoundedVec::new(
        (0..APP_HOST_KEY_WRAPS)
            .map(|index| AppHostKeyWrap {
                account: AccountId::from_bytes([8; 32]),
                device: DeviceId::from_bytes({
                    let mut device = [9; 32];
                    device[..2].copy_from_slice(&(index as u16).to_be_bytes());
                    device
                }),
                sealed_secret: BoundedBytes::new(vec![10; 96]).unwrap(),
            })
            .collect(),
    )
    .unwrap();
    encode_canonical_body(&keys).unwrap();
    let mut order = sequence();
    order.entries = BoundedVec::new(
        (0..APP_SEQUENCE_ENTRIES)
            .map(|index| AppSequenceEntry {
                update: op(100 + index as u8),
                verdict: 0,
                result: BoundedString::new("r".repeat(280)).unwrap(),
            })
            .collect(),
    )
    .unwrap();
    order.first_index = u64::MAX - 64;
    order.previous = [1; 32];
    encode_canonical_body(&order).unwrap();
}

#[test]
fn malformed_app_records_are_refused() {
    let mut zero = request();
    zero.request_id = [0; 16];
    assert!(encode_canonical_body(&zero).is_err());
    let mut empty = response();
    empty.reply = BoundedBytes::new(Vec::new()).unwrap();
    assert!(encode_canonical_body(&empty).is_err());
    let mut twice = host_key();
    let wrap = twice.wraps.as_slice()[0].clone();
    twice.wraps = BoundedVec::new(vec![wrap.clone(), wrap]).unwrap();
    assert!(encode_canonical_body(&twice).is_err());
    // The first sequence record has no predecessor; every later one names it.
    let mut orphan = sequence();
    orphan.first_index = 2;
    assert!(encode_canonical_body(&orphan).is_err());
    orphan.previous = [1; 32];
    assert!(encode_canonical_body(&orphan).is_ok());
    let mut first = sequence();
    first.previous = [1; 32];
    assert!(encode_canonical_body(&first).is_err());
    let mut repeated = sequence();
    let entry = repeated.entries.as_slice()[0].clone();
    repeated.entries = BoundedVec::new(vec![entry.clone(), entry]).unwrap();
    assert!(encode_canonical_body(&repeated).is_err());
    let mut at_zero = checkpoint();
    at_zero.index = 0;
    assert!(encode_canonical_body(&at_zero).is_err());
}

#[test]
fn instance_mode_and_carry_fields_validate_their_shape() {
    let host = AppModeMeta {
        flags: RoomChannelAppFlags::HOST,
        host_key: Some([1; 32]),
    };
    assert!(host.validate_shape().is_ok());
    for bad in [
        AppModeMeta {
            flags: RoomChannelAppFlags::LEDGER,
            host_key: Some([1; 32]),
        },
        AppModeMeta {
            flags: RoomChannelAppFlags::OFF,
            host_key: Some([1; 32]),
        },
        AppModeMeta {
            flags: RoomChannelAppFlags::HOST,
            host_key: Some([0; 32]),
        },
    ] {
        assert!(bad.validate_shape().is_err(), "{bad:?}");
    }
    // A future bit is kept, and says the instance needs a newer Yappers.
    let future = AppModeMeta {
        flags: RoomChannelAppFlags::from_bits(0x80),
        host_key: None,
    };
    assert!(future.validate_shape().is_ok());
    assert!(!future.is_known());
    let carry = AppCarryRef {
        content_id: ContentId::from_bytes([1; 32]),
        hash: [2; 32],
        size: 10,
    };
    assert!(carry.validate_shape().is_ok());
    assert!(
        AppCarryRef {
            size: hub_core::webxdc_records::APP_CARRY_MAX_BYTES + 1,
            ..carry
        }
        .validate_shape()
        .is_err()
    );
    let command = AppCommandRef {
        channel: RoomChannelId::from_bytes([1; 32]),
        update: op(2),
    };
    assert!(command.validate_shape().is_ok());
    let result = AppResultRef {
        channel: RoomChannelId::from_bytes([1; 32]),
        update: op(2),
        index: 0,
        accepted: true,
    };
    assert!(result.validate_shape().is_err());
    assert!(AppResultRef { index: 1, ..result }.validate_shape().is_ok());
}

//! P-ACCOUNT-LOG AL4: golden bytes of the account checkpoint, its current-set digest, its
//! shape rules and its extension region.

#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::collections::BTreeSet;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    domain::{
        ACCOUNT_CHECKPOINT_EXT_RETIRED, AccountCheckpoint, AccountCheckpointCoveredHead,
        AccountCheckpointProofOnlyHeads, AccountOperationPayload,
        derive_account_checkpoint_current_digest,
    },
    ids::{DeviceId, OperationId},
    limits::{
        ACCOUNT_CHECKPOINT_BODY_BYTES, ACCOUNT_CHECKPOINT_BYTES, ACCOUNT_CHECKPOINT_COVERED_HEADS,
        ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES, ACCOUNT_CHECKPOINT_RETIRED_HEADS,
        SMALL_EXTENSION_BYTES,
    },
    wire::{AccountOperationKind, WireVersion},
};

/// The digest of the empty current set.
const EMPTY_DIGEST: [u8; 32] = [
    0xf3, 0x00, 0x9e, 0x7e, 0x39, 0x89, 0x9a, 0x82, 0xb1, 0x92, 0x79, 0x61, 0xed, 0x7d, 0x57, 0xed,
    0x95, 0xe3, 0x37, 0x1b, 0x6d, 0x85, 0x12, 0xce, 0xea, 0x33, 0xca, 0xf4, 0xc6, 0xce, 0xe2, 0x33,
];

/// The digest of the current set `{[1; 32], [2; 32]}`.
const TWO_DIGEST: [u8; 32] = [
    0x23, 0x9e, 0x72, 0xcb, 0xce, 0xee, 0xb1, 0xef, 0x65, 0xae, 0x43, 0xcc, 0x1e, 0x35, 0x48, 0x90,
    0xb4, 0x86, 0x3c, 0x45, 0x06, 0xcb, 0xa0, 0xd3, 0x2e, 0xaa, 0x92, 0x6a, 0x54, 0x3d, 0x86, 0xc7,
];

fn head(device: u8, generation: u32, seq: u64, operation: u8) -> AccountCheckpointCoveredHead {
    AccountCheckpointCoveredHead {
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: generation,
        source_seq: seq,
        operation_id: OperationId::from_bytes([operation; 32]),
    }
}

/// The first checkpoint of one selector: no previous, no current operation.
fn first() -> AccountCheckpoint {
    checkpoint(None, vec![head(3, 1, 5, 4)], 0, EMPTY_DIGEST)
}

fn checkpoint(
    previous: Option<OperationId>,
    covered: Vec<AccountCheckpointCoveredHead>,
    current_count: u64,
    current_digest: [u8; 32],
) -> AccountCheckpoint {
    AccountCheckpoint {
        version: WireVersion::new(),
        previous,
        covered: BoundedVec::new(covered).unwrap(),
        current_count,
        current_digest,
        ext: Default::default(),
    }
}

/// A covered head as encoded: device, generation and sequence varints, operation.
fn head_bytes(device: u8, generation: &[u8], seq: &[u8], operation: u8) -> Vec<u8> {
    let mut bytes = vec![device; 32];
    bytes.extend_from_slice(generation);
    bytes.extend_from_slice(seq);
    bytes.extend([operation; 32]);
    bytes
}

#[test]
fn current_set_digest_is_pinned() {
    assert_eq!(
        derive_account_checkpoint_current_digest(&BTreeSet::new()),
        EMPTY_DIGEST
    );
    let current = BTreeSet::from([
        OperationId::from_bytes([2; 32]),
        OperationId::from_bytes([1; 32]),
    ]);
    assert_eq!(
        derive_account_checkpoint_current_digest(&current),
        TWO_DIGEST
    );
}

#[test]
fn first_checkpoint_has_golden_bytes() {
    let value = first();
    // Version, no previous, one covered head, no current operation, the digest; no region.
    let mut golden = vec![0x01, 0x00, 0x01];
    golden.extend(head_bytes(3, &[0x01], &[0x05], 4));
    golden.push(0x00);
    golden.extend(EMPTY_DIGEST);

    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(encoded, golden);
    assert_eq!(
        decode_canonical_body::<AccountCheckpoint>(&golden).unwrap(),
        value
    );
}

#[test]
fn checkpoint_with_previous_has_golden_bytes() {
    let value = checkpoint(
        Some(OperationId::from_bytes([9; 32])),
        vec![head(3, 1, 300, 4), head(3, 2, 1, 5), head(7, 1, 2, 6)],
        2,
        TWO_DIGEST,
    );
    let mut golden = vec![0x01, 0x01];
    golden.extend([9; 32]);
    golden.push(0x03);
    golden.extend(head_bytes(3, &[0x01], &[0xac, 0x02], 4));
    golden.extend(head_bytes(3, &[0x02], &[0x01], 5));
    golden.extend(head_bytes(7, &[0x01], &[0x02], 6));
    golden.push(0x02);
    golden.extend(TWO_DIGEST);

    assert_eq!(encode_canonical_body(&value).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<AccountCheckpoint>(&golden).unwrap(),
        value
    );
    assert_eq!(
        value.covered_head(DeviceId::from_bytes([3; 32]), 2),
        Some(&head(3, 2, 1, 5))
    );
    assert_eq!(value.covered_head(DeviceId::from_bytes([7; 32]), 2), None);
}

#[test]
fn checkpoint_of_512_covered_heads_fills_its_core_bound() {
    let covered = (0..ACCOUNT_CHECKPOINT_COVERED_HEADS)
        .map(|index| AccountCheckpointCoveredHead {
            device_id: DeviceId::from_bytes([u8::try_from(index / 2).unwrap(); 32]),
            device_generation: u32::MAX - 1 + u32::try_from(index % 2).unwrap(),
            source_seq: u64::MAX,
            operation_id: OperationId::from_bytes([0xee; 32]),
        })
        .collect::<Vec<_>>();
    let value = checkpoint(
        Some(OperationId::from_bytes([1; 32])),
        covered.clone(),
        u64::MAX,
        TWO_DIGEST,
    );
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(encoded.len(), ACCOUNT_CHECKPOINT_BYTES);
    // Version, previous, the two-byte length 512, then the first head.
    let mut prefix = vec![0x01, 0x01];
    prefix.extend([1; 32]);
    prefix.extend([0x80, 0x04]);
    assert_eq!(encoded[..36], prefix);
    assert_eq!(
        decode_canonical_body::<AccountCheckpoint>(&encoded).unwrap(),
        value
    );

    let mut too_many = covered;
    too_many.push(head(0xff, 1, 1, 1));
    assert!(BoundedVec::<_, ACCOUNT_CHECKPOINT_COVERED_HEADS>::new(too_many).is_err());
}

/// ap5-covered-lifetime.md: 512 heads fit the account operation body with the extension region;
/// the whole-body bound stays 40,782 bytes with the retired list (H22).
#[test]
fn the_covered_cap_and_its_extension_region_fit_an_account_operation_body() {
    assert_eq!(ACCOUNT_CHECKPOINT_COVERED_HEADS, 512);
    assert_eq!(ACCOUNT_CHECKPOINT_RETIRED_HEADS, 512);
    assert_eq!(ACCOUNT_CHECKPOINT_BYTES, 40_526);
    assert_eq!(ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES, 64);
    // The proof-only bitmap (field 1, its length prefix and one bit per head) still fits the
    // region a full core leaves.
    const _: () = assert!(2 + ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES <= SMALL_EXTENSION_BYTES);
    assert_eq!(
        ACCOUNT_CHECKPOINT_BODY_BYTES, 40_782,
        "the checkpoint and its whole region fit the 49,152-byte body"
    );
    assert_eq!(
        ACCOUNT_CHECKPOINT_BYTES + SMALL_EXTENSION_BYTES,
        ACCOUNT_CHECKPOINT_BODY_BYTES
    );
}

/// A worst-case head of selector `index`: every varint at its widest.
fn wide_head(index: usize) -> AccountCheckpointCoveredHead {
    let mut device = [0_u8; 32];
    device[..2].copy_from_slice(&u16::try_from(index).unwrap().to_be_bytes());
    AccountCheckpointCoveredHead {
        device_id: DeviceId::from_bytes(device),
        device_generation: u32::MAX,
        source_seq: u64::MAX,
        operation_id: OperationId::from_bytes([0xee; 32]),
    }
}

/// H22: 512 retired heads beside one covered head fit the unchanged body bound; covered and
/// retired heads share it, so a body past it is refused.
#[test]
fn a_full_retired_list_beside_a_live_writer_fits_the_body_bound() {
    let retired: Vec<_> = (0..ACCOUNT_CHECKPOINT_RETIRED_HEADS)
        .map(wide_head)
        .collect();
    let mut value = checkpoint(
        Some(OperationId::from_bytes([1; 32])),
        vec![wide_head(0xffff)],
        u64::MAX,
        TWO_DIGEST,
    );
    value.ext.retired = Some(BoundedVec::new(retired.clone()).unwrap());
    let encoded = encode_canonical_body(&value).unwrap();
    assert!(encoded.len() <= ACCOUNT_CHECKPOINT_BODY_BYTES);
    assert_eq!(
        decode_canonical_body::<AccountCheckpoint>(&encoded).unwrap(),
        value
    );

    let mut too_many = retired;
    too_many.push(wide_head(ACCOUNT_CHECKPOINT_RETIRED_HEADS));
    assert!(BoundedVec::<_, ACCOUNT_CHECKPOINT_RETIRED_HEADS>::new(too_many).is_err());

    // Ten covered heads beside a full retired list pass the body bound and are refused.
    value.covered = BoundedVec::new((0x1000..0x100a).map(wide_head).collect()).unwrap();
    assert!(matches!(
        encode_canonical_body(&value),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

#[test]
fn retired_heads_must_be_sorted_unique_nonzero_and_not_covered() {
    for retired in [
        Vec::new(),
        vec![head(7, 1, 1, 1), head(5, 1, 1, 1)],
        vec![head(5, 1, 1, 1), head(5, 1, 2, 2)],
        vec![head(5, 0, 1, 1)],
        vec![head(5, 1, 0, 1)],
        // `first()` covers device 3 generation 1.
        vec![head(3, 1, 5, 4)],
    ] {
        let mut value = first();
        value.ext.retired = Some(BoundedVec::new(retired).unwrap());
        assert!(matches!(
            encode_canonical_body(&value),
            Err(CanonicalWireError::InvalidShape { .. })
        ));
    }
}

#[test]
fn covered_heads_must_be_sorted_unique_and_nonzero() {
    for covered in [
        Vec::new(),
        vec![head(7, 1, 1, 1), head(3, 1, 1, 1)],
        vec![head(3, 1, 1, 1), head(3, 1, 2, 2)],
        vec![head(3, 0, 1, 1)],
        vec![head(3, 1, 0, 1)],
    ] {
        assert!(matches!(
            encode_canonical_body(&checkpoint(None, covered, 0, EMPTY_DIGEST)),
            Err(CanonicalWireError::InvalidShape { .. })
        ));
    }
}

#[test]
fn checkpoint_region_keeps_ignorable_fields_and_refuses_critical_ones() {
    let mut base = encode_canonical_body(&first()).unwrap();
    let mut with_field = base.clone();
    // A region of one ignorable field 2 holding 0xaa.
    with_field.extend([0x03, 0x02, 0x01, 0xaa]);
    let read = decode_canonical_body::<AccountCheckpoint>(&with_field).unwrap();
    assert_eq!(
        read.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(2, [0xaa].as_slice())]
    );
    assert_eq!(encode_canonical_body(&read).unwrap(), with_field);

    // A critical field 5, which this build does not know, makes the checkpoint unknown to this
    // build, never malformed.
    base.extend([0x03, 0x05, 0x01, 0xaa]);
    assert!(matches!(
        decode_canonical_body::<AccountCheckpoint>(&base),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));
}

/// H22: field 3 lists the retired selectors. It stays odd, so a build that does not know it
/// refuses the checkpoint as unknown; this build reads it, and an unknown critical field (5)
/// is still unknown rather than malformed.
#[test]
fn the_retired_field_round_trips_and_stays_critical() {
    assert_eq!(ACCOUNT_CHECKPOINT_EXT_RETIRED, 3);
    assert_eq!(ACCOUNT_CHECKPOINT_EXT_RETIRED % 2, 1, "critical");

    let mut value = first();
    value.ext.retired = Some(BoundedVec::new(vec![head(5, 2, 7, 8)]).unwrap());
    let encoded = encode_canonical_body(&value).unwrap();
    // The core of `first()`, then the region: its length, field 3, the value length, and the
    // value: a one-head list.
    // An empty region is absent from the encoding, so the region follows the digest directly.
    let mut golden = encode_canonical_body(&first()).unwrap();
    let mut field = vec![0x01];
    field.extend(head_bytes(5, &[0x02], &[0x07], 8));
    let mut entries = vec![u8::try_from(ACCOUNT_CHECKPOINT_EXT_RETIRED).unwrap()];
    entries.push(u8::try_from(field.len()).unwrap());
    entries.extend(field);
    golden.push(u8::try_from(entries.len()).unwrap());
    golden.extend(entries);
    assert_eq!(encoded, golden);
    let decoded = decode_canonical_body::<AccountCheckpoint>(&encoded).unwrap();
    assert_eq!(decoded, value);
    assert!(decoded.ext.unknown.is_empty());
    assert_eq!(
        decoded.retired_head(DeviceId::from_bytes([5; 32]), 2),
        Some(&head(5, 2, 7, 8))
    );
    assert_eq!(decoded.retired_head(DeviceId::from_bytes([3; 32]), 1), None);

    // A field-3 entry that is not a retired list is malformed, not unknown.
    let mut malformed = encode_canonical_body(&first()).unwrap();
    malformed.extend([0x02, 0x03, 0x00]);
    assert!(matches!(
        decode_canonical_body::<AccountCheckpoint>(&malformed),
        Err(error) if !matches!(error, CanonicalWireError::Unknown(_))
    ));

    let mut carrying = encode_canonical_body(&first()).unwrap();
    carrying.extend([0x02, 0x05, 0x00]);
    assert!(matches!(
        decode_canonical_body::<AccountCheckpoint>(&carrying),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));
}

/// Rule H (AP-5): a checkpoint whose third covered head is carried as proof only.
fn proof_only_checkpoint() -> AccountCheckpoint {
    let mut value = checkpoint(
        Some(OperationId::from_bytes([9; 32])),
        vec![head(3, 1, 300, 4), head(3, 2, 1, 5), head(7, 1, 2, 6)],
        2,
        TWO_DIGEST,
    );
    let mut proof_only = AccountCheckpointProofOnlyHeads::default();
    assert!(proof_only.mark(2));
    value.ext.proof_only = Some(proof_only);
    value
}

#[test]
fn proof_only_bitmap_round_trips_and_refuses_bits_past_the_covered_heads() {
    let mut value = checkpoint(
        None,
        vec![head(3, 1, 1, 4), head(3, 2, 1, 5), head(7, 1, 1, 6)],
        0,
        EMPTY_DIGEST,
    );
    let mut proof_only = AccountCheckpointProofOnlyHeads::default();
    for index in [0, 2] {
        assert!(proof_only.mark(index));
    }
    assert!(proof_only.contains(0));
    assert!(!proof_only.contains(1));
    assert!(proof_only.contains(2));
    assert_eq!(proof_only.indexes(3).collect::<Vec<_>>(), vec![0, 2]);
    assert!(!proof_only.mark(ACCOUNT_CHECKPOINT_COVERED_HEADS));
    value.ext.proof_only = Some(proof_only);

    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<AccountCheckpoint>(&encoded).unwrap();
    assert_eq!(decoded, value);
    assert_eq!(
        decoded
            .ext
            .proof_only
            .unwrap()
            .indexes(3)
            .collect::<Vec<_>>(),
        vec![0, 2]
    );

    let mut every_head = AccountCheckpointProofOnlyHeads::default();
    assert!(every_head.mark(ACCOUNT_CHECKPOINT_COVERED_HEADS - 1));
    assert!(every_head.contains(ACCOUNT_CHECKPOINT_COVERED_HEADS - 1));
    assert_eq!(
        every_head
            .indexes(ACCOUNT_CHECKPOINT_COVERED_HEADS)
            .collect::<Vec<_>>(),
        vec![ACCOUNT_CHECKPOINT_COVERED_HEADS - 1]
    );

    let mut out_of_range = value;
    let mut bad = AccountCheckpointProofOnlyHeads::default();
    assert!(bad.mark(3));
    out_of_range.ext.proof_only = Some(bad);
    assert!(matches!(
        encode_canonical_body(&out_of_range),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    // None and an all-zero bitmap are one meaning, so a present one must mark a head.
    let mut all_zero = checkpoint(
        None,
        vec![head(3, 1, 1, 4), head(3, 2, 1, 5), head(7, 1, 1, 6)],
        0,
        EMPTY_DIGEST,
    );
    all_zero.ext.proof_only = Some(AccountCheckpointProofOnlyHeads::default());
    assert!(matches!(
        encode_canonical_body(&all_zero),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn checkpoint_body_with_proof_only_has_checked_in_golden_bytes() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/wire-protocol/account-checkpoint-vectors.txt"
    );
    let input = std::fs::read_to_string(path).unwrap();
    let mut lines = input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let line = lines.next().unwrap();
    assert!(lines.next().is_none(), "one account checkpoint vector");
    let (name, hex) = line.split_once('=').unwrap();
    assert_eq!(name, "checkpoint-proof-only");
    assert_eq!(hex.len() % 2, 0);
    let golden: Vec<u8> = hex
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    let value = proof_only_checkpoint();
    assert_eq!(encode_canonical_body(&value).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<AccountCheckpoint>(&golden).unwrap(),
        value
    );
}

#[test]
#[ignore = "manual account checkpoint fixture regeneration"]
fn print_account_checkpoint_vectors() {
    let value = proof_only_checkpoint();
    let mut output = String::from("# Hub account checkpoint vectors.\n");
    output.push_str("checkpoint-proof-only=");
    for byte in encode_canonical_body(&value).unwrap() {
        output.push_str(&format!("{byte:02x}"));
    }
    output.push('\n');
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

#[test]
fn checkpoint_rides_the_account_operation_payload_and_an_older_reader_stores_it_as_unknown() {
    let body = encode_canonical_body(&first()).unwrap();
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::ACCOUNT_CHECKPOINT,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        operation_body: BoundedBytes::new(body).unwrap(),
    };
    let mut encoded = encode_canonical_body(&payload).unwrap();
    assert_eq!(encoded[1], 17);
    assert_eq!(
        decode_canonical_body::<AccountOperationPayload>(&encoded).unwrap(),
        payload
    );
    // A build that does not know the kind yet reads the same bytes as an unknown kind.
    encoded[1] = 127;
    assert!(matches!(
        decode_canonical_body::<AccountOperationPayload>(&encoded),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(127)))
    ));
}

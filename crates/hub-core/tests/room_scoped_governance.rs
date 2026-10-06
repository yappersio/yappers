use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, ChainRef, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    limits::{
        GOVERNANCE_HEADER_BODY_BYTES, GOVERNANCE_NAMED_IDS, SUBJECT_CLOCK_BYTES,
        SUBJECT_CLOCK_ENTRIES, SUBJECT_KEY_BYTES, SUBJECT_WRITE_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomScopedControlAction, RoomSpaceArchivedAction,
    },
    room_scoped_governance::*,
    wire::WireVersion,
};

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../../testdata/wire-v1/room-scoped-governance-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
        .collect()
}

fn fid(fill: u8) -> [u8; 32] {
    [fill; 32]
}

fn chain_ref_id_body() -> RoomScopedChainRefIdBody {
    RoomScopedChainRefIdBody {
        version: WireVersion::new(),
        scope: RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: RoomId::from_bytes(fid(0x71)),
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        },
        account_id: AccountId::from_bytes(fid(0x72)),
        device_id: DeviceId::from_bytes(fid(0x73)),
        device_generation: 4,
    }
}

fn sk_member() -> SubjectKey {
    SubjectKey::Member(AccountId::from_bytes(fid(0x81)))
}

fn sk_access_member() -> SubjectKey {
    SubjectKey::Access {
        channel_id: RoomChannelId::from_bytes(fid(0x82)),
        grantee: RoomChannelAccessGrantee::Member {
            account_id: AccountId::from_bytes(fid(0x83)),
            membership_operation_id: RoomOperationId::from_bytes(fid(0x84)),
        },
    }
}

fn sk_admin() -> SubjectKey {
    SubjectKey::Admin(RoomOperationId::from_bytes(fid(0xb1)))
}

fn clock_small() -> SubjectClock {
    SubjectClock {
        entries: BoundedVec::new(vec![
            (ChainRef::from_bytes(fid(0x91)), 1),
            (ChainRef::from_bytes(fid(0x92)), 300),
        ])
        .unwrap(),
        truncated: false,
    }
}

fn clock_truncated() -> SubjectClock {
    SubjectClock {
        entries: BoundedVec::new(vec![(ChainRef::from_bytes(fid(0x93)), 5)]).unwrap(),
        truncated: true,
    }
}

fn write_small() -> SubjectWrite {
    SubjectWrite {
        subject: sk_member(),
        supersedes: BoundedVec::new(vec![RoomOperationId::from_bytes(fid(0xa2))]).unwrap(),
        clock: clock_small(),
    }
}

fn read_small() -> SubjectRead {
    SubjectRead {
        subject: sk_admin(),
        seen: BoundedVec::new(vec![
            RoomOperationId::from_bytes(fid(0xb2)),
            RoomOperationId::from_bytes(fid(0xb3)),
        ])
        .unwrap(),
        clock: clock_truncated(),
    }
}

fn header_minimal() -> GovernanceHeader {
    GovernanceHeader {
        writes: BoundedVec::new(vec![write_small()]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![RoomOperationId::from_bytes(fid(0xc1))]).unwrap(),
    }
}

fn action_space_archived() -> RoomScopedControlAction {
    RoomScopedControlAction::space_archived(&RoomSpaceArchivedAction {
        version: WireVersion::new(),
        ext: Default::default(),
    })
    .unwrap()
}

/// `count` entries with strictly ascending chain refs, each paired with the
/// maximum u64 varint -- the worst case a `SubjectClock` can encode.
fn filled_clock(count: usize, truncated: bool) -> SubjectClock {
    let entries = (0..count)
        .map(|index| {
            let mut chain = [0_u8; 32];
            chain[24..].copy_from_slice(&(index as u64).to_be_bytes());
            (ChainRef::from_bytes(chain), u64::MAX)
        })
        .collect();
    SubjectClock {
        entries: BoundedVec::new(entries).unwrap(),
        truncated,
    }
}

#[test]
fn chain_ref_derivation_matches_vector() {
    let body = chain_ref_id_body();
    assert_eq!(
        encode_canonical_body(&body).unwrap(),
        vector("chain_ref.id_body")
    );

    let chain_ref = derive_room_scoped_chain_ref(&body).unwrap();
    assert_eq!(chain_ref.as_ref(), vector("chain_ref.output").as_slice());
}

#[test]
fn subject_key_variants_match_vectors() {
    for (name, key) in [
        ("subject_key.space", SubjectKey::Space),
        ("subject_key.member", sk_member()),
        ("subject_key.access_member", sk_access_member()),
    ] {
        let encoded = encode_canonical_body(&key).unwrap();
        assert_eq!(encoded, vector(name));
        assert_eq!(
            decode_canonical_body::<SubjectKey>(&vector(name)).unwrap(),
            key
        );
    }
    // `Access { channel_id, grantee }` is `SubjectKey`'s largest variant.
    assert_eq!(vector("subject_key.access_member").len(), SUBJECT_KEY_BYTES);
}

#[test]
fn subject_clock_matches_vectors_small_and_truncated() {
    for (name, clock) in [
        ("clock.small", clock_small()),
        ("clock.truncated", clock_truncated()),
    ] {
        let encoded = encode_canonical_body(&clock).unwrap();
        assert_eq!(encoded, vector(name));
        assert_eq!(
            decode_canonical_body::<SubjectClock>(&vector(name)).unwrap(),
            clock
        );
    }
}

#[test]
fn subject_write_and_read_match_vectors() {
    assert_eq!(
        encode_canonical_body(&write_small()).unwrap(),
        vector("write.small")
    );
    assert_eq!(
        decode_canonical_body::<SubjectWrite>(&vector("write.small")).unwrap(),
        write_small()
    );
    assert_eq!(
        encode_canonical_body(&read_small()).unwrap(),
        vector("read.small")
    );
    assert_eq!(
        decode_canonical_body::<SubjectRead>(&vector("read.small")).unwrap(),
        read_small()
    );
}

#[test]
fn governance_header_matches_vector() {
    assert_eq!(
        encode_canonical_body(&header_minimal()).unwrap(),
        vector("header.minimal")
    );
    assert_eq!(
        decode_canonical_body::<GovernanceHeader>(&vector("header.minimal")).unwrap(),
        header_minimal()
    );
}

/// Since plan slice S46m the header is required: a record is its header
/// then its action, with no option tag before either.
#[test]
fn governance_record_matches_its_vector_header_then_action() {
    let record = GovernanceRecord {
        header: header_minimal(),
        action: action_space_archived(),
    };
    let mut expected = vector("header.minimal");
    expected.extend(vector("action.space_archived"));
    assert_eq!(vector("record.minimal"), expected);
    assert_eq!(
        encode_canonical_body(&record).unwrap(),
        vector("record.minimal")
    );
    assert_eq!(
        decode_canonical_body::<GovernanceRecord>(&vector("record.minimal")).unwrap(),
        record
    );
}

#[test]
fn subject_clock_accepts_exact_bound_and_rejects_one_more_entry() {
    let full = filled_clock(SUBJECT_CLOCK_ENTRIES, false);
    assert_eq!(
        encode_canonical_body(&full).unwrap().len(),
        SUBJECT_CLOCK_BYTES
    );

    let mut entries = full.entries.into_inner();
    let mut extra_chain = [0_u8; 32];
    extra_chain[24..].copy_from_slice(&(SUBJECT_CLOCK_ENTRIES as u64).to_be_bytes());
    entries.push((ChainRef::from_bytes(extra_chain), u64::MAX));
    assert!(BoundedVec::<(ChainRef, u64), SUBJECT_CLOCK_ENTRIES>::new(entries).is_err());
}

#[test]
fn subject_write_matches_its_exact_bound() {
    let write = SubjectWrite {
        subject: sk_access_member(),
        supersedes: BoundedVec::new(
            (0..GOVERNANCE_NAMED_IDS as u8)
                .map(|fill| RoomOperationId::from_bytes(fid(fill + 4)))
                .collect(),
        )
        .unwrap(),
        clock: filled_clock(SUBJECT_CLOCK_ENTRIES, false),
    };
    assert_eq!(
        encode_canonical_body(&write).unwrap().len(),
        SUBJECT_WRITE_BYTES
    );
}

#[test]
fn subject_clock_rejects_unsorted_entries() {
    let clock = SubjectClock {
        entries: BoundedVec::new(vec![
            (ChainRef::from_bytes(fid(2)), 1),
            (ChainRef::from_bytes(fid(1)), 2),
        ])
        .unwrap(),
        truncated: false,
    };
    assert!(matches!(
        clock.validate_shape(),
        Err(RoomScopedGovernanceShapeError::UnsortedClock)
    ));
    assert!(encode_canonical_body(&clock).is_err());
}

#[test]
fn subject_clock_rejects_duplicate_chain() {
    let clock = SubjectClock {
        entries: BoundedVec::new(vec![
            (ChainRef::from_bytes(fid(1)), 1),
            (ChainRef::from_bytes(fid(1)), 2),
        ])
        .unwrap(),
        truncated: false,
    };
    assert!(matches!(
        clock.validate_shape(),
        Err(RoomScopedGovernanceShapeError::UnsortedClock)
    ));
}

#[test]
fn governance_header_rejects_oversize() {
    let big_write = |fill: u8| SubjectWrite {
        subject: SubjectKey::Member(AccountId::from_bytes(fid(fill))),
        supersedes: BoundedVec::new(vec![]).unwrap(),
        clock: filled_clock(800, false),
    };
    let header = GovernanceHeader {
        writes: BoundedVec::new(vec![big_write(1), big_write(2)]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![RoomOperationId::from_bytes(fid(9))]).unwrap(),
    };
    assert!(matches!(
        encode_canonical_body(&header),
        Err(CanonicalWireError::BodyTooLarge {
            body_name: "governance-header-v1",
            max: GOVERNANCE_HEADER_BODY_BYTES,
            ..
        })
    ));
}

#[test]
fn subject_key_rejects_unknown_kind() {
    // varint(18): one past `SubjectKey`'s last declared variant (index 17).
    let unknown = vec![0x12];
    assert!(decode_canonical_body::<SubjectKey>(&unknown).is_err());
}

#[test]
fn subject_key_rejects_zero_identifiers() {
    let cases = [
        SubjectKey::Member(AccountId::from_bytes([0; 32])),
        SubjectKey::Admin(RoomOperationId::from_bytes([0; 32])),
        SubjectKey::Device {
            account_id: AccountId::from_bytes(fid(1)),
            device_id: DeviceId::from_bytes(fid(1)),
            device_generation: 0,
        },
        SubjectKey::Access {
            channel_id: RoomChannelId::from_bytes(fid(1)),
            grantee: RoomChannelAccessGrantee::Member {
                account_id: AccountId::from_bytes([0; 32]),
                membership_operation_id: RoomOperationId::from_bytes(fid(1)),
            },
        },
    ];
    for case in cases {
        assert!(matches!(
            case.validate_shape(),
            Err(RoomScopedGovernanceShapeError::ZeroIdentifier)
        ));
        assert!(encode_canonical_body(&case).is_err());
    }
}

#[test]
fn subject_write_rejects_unsorted_supersedes() {
    let write = SubjectWrite {
        subject: sk_member(),
        supersedes: BoundedVec::new(vec![
            RoomOperationId::from_bytes(fid(2)),
            RoomOperationId::from_bytes(fid(1)),
        ])
        .unwrap(),
        clock: clock_small(),
    };
    assert!(matches!(
        write.validate_shape(),
        Err(RoomScopedGovernanceShapeError::UnsortedIds)
    ));
}

/// A genesis names no authority and an invite or role definition may write
/// no subject (plan slice S46m): an empty header is shape-valid, and whether
/// it fits its action is the evaluator's check.
#[test]
fn governance_header_with_no_writes_reads_or_authority_is_shape_valid() {
    let header = GovernanceHeader {
        writes: BoundedVec::new(vec![]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![]).unwrap(),
    };
    header.validate_shape().unwrap();
    assert_eq!(encode_canonical_body(&header).unwrap(), vec![0, 0, 0]);
    let record = GovernanceRecord {
        header,
        action: action_space_archived(),
    };
    let mut bytes = vec![0, 0, 0];
    bytes.extend(vector("action.space_archived"));
    assert_eq!(encode_canonical_body(&record).unwrap(), bytes);
    assert_eq!(
        decode_canonical_body::<GovernanceRecord>(&bytes).unwrap(),
        record
    );
}

#[test]
fn governance_header_rejects_duplicate_subject() {
    let header = GovernanceHeader {
        writes: BoundedVec::new(vec![write_small(), write_small()]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![RoomOperationId::from_bytes(fid(1))]).unwrap(),
    };
    assert!(matches!(
        header.validate_shape(),
        Err(RoomScopedGovernanceShapeError::DuplicateSubject)
    ));
}

#[test]
fn governance_header_rejects_zero_authority_id() {
    let header = GovernanceHeader {
        writes: BoundedVec::new(vec![write_small()]).unwrap(),
        reads: BoundedVec::new(vec![read_small()]).unwrap(),
        authority: BoundedVec::new(vec![RoomOperationId::from_bytes([0; 32])]).unwrap(),
    };
    assert!(matches!(
        header.validate_shape(),
        Err(RoomScopedGovernanceShapeError::ZeroIdentifier)
    ));
}

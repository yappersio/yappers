use hub_core::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    limits::{
        GOVERNANCE_HEADER_BODY_BYTES, GOVERNANCE_NAMED_IDS, ROOM_OPERATION_BODY_BYTES,
        ROOM_SCOPED_CONTROL_ACTION_BYTES, SUBJECT_KEY_BYTES, SUBJECT_READ_BYTES,
        SUBJECT_WRITE_BYTES, UNKNOWN_SUBJECT_BODY_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, RoomScopedControlAction,
        RoomScopedUnknownAction, RoomSpaceArchivedAction, SpacePersonalSoundsSet,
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

fn write_small() -> SubjectWrite {
    SubjectWrite {
        subject: sk_member(),
        supersedes: BoundedVec::new(vec![RoomOperationId::from_bytes(fid(0xa2))]).unwrap(),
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
    }
}

fn header_minimal() -> GovernanceHeader {
    GovernanceHeader {
        writes: BoundedVec::new(vec![write_small()]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![RoomOperationId::from_bytes(fid(0xc1))]).unwrap(),
        ext: Default::default(),
    }
}

fn action_space_archived() -> RoomScopedControlAction {
    RoomScopedControlAction::space_archived(&RoomSpaceArchivedAction {
        version: WireVersion::new(),
        ext: Default::default(),
    })
    .unwrap()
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Regenerates the four vectors whose header shape changed in W2b: the clock
/// left the wire, so a write and a read are their key and named heads alone.
#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_governance_header_and_record_vectors() {
    println!(
        "write.small={}",
        hex(&encode_canonical_body(&write_small()).unwrap())
    );
    println!(
        "read.small={}",
        hex(&encode_canonical_body(&read_small()).unwrap())
    );
    let header = header_minimal();
    println!(
        "header.minimal={}",
        hex(&encode_canonical_body(&header).unwrap())
    );
    let record = GovernanceRecord {
        header,
        action: action_space_archived(),
    };
    println!(
        "record.minimal={}",
        hex(&encode_canonical_body(&record).unwrap())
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
    // The header's own empty extension region, nested inside the record.
    expected.push(0);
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

/// WF-12: the header's own region is the growth path for a later header
/// field. An ignorable field round-trips through a record; a critical one is
/// unknown, never malformed.
#[test]
fn a_later_header_field_is_a_region_field() {
    let mut bytes = vector("header.minimal");
    // Region length 2, field 2, empty value: ignorable.
    bytes.extend([0x02, 0x02, 0x00]);
    let header = decode_canonical_body::<GovernanceHeader>(&bytes).unwrap();
    assert_eq!(header.ext.unknown.len(), 1);
    assert_eq!(header.ext.unknown.critical(), None);
    assert_eq!(encode_canonical_body(&header).unwrap(), bytes);

    let record = GovernanceRecord {
        header,
        action: action_space_archived(),
    };
    let encoded = encode_canonical_body(&record).unwrap();
    assert_eq!(
        decode_canonical_body::<GovernanceRecord>(&encoded).unwrap(),
        record
    );

    // Region length 2, field 1, empty value: critical.
    let mut critical = vector("header.minimal");
    critical.extend([0x02, 0x01, 0x00]);
    assert!(matches!(
        decode_canonical_body::<GovernanceHeader>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(1)))
    ));
    let mut record_bytes = critical;
    record_bytes.extend(vector("action.space_archived"));
    assert!(matches!(
        decode_canonical_body::<GovernanceRecord>(&record_bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(1)))
    ));
}

#[test]
fn subject_write_and_read_match_their_exact_bounds() {
    let write = SubjectWrite {
        subject: sk_access_member(),
        supersedes: BoundedVec::new(
            (0..GOVERNANCE_NAMED_IDS as u8)
                .map(|fill| RoomOperationId::from_bytes(fid(fill + 4)))
                .collect(),
        )
        .unwrap(),
    };
    assert_eq!(
        encode_canonical_body(&write).unwrap().len(),
        SUBJECT_WRITE_BYTES
    );
    let read = SubjectRead {
        subject: sk_access_member(),
        seen: BoundedVec::new(
            (0..GOVERNANCE_NAMED_IDS as u8)
                .map(|fill| RoomOperationId::from_bytes(fid(fill + 4)))
                .collect(),
        )
        .unwrap(),
    };
    assert_eq!(
        encode_canonical_body(&read).unwrap().len(),
        SUBJECT_READ_BYTES
    );
}

/// The header's own extension region is capped at `SMALL_EXTENSION_BYTES`,
/// its length prefix included; one byte more is a hard reject.
#[test]
fn governance_header_rejects_an_extension_region_over_its_bound() {
    // Empty writes, reads and authority, then a 257-byte region: two length
    // prefix bytes and one entry of 255 bytes.
    let mut bytes = vec![0, 0, 0, 0xFF, 0x01, 0x02, 0xFC, 0x01];
    bytes.extend(std::iter::repeat_n(0_u8, 252));
    let decoded = decode_canonical_body::<GovernanceHeader>(&bytes);
    assert!(
        matches!(
            decoded,
            Err(CanonicalWireError::ExtensionTooLarge {
                body_name: "governance-header-v1",
                ..
            })
        ),
        "{decoded:?}"
    );
}

/// FC-23: a governance header at its own ceiling plus the largest action always fits one
/// operation body.
#[test]
fn a_maximum_header_and_action_fit_one_operation_body() {
    assert_eq!(
        <RoomScopedControlAction as CanonicalBody>::MAX_BODY_BYTES,
        ROOM_SCOPED_CONTROL_ACTION_BYTES
    );
    let header_bytes = encode_canonical_body(&header_minimal()).unwrap().len();
    assert!(header_bytes <= GOVERNANCE_HEADER_BODY_BYTES);
    assert!(header_bytes + ROOM_SCOPED_CONTROL_ACTION_BYTES <= ROOM_OPERATION_BODY_BYTES);
}

/// P-FORWARD-COMPAT slice 4: a subject tag this build does not know is
/// followed by its body as one length-prefixed byte string, which decodes
/// as `Unknown`, re-encodes byte for byte and is kept within its bound; a
/// known tag cut short is still malformed. P-ROLE-PERMISSIONS-2 allocated
/// tags 21 (Everyone) and 23 (channel permission override) and 6e E1 tag 24
/// (join link) in that same opaque framing, so the unknown tag here is 26.
#[test]
fn subject_key_reads_an_unknown_tag_as_opaque() {
    // varint(26), then a three-byte body.
    let unknown = vec![0x1a, 0x03, 0xaa, 0xbb, 0xcc];
    let key = decode_canonical_body::<SubjectKey>(&unknown).unwrap();
    let SubjectKey::Unknown { tag, body } = key else {
        panic!("an unknown tag decodes as unknown: {key:?}");
    };
    assert_eq!(tag, 26);
    assert_eq!(body.as_slice(), &[0xaa, 0xbb, 0xcc]);
    assert_eq!(key.unknown_code(), Some(26));
    assert_eq!(encode_canonical_body(&key).unwrap(), unknown);

    let mut oversize = vec![0x14, u8::try_from(UNKNOWN_SUBJECT_BODY_BYTES + 1).unwrap()];
    oversize.extend(vec![0; UNKNOWN_SUBJECT_BODY_BYTES + 1]);
    assert!(decode_canonical_body::<SubjectKey>(&oversize).is_err());
    // varint(20) with no body, and varint(18) -- WORD_FILTER_PAGE -- with
    // no page byte.
    assert!(decode_canonical_body::<SubjectKey>(&[0x14]).is_err());
    assert!(decode_canonical_body::<SubjectKey>(&[0x12]).is_err());
    // A known tag never travels as an unknown one.
    let forged = SubjectKey::Unknown {
        tag: 3,
        body: UnknownSubjectBody::new(&[0; 32]).unwrap(),
    };
    assert!(encode_canonical_body(&forged).is_err());
}

/// 6e E1: a join link's subject is tag 24 in the opaque framing, its body
/// the link's 32-byte id; even, so a build that does not know it reads an
/// ignorable unknown subject.
#[test]
fn a_join_link_subject_is_tag_24_with_its_link_id() {
    let link = RoomOperationId::from_bytes([0x5a; 32]);
    let key = SubjectKey::JoinLink(link);
    let mut golden = vec![0x18, 0x20];
    golden.extend([0x5a; 32]);
    assert_eq!(encode_canonical_body(&key).unwrap(), golden);
    assert_eq!(decode_canonical_body::<SubjectKey>(&golden).unwrap(), key);
    assert_eq!(key.unknown_code(), None);
    assert!(!UnknownGovernancePart::Subject(24).is_critical());
    // A body of another length is malformed, and a zero id is refused.
    assert!(decode_canonical_body::<SubjectKey>(&[0x18, 0x01, 0x00]).is_err());
    assert!(
        encode_canonical_body(&SubjectKey::JoinLink(RoomOperationId::from_bytes([0; 32]))).is_err()
    );
    let forged = SubjectKey::Unknown {
        tag: 24,
        body: UnknownSubjectBody::new(&[0x5a; 32]).unwrap(),
    };
    assert!(encode_canonical_body(&forged).is_err());
}

/// Soundboard (2026-11-18 design 2.3): a sound's subject is tag 28 in the
/// opaque framing, its body the sound's 32-byte id; even, so a build that
/// does not know it reads an ignorable unknown subject.
#[test]
fn a_sound_subject_is_tag_28_with_its_sound_id() {
    let sound = RoomOperationId::from_bytes([0x6b; 32]);
    let key = SubjectKey::Sound(sound);
    let mut golden = vec![0x1c, 0x20];
    golden.extend([0x6b; 32]);
    assert_eq!(encode_canonical_body(&key).unwrap(), golden);
    assert_eq!(decode_canonical_body::<SubjectKey>(&golden).unwrap(), key);
    assert_eq!(key.unknown_code(), None);
    assert!(!UnknownGovernancePart::Subject(28).is_critical());
    assert!(decode_canonical_body::<SubjectKey>(&[0x1c, 0x01, 0x00]).is_err());
    assert!(
        encode_canonical_body(&SubjectKey::Sound(RoomOperationId::from_bytes([0; 32]))).is_err()
    );
    let forged = SubjectKey::Unknown {
        tag: 28,
        body: UnknownSubjectBody::new(&[0x6b; 32]).unwrap(),
    };
    assert!(encode_canonical_body(&forged).is_err());
}

/// AutoMod (2026-11-27): a link-domain page is tag 30 with its one-byte page;
/// even, so a build that does not know it reads an ignorable subject.
#[test]
fn an_automod_domain_page_subject_is_tag_30() {
    let key = SubjectKey::AutoModDomainPage(3);
    assert_eq!(encode_canonical_body(&key).unwrap(), vec![0x1e, 0x03]);
    assert_eq!(
        decode_canonical_body::<SubjectKey>(&[0x1e, 0x03]).unwrap(),
        key
    );
    assert_eq!(key.unknown_code(), None);
    assert!(!UnknownGovernancePart::Subject(30).is_critical());
    assert!(decode_canonical_body::<SubjectKey>(&[0x1e, 0x08]).is_err());
    let forged = SubjectKey::Unknown {
        tag: 30,
        body: UnknownSubjectBody::new(&[0x03]).unwrap(),
    };
    assert!(encode_canonical_body(&forged).is_err());
}

/// P-FORWARD-COMPAT slice 4: a Space or channel field this build does not
/// know is a bare code that decodes, and known fields keep the bytes of the
/// unit variants they were.
#[test]
fn subject_fields_are_open_codes() {
    let space_field = SubjectKey::SpaceField(SpaceField::WordFilter);
    assert_eq!(
        encode_canonical_body(&space_field).unwrap(),
        vec![0x01, 0x05]
    );
    // Code 7 is NEW_MEMBER_WAIT_SET's field (P-MODERATION-SCALE); 9 is
    // still unknown.
    let automod = SubjectKey::SpaceField(SpaceField::AutoMod);
    assert_eq!(encode_canonical_body(&automod).unwrap(), vec![0x01, 0x0c]);
    assert_eq!(automod.unknown_code(), None);
    let unknown = decode_canonical_body::<SubjectKey>(&[0x01, 0x09]).unwrap();
    assert_eq!(unknown, SubjectKey::SpaceField(SpaceField::Unknown(9)));
    assert_eq!(unknown.unknown_code(), Some(9));
    assert_eq!(space_field.unknown_code(), None);
    let channel = RoomChannelId::from_bytes(fid(0x82));
    let mut bytes = vec![0x0c];
    bytes.extend(fid(0x82));
    bytes.push(0x08);
    assert_eq!(
        decode_canonical_body::<SubjectKey>(&bytes).unwrap(),
        SubjectKey::ChannelField {
            channel_id: channel,
            field: ChannelField::Unknown(8),
        }
    );
}

/// #214: the voice chat's channel-field code is odd, so a reader that does not
/// know it treats the subject as critical rather than silently ignoring a
/// checkpoint-committed setting.
#[test]
fn the_chat_subject_code_is_critical() {
    assert_eq!(ChannelField::Chat.code(), 9);
    let unknown = SubjectKey::ChannelField {
        channel_id: RoomChannelId::from_bytes(fid(0x82)),
        field: ChannelField::Unknown(ChannelField::Chat.code()),
    };
    assert_eq!(unknown.unknown_code(), Some(9));
    assert!(UnknownGovernancePart::Subject(9).is_critical());
    let mut bytes = vec![0x0c];
    bytes.extend(fid(0x82));
    bytes.push(0x09);
    assert_eq!(
        decode_canonical_body::<SubjectKey>(&bytes).unwrap(),
        SubjectKey::ChannelField {
            channel_id: RoomChannelId::from_bytes(fid(0x82)),
            field: ChannelField::Chat,
        }
    );
}

/// P-FORWARD-COMPAT slice 4: a record whose action kind or a subject of whose
/// header this build does not know decodes, and its action reads as
/// `Unknown`, a critical part before an ignorable one.
#[test]
fn a_record_this_build_cannot_apply_decodes_as_unknown() {
    let mut action = encode_canonical_body(&action_space_archived()).unwrap();
    // The version's one varint byte, then the kind's: 101 is odd, critical.
    action[1] = 101;
    let mut bytes = vector("header.minimal");
    // The header's own empty extension region, nested inside the record.
    bytes.push(0);
    bytes.extend(&action);
    let record = decode_canonical_body::<GovernanceRecord>(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&record).unwrap(), bytes);
    let decoded = record.decode_action().unwrap();
    let DecodedRoomScopedControlAction::Unknown(RoomScopedUnknownAction { kind, part }) = decoded
    else {
        panic!("an unknown kind decodes as unknown: {decoded:?}");
    };
    assert_eq!(kind.code(), 101);
    assert_eq!(part, UnknownGovernancePart::Action(UnknownPart::Kind(101)));
    assert!(part.is_critical());

    let mut known = GovernanceRecord {
        header: header_minimal(),
        action: action_space_archived(),
    };
    assert!(matches!(
        known.decode_action(),
        Ok(DecodedRoomScopedControlAction::SpaceArchived(_))
    ));
    let mut writes = known.header.writes.as_slice().to_vec();
    writes.push(SubjectWrite {
        subject: SubjectKey::Unknown {
            tag: 40,
            body: UnknownSubjectBody::new(&[1, 2]).unwrap(),
        },
        supersedes: BoundedVec::new(Vec::new()).unwrap(),
    });
    known.header.writes = BoundedVec::new(writes).unwrap();
    let bytes = encode_canonical_body(&known).unwrap();
    let decoded = decode_canonical_body::<GovernanceRecord>(&bytes)
        .unwrap()
        .decode_action()
        .unwrap();
    assert_eq!(
        decoded,
        DecodedRoomScopedControlAction::Unknown(RoomScopedUnknownAction {
            kind: action_space_archived().kind,
            part: UnknownGovernancePart::Subject(40),
        })
    );
}

/// 0.0.2 does not know the personal sounds field, so a record of a kind it
/// does know that names the field, in a write or a read, is unknown to it and
/// stored. This build reads it the same way; only the setting's own kind
/// means the field.
#[test]
fn a_known_kind_naming_the_personal_sounds_field_stays_unknown() {
    let field = SubjectKey::SpaceField(SpaceField::PersonalSounds);
    let mut reads = header_minimal();
    reads.reads = BoundedVec::new(vec![SubjectRead {
        subject: field,
        seen: BoundedVec::new(Vec::new()).unwrap(),
    }])
    .unwrap();
    let mut writes = header_minimal();
    writes.writes = BoundedVec::new(vec![SubjectWrite {
        subject: field,
        supersedes: BoundedVec::new(Vec::new()).unwrap(),
    }])
    .unwrap();
    for header in [reads, writes.clone()] {
        let record = GovernanceRecord {
            header,
            action: action_space_archived(),
        };
        let bytes = encode_canonical_body(&record).unwrap();
        let decoded = decode_canonical_body::<GovernanceRecord>(&bytes).unwrap();
        let part = UnknownGovernancePart::Subject(14);
        assert_eq!(
            decoded.decode_action().unwrap(),
            DecodedRoomScopedControlAction::Unknown(RoomScopedUnknownAction {
                kind: action_space_archived().kind,
                part,
            })
        );
        assert!(!part.is_critical());
    }
    let setting = GovernanceRecord {
        header: writes,
        action: RoomScopedControlAction::space_personal_sounds_set(&SpacePersonalSoundsSet {
            version: WireVersion::new(),
            allowed: false,
            ext: Default::default(),
        })
        .unwrap(),
    };
    assert!(matches!(
        setting.decode_action(),
        Ok(DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_))
    ));
}

#[test]
fn subject_key_rejects_zero_identifiers() {
    let cases = [
        SubjectKey::Member(AccountId::from_bytes([0; 32])),
        SubjectKey::Admin(RoomOperationId::from_bytes([0; 32])),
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
        ext: Default::default(),
    };
    header.validate_shape().unwrap();
    assert_eq!(encode_canonical_body(&header).unwrap(), vec![0, 0, 0]);
    let record = GovernanceRecord {
        header,
        action: action_space_archived(),
    };
    let mut bytes = vec![0, 0, 0, 0];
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
        ext: Default::default(),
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
        ext: Default::default(),
    };
    assert!(matches!(
        header.validate_shape(),
        Err(RoomScopedGovernanceShapeError::ZeroIdentifier)
    ));
}

/// ADR 0062 R3, L5: the `DEVICE_PAST` subject key, tag 27, assembled field by field -- the tag,
/// the body's length prefix, then a 32-byte account, a 32-byte device and the generation.
#[test]
fn device_past_subject_key_keeps_its_golden_bytes() {
    let key = SubjectKey::DevicePast {
        account_id: AccountId::from_bytes(fid(0x91)),
        device_id: DeviceId::from_bytes(fid(0x92)),
        device_generation: 3,
    };
    let mut golden = vec![27, 65];
    golden.extend(fid(0x91));
    golden.extend(fid(0x92));
    golden.push(3);
    assert_eq!(encode_canonical_body(&key).unwrap(), golden);
    assert_eq!(decode_canonical_body::<SubjectKey>(&golden).unwrap(), key);
}

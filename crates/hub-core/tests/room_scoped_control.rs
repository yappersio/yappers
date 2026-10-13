use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, content_chunk_count},
    ids::{
        AccountId, CiphertextBlobHash, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId,
        RoomBrandingBlobHash, RoomBrandingId, RoomChannelId, RoomId, RoomOperationId,
    },
    limits::{
        ROOM_ADMIN_APPOINTED_ACTION_BYTES, ROOM_ADMIN_REMOVED_ACTION_BYTES,
        ROOM_AVATAR_ENCODED_BYTES, ROOM_AVATAR_MAX_DIMENSION,
        ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES, ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES,
        ROOM_CHANNEL_ARCHIVED_ACTION_BYTES, ROOM_CHANNEL_CREATED_ACTION_BYTES,
        ROOM_CHANNEL_NAME_BYTES, ROOM_CHANNEL_TOPIC_BYTES, ROOM_CHANNEL_UPDATED_ACTION_BYTES,
        ROOM_DEVICE_REVOKED_ACTION_BYTES, ROOM_GOVERNANCE_CHECKPOINT_ACTION_BYTES,
        ROOM_ICON_ID_BYTES, ROOM_MESSAGE_APPROVED_ACTION_BYTES, ROOM_MESSAGE_PINNED_ACTION_BYTES,
        ROOM_MESSAGE_UNPINNED_ACTION_BYTES, ROOM_NAME_BYTES, ROOM_OBSERVED_UNBAN_ACTION_BYTES,
        ROOM_OWNERSHIP_TRANSFERRED_ACTION_BYTES, ROOM_REVOCATION_CUTOFF_ACTION_BYTES,
        ROOM_ROLE_ASSIGNED_ACTION_BYTES, ROOM_ROLE_DEFINED_ACTION_BYTES,
        ROOM_ROLE_DELETED_ACTION_BYTES, ROOM_ROLE_UNASSIGNED_ACTION_BYTES,
        ROOM_ROLE_UPDATED_ACTION_BYTES, ROOM_SCOPED_CHAIN_CUTOFF_BYTES, ROOM_SCOPED_CHAIN_CUTOFFS,
        ROOM_SCOPED_CONTROL_BODY_BYTES, ROOM_SCOPED_DENIAL_ACTION_BYTES, ROOM_SCOPED_OBSERVED_BANS,
        ROOM_SPACE_ARCHIVED_ACTION_BYTES, ROOM_SPACE_AVATAR_SET_ACTION_BYTES,
        ROOM_SPACE_HISTORY_POLICY_SET_ACTION_BYTES, ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES,
        ROOM_SPACE_MAILBOX_ROUTE_ACTION_BYTES, ROOM_SPACE_UPDATED_ACTION_BYTES,
        ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES, ROOM_WORD_FILTER_ENTRY_BYTES,
        ROOM_WORD_FILTER_PAGE_ENTRIES, ROOM_WORD_FILTER_SET_ACTION_BYTES, SMALL_EXTENSION_BYTES,
    },
    room::RoomName,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_document::RoomChannelIdBody,
    room_metadata::{RoomAvatarContentRef, RoomAvatarMediaType},
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::*,
    room_scoped_governance::{GovernanceHeader, GovernanceRecord, decode_governance_record},
    room_scoped_operation::*,
    wire::{Ed25519Signature, SpaceMailboxIntakeSecret, WireVersion},
};

/// One chain cutoff at device generation 1 whose tip is `[31; 32]`: `lane`
/// names a writer lane's membership incarnation by its fill byte, `None` the
/// enclosing scope's own chain.
fn chain(lane: Option<u8>, device: u8, author_seq: u64) -> RoomScopedChainCutoff {
    RoomScopedChainCutoff {
        writer_membership_operation_id: lane.map(|fill| RoomOperationId::from_bytes([fill; 32])),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: 1,
        author_seq,
        last_operation_id: RoomOperationId::from_bytes([31; 32]),
    }
}

fn cutoffs(entries: Vec<RoomScopedChainCutoff>) -> RoomScopedChainCutoffs {
    BoundedVec::new(entries).unwrap()
}

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../../testdata/wire-v1/room-scoped-control-vectors.txt")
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

#[test]
fn scoped_control_matches_independently_assembled_canonical_vectors() {
    for (name, action, channel) in [
        (
            "revoke",
            RoomScopedControlAction::denial(&revoke()).unwrap(),
            false,
        ),
        (
            "ban",
            RoomScopedControlAction::denial(&ban()).unwrap(),
            false,
        ),
        (
            "leave",
            RoomScopedControlAction::denial(&leave()).unwrap(),
            false,
        ),
        (
            "unban",
            RoomScopedControlAction::observed_unban(&unban()).unwrap(),
            false,
        ),
        // The revocation cutoff record keeps the byte layout of the denial
        // cutoff record it generalizes; since plan slice S46b every chain
        // cutoff of these vectors ends with its tip, `[31; 32]`.
        (
            "cutoff",
            RoomScopedControlAction::revocation_cutoff(&inherited()).unwrap(),
            true,
        ),
    ] {
        let operation = envelope(&action, channel);
        assert_eq!(
            encode_canonical_body(&action).unwrap(),
            vector(&format!("{name}.wrapper"))
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned.id_body).unwrap(),
            vector(&format!("{name}.body"))
        );
        assert_eq!(
            operation.unsigned.operation_id.as_bytes().as_slice(),
            vector(&format!("{name}.operation_id"))
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned).unwrap(),
            vector(&format!("{name}.unsigned"))
        );
    }
}

/// A ban of account `[8; 32]`, whose author had admitted its Space-scope
/// chain on device `[10; 32]` up to `author_seq` 3.
fn ban() -> RoomScopedDenialAction {
    RoomScopedDenialAction {
        version: WireVersion::new(),
        kind: RoomScopedDenialKind::ACCOUNT_BANNED,
        subject_account_id: AccountId::from_bytes([8; 32]),
        grant_operation_id: None,
        cutoffs: cutoffs(vec![chain(None, 10, 3)]),
        ext: Default::default(),
    }
}

/// A kick of the same subject, ending membership incarnation `[11; 32]`.
fn revoke() -> RoomScopedDenialAction {
    RoomScopedDenialAction {
        kind: RoomScopedDenialKind::GRANT_REVOKED,
        grant_operation_id: Some(RoomOperationId::from_bytes([11; 32])),
        ..ban()
    }
}

/// The [`envelope`] author's own leave (account `[2; 32]`).
fn leave() -> RoomScopedDenialAction {
    RoomScopedDenialAction {
        kind: RoomScopedDenialKind::MEMBER_LEFT,
        subject_account_id: AccountId::from_bytes([2; 32]),
        grant_operation_id: Some(RoomOperationId::from_bytes([11; 32])),
        ..ban()
    }
}

fn unban() -> RoomObservedUnbanAction {
    RoomObservedUnbanAction {
        version: WireVersion::new(),
        subject_account_id: AccountId::from_bytes([8; 32]),
        observed_ban_ids: BoundedVec::new(vec![
            RoomOperationId::from_bytes([11; 32]),
            RoomOperationId::from_bytes([12; 32]),
        ])
        .unwrap(),
        ext: Default::default(),
    }
}

/// One channel's cutoff record of revocation `[13; 32]`: the subject's
/// channel-authority chain up to 2 and its writer lane under access grant
/// `[14; 32]` up to 7, both on device `[10; 32]`.
fn inherited() -> RoomRevocationCutoffAction {
    RoomRevocationCutoffAction {
        version: WireVersion::new(),
        revocation_id: RoomOperationId::from_bytes([13; 32]),
        subject_account_id: AccountId::from_bytes([8; 32]),
        cutoffs: cutoffs(vec![chain(None, 10, 2), chain(Some(14), 10, 7)]),
        ext: Default::default(),
    }
}

fn target_invite() -> RoomTargetInviteAction {
    RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: AccountId::from_bytes([8; 32]),
        invite_nonce: [9; 32],
        expires_at_ms: default_room_target_invite_expiry(1000).unwrap(),
        ext: Default::default(),
    }
}

fn invite_decision(name: &str) -> SignedRoomScopedOperation {
    let unsigned = decode_canonical_body(&vector(&format!("{name}.unsigned"))).unwrap();
    SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes(
            vector(&format!("{name}.signature")).try_into().unwrap(),
        ),
    }
}

fn replace_control(operation: &mut SignedRoomScopedOperation, action: &RoomScopedControlAction) {
    operation.unsigned.id_body.operation_body = BoundedBytes::new(governance_body(action)).unwrap();
    operation.unsigned.operation_id =
        derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
}

#[test]
fn target_invite_decisions_match_linked_vectors_and_exact_payload_bounds() {
    let invite = invite_decision("invite");
    let request: hub_core::room_target_join::SignedRoomTargetJoinRequest =
        decode_canonical_body(&vector("invite_request.signed")).unwrap();
    // The acceptance now carries the complete signed join request inline
    // instead of only its digest.
    let accepted = RoomTargetInviteAcceptanceAction {
        version: WireVersion::new(),
        invite_operation_id: invite.unsigned.operation_id,
        target_account_id: AccountId::from_bytes([8; 32]),
        request,
        ext: Default::default(),
    };
    let cancelled = RoomTargetInviteCancellationAction {
        version: WireVersion::new(),
        invite_operation_id: invite.unsigned.operation_id,
        ext: Default::default(),
    };
    assert_eq!(
        encode_canonical_body(&accepted).unwrap(),
        vector("invite_accept.payload")
    );
    // Unlike the old fixed four-selector shape, the acceptance's encoded
    // length now varies with the inline request's own variable-length
    // fields, so only the documented ceiling is checked here.
    assert!(
        encode_canonical_body(&accepted).unwrap().len()
            <= hub_core::limits::ROOM_TARGET_INVITE_ACCEPTANCE_BODY_BYTES
    );
    assert_eq!(
        encode_canonical_body(&cancelled).unwrap(),
        vector("invite_cancel.payload")
    );
    assert_eq!(
        encode_canonical_body(&cancelled).unwrap().len(),
        hub_core::limits::ROOM_TARGET_INVITE_CANCELLATION_BODY_BYTES
    );
    for (name, action, actor, grant, created) in [
        (
            "invite_accept",
            RoomScopedControlAction::target_invite_accepted(&accepted).unwrap(),
            12,
            RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes([14; 32])),
            },
            1002,
        ),
        (
            "invite_cancel",
            RoomScopedControlAction::target_invite_cancelled(&cancelled).unwrap(),
            2,
            RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
            1003,
        ),
    ] {
        let mut operation = envelope(&action, false);
        operation.unsigned.id_body.author_account_id = AccountId::from_bytes([actor; 32]);
        operation.unsigned.id_body.authority.authorizing_grant = grant;
        operation.unsigned.id_body.created_at_ms = created;
        operation.unsigned.id_body.causal_parents =
            BoundedVec::new(vec![invite.unsigned.operation_id]).unwrap();
        replace_control(&mut operation, &action);
        assert_eq!(
            encode_canonical_body(&action).unwrap(),
            vector(&format!("{name}.wrapper"))
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned.id_body).unwrap(),
            vector(&format!("{name}.body"))
        );
        assert_eq!(
            operation.unsigned.operation_id.as_bytes().as_slice(),
            vector(&format!("{name}.operation_id"))
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned).unwrap(),
            vector(&format!("{name}.unsigned"))
        );
        decode_room_scoped_control_action(&operation).unwrap();
        assert!(matches!(
            decode_room_scoped_control_action(&envelope(&action, true)),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
    validate_target_invite_acceptance_context(&invite, &invite_decision("invite_accept")).unwrap();
    validate_target_invite_cancellation_context(&invite, &invite_decision("invite_cancel"))
        .unwrap();
}

#[test]
fn target_invite_decision_context_rejects_substitution_and_signed_time_mismatch() {
    let invite = invite_decision("invite");
    let acceptance = invite_decision("invite_accept");
    let DecodedRoomScopedControlAction::TargetInviteAccepted(original) =
        decode_room_scoped_control_action(&acceptance).unwrap()
    else {
        panic!("acceptance");
    };
    validate_target_invite_acceptance_context(&invite, &acceptance).unwrap();

    for field in 0..2 {
        let mut body = original.clone();
        match field {
            0 => body.invite_operation_id = RoomOperationId::from_bytes([22; 32]),
            _ => body.target_account_id = AccountId::from_bytes([22; 32]),
        }
        let mut changed = acceptance.clone();
        replace_control(
            &mut changed,
            &RoomScopedControlAction::target_invite_accepted(&body).unwrap(),
        );
        assert!(matches!(
            validate_target_invite_acceptance_context(&invite, &changed),
            Err(RoomTargetInviteContextError::BindingMismatch)
        ));
    }
    // A mismatched inline request (requester no longer the accepting target)
    // is exactly the binding the inline carrier lets every replica check.
    let mut mismatched = original;
    mismatched.request.unsigned.requester_account_id = AccountId::from_bytes([22; 32]);
    let mut changed = acceptance.clone();
    replace_control(
        &mut changed,
        &RoomScopedControlAction::target_invite_accepted(&mismatched).unwrap(),
    );
    assert!(matches!(
        validate_target_invite_acceptance_context(&invite, &changed),
        Err(RoomTargetInviteContextError::BindingMismatch)
    ));
    for accepted_at in [999, 604_801_000, 604_801_001] {
        let mut changed = acceptance.clone();
        changed.unsigned.id_body.created_at_ms = accepted_at;
        changed.unsigned.operation_id =
            derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
        assert!(matches!(
            validate_target_invite_acceptance_context(&invite, &changed),
            Err(RoomTargetInviteContextError::Time(_))
        ));
    }
    let mut cancel = invite_decision("invite_cancel");
    replace_control(
        &mut cancel,
        &RoomScopedControlAction::target_invite_cancelled(&RoomTargetInviteCancellationAction {
            version: WireVersion::new(),
            invite_operation_id: RoomOperationId::from_bytes([22; 32]),
            ext: Default::default(),
        })
        .unwrap(),
    );
    assert!(matches!(
        validate_target_invite_cancellation_context(&invite, &cancel),
        Err(RoomTargetInviteContextError::BindingMismatch)
    ));
    assert!(matches!(
        validate_target_invite_cancellation_context(&invite, &acceptance),
        Err(RoomTargetInviteContextError::WrongAction)
    ));
    for mut other in [acceptance.clone(), invite_decision("invite_cancel")] {
        other.unsigned.id_body.scope.room_id = RoomId::from_bytes([22; 32]);
        let proof = &mut other.unsigned.id_body.authority.space_proof;
        proof.scope = other.unsigned.id_body.scope;
        proof.generation.scope_id = derive_room_scope_id(&proof.scope).unwrap();
        other.unsigned.operation_id =
            derive_room_scoped_operation_id(&other.unsigned.id_body).unwrap();
        match decode_room_scoped_control_action(&other).unwrap() {
            DecodedRoomScopedControlAction::TargetInviteAccepted(_) => assert!(matches!(
                validate_target_invite_acceptance_context(&invite, &other),
                Err(RoomTargetInviteContextError::BindingMismatch)
            )),
            _ => assert!(matches!(
                validate_target_invite_cancellation_context(&invite, &other),
                Err(RoomTargetInviteContextError::BindingMismatch)
            )),
        }
    }
}

#[test]
fn target_invite_decision_payloads_reject_zero_and_noncanonical_bytes() {
    let cancel_bytes = vector("invite_cancel.payload");
    let rejects_cancel =
        |input: &[u8]| decode_canonical_body::<RoomTargetInviteCancellationAction>(input).is_err();
    for begin in (1..cancel_bytes.len()).step_by(32) {
        let mut invalid = cancel_bytes.clone();
        invalid[begin..begin + 32].fill(0);
        assert!(rejects_cancel(&invalid));
    }
    for version in [0, 2] {
        let mut invalid = cancel_bytes.clone();
        invalid[0] = version;
        assert!(rejects_cancel(&invalid));
    }
    let mut overlong = cancel_bytes.clone();
    overlong[0] = 0x81;
    overlong.insert(1, 0);
    assert!(rejects_cancel(&overlong));
    let mut trailing = cancel_bytes.clone();
    trailing.push(0);
    assert!(rejects_cancel(&trailing));
    assert!(rejects_cancel(&cancel_bytes[..cancel_bytes.len() - 1]));

    // The acceptance's shape is no longer four fixed 32-byte-aligned fields:
    // it now embeds a complete, variable-length signed join request, so its
    // corruption probes target that layout instead of a generic 32-byte walk.
    let accept_bytes = vector("invite_accept.payload");
    let rejects_accept =
        |input: &[u8]| decode_canonical_body::<RoomTargetInviteAcceptanceAction>(input).is_err();
    for range in [1..33, 33..65] {
        let mut invalid = accept_bytes.clone();
        invalid[range].fill(0);
        assert!(rejects_accept(&invalid));
    }
    for version in [0, 2] {
        let mut invalid = accept_bytes.clone();
        invalid[0] = version;
        assert!(rejects_accept(&invalid));
    }
    // The embedded request's own leading version byte, right after the
    // fixed prefix: corrupting it must fail too, not decode as opaque bytes.
    let mut invalid_request = accept_bytes.clone();
    invalid_request[65] = 2;
    assert!(rejects_accept(&invalid_request));
    let mut overlong = accept_bytes.clone();
    overlong[0] = 0x81;
    overlong.insert(1, 0);
    assert!(rejects_accept(&overlong));
    let mut trailing = accept_bytes.clone();
    trailing.push(0);
    assert!(rejects_accept(&trailing));
    assert!(rejects_accept(&accept_bytes[..accept_bytes.len() - 1]));
}

#[test]
fn target_invite_acceptance_allows_validation_delay_after_prompt_intake() {
    let invite = invite_decision("invite");
    let request: hub_core::room_target_join::SignedRoomTargetJoinRequest =
        decode_canonical_body(&vector("invite_request.signed")).unwrap();
    request
        .unsigned
        .validate_intake_time(request.unsigned.requested_at_ms)
        .unwrap();
    let mut acceptance = invite_decision("invite_accept");
    acceptance.unsigned.id_body.created_at_ms = request.unsigned.requested_at_ms + 120_001;
    acceptance.unsigned.operation_id =
        derive_room_scoped_operation_id(&acceptance.unsigned.id_body).unwrap();
    // The request arrived promptly. Signature verification and actual admission
    // are separate; elapsed validation must not add an invitation lifetime cap.
    validate_target_invite_acceptance_context(&invite, &acceptance).unwrap();
}

#[test]
fn target_invite_matches_independent_vector_and_public_scope() {
    let payload = target_invite();
    assert_eq!(
        encode_canonical_body(&payload).unwrap(),
        vector("invite.payload")
    );
    let action = RoomScopedControlAction::target_invite_created(&payload).unwrap();
    let operation = envelope(&action, false);
    assert_eq!(
        encode_canonical_body(&action).unwrap(),
        vector("invite.wrapper")
    );
    assert_eq!(
        encode_canonical_body(&operation.unsigned.id_body).unwrap(),
        vector("invite.body")
    );
    assert_eq!(
        operation.unsigned.operation_id.as_bytes().as_slice(),
        vector("invite.operation_id")
    );
    assert_eq!(
        encode_canonical_body(&operation.unsigned).unwrap(),
        vector("invite.unsigned")
    );
    assert_eq!(
        decode_room_scoped_control_action(&operation).unwrap(),
        DecodedRoomScopedControlAction::TargetInviteCreated(payload)
    );
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&action, true)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
    for kind in [RoomScopeKind::ADMIN_CONTROL, RoomScopeKind::ACCOUNT_CATALOG] {
        let mut other = operation.clone();
        other.unsigned.id_body.scope.kind = kind;
        if kind == RoomScopeKind::ACCOUNT_CATALOG {
            other.unsigned.id_body.scope.subject_account_id = Some(AccountId::from_bytes([8; 32]));
        }
        other.unsigned.operation_id =
            derive_room_scoped_operation_id(&other.unsigned.id_body).unwrap();
        assert!(matches!(
            decode_room_scoped_control_action(&other),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
}

#[test]
fn target_invite_acceptance_time_is_strict_and_default_lifetime_is_not_a_limit() {
    let payload = target_invite();
    let action = RoomScopedControlAction::target_invite_created(&payload).unwrap();
    let operation = envelope(&action, false);
    assert_eq!(default_room_target_invite_expiry(1000), Some(604_801_000));
    assert_eq!(default_room_target_invite_expiry(u64::MAX), None);
    assert!(matches!(
        validate_target_invite_acceptance_time(&operation, 999),
        Err(RoomTargetInviteTimeError::BeforeIssue)
    ));
    for accepted in [1000, payload.expires_at_ms - 1] {
        validate_target_invite_acceptance_time(&operation, accepted).unwrap();
    }
    for accepted in [payload.expires_at_ms, payload.expires_at_ms + 1] {
        assert!(matches!(
            validate_target_invite_acceptance_time(&operation, accepted),
            Err(RoomTargetInviteTimeError::Expired)
        ));
    }
    for expires in [1001, u64::MAX] {
        let custom = RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
            expires_at_ms: expires,
            ..payload.clone()
        })
        .unwrap();
        decode_room_scoped_control_action(&envelope(&custom, false)).unwrap();
    }
    let maximum = RoomTargetInviteAction {
        expires_at_ms: u64::MAX,
        ..payload.clone()
    };
    assert_eq!(
        encode_canonical_body(&maximum).unwrap().len(),
        hub_core::limits::ROOM_TARGET_INVITE_BODY_BYTES
    );
    for created in [payload.expires_at_ms, payload.expires_at_ms + 1] {
        let mut invalid = operation.clone();
        invalid.unsigned.id_body.created_at_ms = created;
        invalid.unsigned.operation_id =
            derive_room_scoped_operation_id(&invalid.unsigned.id_body).unwrap();
        assert!(matches!(
            decode_room_scoped_control_action(&invalid),
            Err(RoomScopedControlDecodeError::InvalidInviteWindow)
        ));
    }
    assert!(matches!(
        validate_target_invite_acceptance_time(
            &envelope(
                &RoomScopedControlAction::observed_unban(&unban()).unwrap(),
                false
            ),
            1000
        ),
        Err(RoomTargetInviteTimeError::NotTargetInvite)
    ));
}

#[test]
fn target_invite_rejects_zero_and_noncanonical_payload() {
    let bytes = encode_canonical_body(&target_invite()).unwrap();
    for range in [1..33, 33..65] {
        let mut invalid = bytes.clone();
        invalid[range].fill(0);
        assert!(decode_canonical_body::<RoomTargetInviteAction>(&invalid).is_err());
    }
    let mut zero_expiry = bytes[..65].to_vec();
    zero_expiry.push(0);
    assert!(decode_canonical_body::<RoomTargetInviteAction>(&zero_expiry).is_err());
    for version in [0, 2] {
        let mut invalid = bytes.clone();
        invalid[0] = version;
        assert!(decode_canonical_body::<RoomTargetInviteAction>(&invalid).is_err());
    }
    let mut overlong = bytes.clone();
    overlong[0] = 0x81;
    overlong.insert(1, 0);
    assert!(decode_canonical_body::<RoomTargetInviteAction>(&overlong).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomTargetInviteAction>(&trailing).is_err());
    assert!(decode_canonical_body::<RoomTargetInviteAction>(&bytes[..bytes.len() - 1]).is_err());
    assert!(
        decode_canonical_body::<RoomTargetInviteAction>(
            &[0; hub_core::limits::ROOM_TARGET_INVITE_BODY_BYTES + 1]
        )
        .is_err()
    );
}

fn proof(scope: RoomScopeIdBody) -> RoomScopeProofReference {
    RoomScopeProofReference {
        scope,
        generation: RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id: derive_room_scope_id(&scope).unwrap(),
            frontier_commitment: [7; 32],
        },
    }
}

/// The header no fixture here reads: no writes, no reads, no authority.
fn empty_header() -> GovernanceHeader {
    GovernanceHeader {
        writes: BoundedVec::new(vec![]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![]).unwrap(),
    }
}

/// `action` as a GOVERNANCE operation's body (ADR 0055 plan slice S46m): a
/// governance record with the empty header, then the action.
fn governance_body(action: &RoomScopedControlAction) -> Vec<u8> {
    encode_canonical_body(&GovernanceRecord {
        header: empty_header(),
        action: action.clone(),
    })
    .unwrap()
}

/// Since plan slice S46m a GOVERNANCE body is a governance record, header
/// first: the bare action every body carried before decodes as neither the
/// record nor its action.
#[test]
fn governance_body_without_its_record_header_fails_to_decode() {
    let action = RoomScopedControlAction::denial(&ban()).unwrap();
    let recorded = envelope(&action, false);
    assert_eq!(
        decode_room_scoped_control_action(&recorded).unwrap(),
        DecodedRoomScopedControlAction::Denial(ban())
    );
    assert_eq!(
        decode_governance_record(&recorded).unwrap(),
        GovernanceRecord {
            header: empty_header(),
            action: action.clone(),
        }
    );

    let mut bare = recorded;
    bare.unsigned.id_body.operation_body =
        BoundedBytes::new(encode_canonical_body(&action).unwrap()).unwrap();
    bare.unsigned.operation_id = derive_room_scoped_operation_id(&bare.unsigned.id_body).unwrap();
    assert!(decode_room_scoped_control_action(&bare).is_err());
    assert!(decode_governance_record(&bare).is_err());
}

// Zero signature is intentional: this exercises shape/partition, not admission.
fn envelope(action: &RoomScopedControlAction, channel: bool) -> SignedRoomScopedOperation {
    let public = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    let scope = if channel {
        RoomScopeIdBody {
            kind: RoomScopeKind::CHANNEL_AUTHORITY,
            channel_id: Some(RoomChannelId::from_bytes([6; 32])),
            ..public
        }
    } else {
        public
    };
    let body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope,
        author_account_id: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_proof: proof(public),
            channel_proof: channel.then(|| proof(scope)),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        created_at_ms: 1000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(action)).unwrap(),
    };
    SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned: RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        },
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    }
}

#[test]
fn scoped_control_denials_and_cutoff_records_reject_malformed_shapes() {
    for valid in [ban(), revoke(), leave()] {
        valid.validate_shape().unwrap();
    }
    inherited().validate_shape().unwrap();

    // A kick or a leave names a nonzero membership incarnation, a ban none.
    let mut invalid = ban();
    invalid.grant_operation_id = Some(RoomOperationId::from_bytes([11; 32]));
    assert_eq!(
        invalid.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidGrant)
    );
    for kind in [
        RoomScopedDenialKind::GRANT_REVOKED,
        RoomScopedDenialKind::MEMBER_LEFT,
    ] {
        let mut invalid = ban();
        invalid.kind = kind;
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidGrant)
        );
        invalid.grant_operation_id = Some(RoomOperationId::from_bytes([0; 32]));
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidGrant)
        );
        invalid.grant_operation_id = Some(RoomOperationId::from_bytes([11; 32]));
        invalid.validate_shape().unwrap();
    }

    // Every cutoff names a nonzero chain and keeps at least one operation of
    // it up to a nonzero tip, and a list is strictly ascending by chain, so a
    // chain appears once.
    for entries in [
        vec![chain(Some(0), 10, 1)],
        vec![chain(None, 0, 1)],
        vec![RoomScopedChainCutoff {
            device_generation: 0,
            ..chain(None, 10, 1)
        }],
        vec![chain(None, 10, 0)],
        vec![RoomScopedChainCutoff {
            last_operation_id: RoomOperationId::from_bytes([0; 32]),
            ..chain(None, 10, 1)
        }],
        vec![chain(Some(14), 10, 1), chain(None, 10, 1)],
        vec![chain(None, 11, 1), chain(None, 10, 1)],
        vec![chain(None, 10, 1), chain(None, 10, 2)],
    ] {
        let record = RoomRevocationCutoffAction {
            cutoffs: cutoffs(entries.clone()),
            ..inherited()
        };
        assert_eq!(
            record.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidChainCutoffs)
        );
        let denial = RoomScopedDenialAction {
            cutoffs: cutoffs(entries),
            ..ban()
        };
        assert_eq!(
            denial.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidChainCutoffs)
        );
    }
    // A device generation alone tells two chains apart, and an empty list --
    // nothing of the subject accepted -- is a valid list.
    RoomScopedDenialAction {
        cutoffs: cutoffs(vec![
            chain(None, 10, 4),
            RoomScopedChainCutoff {
                device_generation: 2,
                ..chain(None, 10, 1)
            },
        ]),
        ..ban()
    }
    .validate_shape()
    .unwrap();
    RoomScopedDenialAction {
        cutoffs: cutoffs(Vec::new()),
        ..ban()
    }
    .validate_shape()
    .unwrap();

    let mut invalid = ban();
    invalid.subject_account_id = AccountId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&invalid).is_err());
    let mut invalid = inherited();
    invalid.revocation_id = RoomOperationId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&invalid).is_err());
    let mut invalid = inherited();
    invalid.subject_account_id = AccountId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&invalid).is_err());
}

/// A maximal chain cutoff (writer lane, `u32::MAX` generation, `u64::MAX`
/// sequence, a tip) on device `device`.
fn maximal_chain(device: u8) -> RoomScopedChainCutoff {
    RoomScopedChainCutoff {
        writer_membership_operation_id: Some(RoomOperationId::from_bytes([30; 32])),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: u32::MAX,
        author_seq: u64::MAX,
        last_operation_id: RoomOperationId::from_bytes([31; 32]),
    }
}

#[test]
fn chain_cutoff_carriers_hit_their_exact_bounds() {
    let entries: Vec<_> = (1..=ROOM_SCOPED_CHAIN_CUTOFFS as u8)
        .map(maximal_chain)
        .collect();
    let denial = RoomScopedDenialAction {
        cutoffs: cutoffs(entries.clone()),
        ..revoke()
    };
    let bytes = encode_canonical_body(&denial).unwrap();
    assert_eq!(bytes.len(), ROOM_SCOPED_DENIAL_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomScopedDenialAction>(&bytes).unwrap(),
        denial
    );

    let record = RoomRevocationCutoffAction {
        cutoffs: cutoffs(entries.clone()),
        ..inherited()
    };
    let bytes = encode_canonical_body(&record).unwrap();
    assert_eq!(bytes.len(), ROOM_REVOCATION_CUTOFF_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomRevocationCutoffAction>(&bytes).unwrap(),
        record
    );
    // Each maximal entry costs exactly its own bound.
    let shorter = RoomRevocationCutoffAction {
        cutoffs: cutoffs(entries[1..].to_vec()),
        ..record
    };
    assert_eq!(
        bytes.len() - encode_canonical_body(&shorter).unwrap().len(),
        ROOM_SCOPED_CHAIN_CUTOFF_BYTES
    );
    let mut excessive = entries;
    excessive.push(maximal_chain(ROOM_SCOPED_CHAIN_CUTOFFS as u8 + 1));
    assert!(RoomScopedChainCutoffs::new(excessive).is_err());

    let ids: Vec<_> = (1..=ROOM_SCOPED_OBSERVED_BANS)
        .map(|i| RoomOperationId::from_bytes([i as u8; 32]))
        .collect();
    let full = RoomObservedUnbanAction {
        observed_ban_ids: BoundedVec::new(ids).unwrap(),
        ..unban()
    };
    assert_eq!(
        encode_canonical_body(&full).unwrap().len(),
        ROOM_OBSERVED_UNBAN_ACTION_BYTES
    );
}

#[test]
fn scoped_denial_context_binds_a_leave_to_its_own_subject() {
    // `envelope` authors as account [2; 32], the subject of `leave()`.
    let own_leave = envelope(&RoomScopedControlAction::denial(&leave()).unwrap(), false);
    validate_scoped_denial_context(&own_leave).unwrap();
    let foreign_leave = RoomScopedDenialAction {
        subject_account_id: AccountId::from_bytes([8; 32]),
        ..leave()
    };
    assert!(matches!(
        validate_scoped_denial_context(&envelope(
            &RoomScopedControlAction::denial(&foreign_leave).unwrap(),
            false
        )),
        Err(RoomScopedDenialContextError::BindingMismatch)
    ));
    for denial in [ban(), revoke()] {
        validate_scoped_denial_context(&envelope(
            &RoomScopedControlAction::denial(&denial).unwrap(),
            false,
        ))
        .unwrap();
        // Kicking or banning oneself is not a thing: that is a leave.
        let own = RoomScopedDenialAction {
            subject_account_id: AccountId::from_bytes([2; 32]),
            ..denial
        };
        assert!(matches!(
            validate_scoped_denial_context(&envelope(
                &RoomScopedControlAction::denial(&own).unwrap(),
                false
            )),
            Err(RoomScopedDenialContextError::BindingMismatch)
        ));
    }
    assert!(matches!(
        validate_scoped_denial_context(&envelope(
            &RoomScopedControlAction::observed_unban(&unban()).unwrap(),
            false
        )),
        Err(RoomScopedDenialContextError::WrongAction)
    ));
}

/// Moves `operation` into `room`: its scope, both proofs and its id.
fn move_to_room(operation: &mut SignedRoomScopedOperation, room: RoomId) {
    let body = &mut operation.unsigned.id_body;
    body.scope.room_id = room;
    let space = &mut body.authority.space_proof;
    space.scope.room_id = room;
    space.generation.scope_id = derive_room_scope_id(&space.scope).unwrap();
    if let Some(channel) = body.authority.channel_proof.as_mut() {
        channel.scope.room_id = room;
        channel.generation.scope_id = derive_room_scope_id(&channel.scope).unwrap();
    }
    operation.unsigned.operation_id =
        derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
}

/// A channel's revocation cutoff record for `revocation_id` of `subject`.
fn record_for(
    revocation_id: RoomOperationId,
    subject_account_id: AccountId,
) -> SignedRoomScopedOperation {
    let record = RoomRevocationCutoffAction {
        revocation_id,
        subject_account_id,
        ..inherited()
    };
    envelope(
        &RoomScopedControlAction::revocation_cutoff(&record).unwrap(),
        true,
    )
}

#[test]
fn revocation_cutoff_context_binds_a_record_to_its_space_denial() {
    let subject = AccountId::from_bytes([8; 32]);
    let denial = envelope(&RoomScopedControlAction::denial(&ban()).unwrap(), false);
    let record = record_for(denial.unsigned.operation_id, subject);
    validate_revocation_cutoff_context(&denial, &record).unwrap();

    let mut foreign_room = record.clone();
    move_to_room(&mut foreign_room, RoomId::from_bytes([22; 32]));
    for record in [
        record_for(RoomOperationId::from_bytes([13; 32]), subject),
        record_for(denial.unsigned.operation_id, AccountId::from_bytes([9; 32])),
        foreign_room,
    ] {
        assert!(matches!(
            validate_revocation_cutoff_context(&denial, &record),
            Err(RoomScopedDenialContextError::BindingMismatch)
        ));
    }
    assert!(matches!(
        validate_revocation_cutoff_context(&record, &denial),
        Err(RoomScopedDenialContextError::WrongAction)
    ));
}

/// A record binds a role or Admin revocation too (ADR 0055 owner decision
/// 33): an unassignment, an update, a deletion or an Admin removal of the same
/// room, naming any subject, since only a reducer knows whose grants it took.
/// A role definition, an assignment, an appointment or an invite takes
/// nothing and binds no record.
#[test]
fn revocation_cutoff_context_binds_a_record_to_a_role_or_admin_revocation() {
    let subject = AccountId::from_bytes([9; 32]);
    for revocation in [
        RoomScopedControlAction::role_unassigned(&role_unassigned()),
        RoomScopedControlAction::role_updated(&role_updated()),
        RoomScopedControlAction::role_deleted(&role_deleted()),
        RoomScopedControlAction::admin_removed(&admin_removed()),
    ] {
        let revocation = envelope(&revocation.unwrap(), false);
        let record = record_for(revocation.unsigned.operation_id, subject);
        validate_revocation_cutoff_context(&revocation, &record).unwrap();
        let mut foreign_room = record.clone();
        move_to_room(&mut foreign_room, RoomId::from_bytes([22; 32]));
        let stray = record_for(RoomOperationId::from_bytes([13; 32]), subject);
        for record in [&foreign_room, &stray] {
            assert!(matches!(
                validate_revocation_cutoff_context(&revocation, record),
                Err(RoomScopedDenialContextError::BindingMismatch)
            ));
        }
    }
    for grant in [
        RoomScopedControlAction::role_defined(&role_defined()),
        RoomScopedControlAction::role_assigned(&role_assigned()),
        RoomScopedControlAction::admin_appointed(&admin_appointed()),
        RoomScopedControlAction::target_invite_created(&target_invite()),
    ] {
        let grant = envelope(&grant.unwrap(), false);
        let record = record_for(grant.unsigned.operation_id, subject);
        assert!(matches!(
            validate_revocation_cutoff_context(&grant, &record),
            Err(RoomScopedDenialContextError::WrongAction)
        ));
    }
}

#[test]
fn revocation_cutoff_kind_code_is_three() {
    assert_eq!(RoomScopedControlKind::REVOCATION_CUTOFF.code(), 3);
    assert_eq!(
        RoomScopedControlKind::from_code(3).unwrap(),
        RoomScopedControlKind::REVOCATION_CUTOFF
    );
    let action = RoomScopedControlAction::revocation_cutoff(&inherited()).unwrap();
    assert_eq!(action.kind, RoomScopedControlKind::REVOCATION_CUTOFF);
    assert_eq!(
        decode_room_scoped_control_action(&envelope(&action, true)).unwrap(),
        DecodedRoomScopedControlAction::RevocationCutoff(inherited())
    );
}

#[test]
fn scoped_control_unban_requires_a_bounded_canonical_observed_set() {
    unban().validate_shape().unwrap();
    for ids in [
        vec![],
        vec![[0; 32]],
        vec![[11; 32], [11; 32]],
        vec![[12; 32], [11; 32]],
    ] {
        let invalid = RoomObservedUnbanAction {
            observed_ban_ids: BoundedVec::new(
                ids.into_iter().map(RoomOperationId::from_bytes).collect(),
            )
            .unwrap(),
            ..unban()
        };
        assert!(encode_canonical_body(&invalid).is_err());
    }
    let ids: Vec<_> = (1..=ROOM_SCOPED_OBSERVED_BANS)
        .map(|i| RoomOperationId::from_bytes([i as u8; 32]))
        .collect();
    let full = RoomObservedUnbanAction {
        observed_ban_ids: BoundedVec::new(ids.clone()).unwrap(),
        ..unban()
    };
    let bytes = encode_canonical_body(&full).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomObservedUnbanAction>(&bytes).unwrap(),
        full
    );
    let mut excessive = ids;
    excessive.push(RoomOperationId::from_bytes([129; 32]));
    assert!(BoundedVec::<_, ROOM_SCOPED_OBSERVED_BANS>::new(excessive).is_err());
}

#[test]
fn scoped_control_partition_checks_keep_bans_public_and_cutoffs_private() {
    let ban_action = RoomScopedControlAction::denial(&ban()).unwrap();
    let leave_action = RoomScopedControlAction::denial(&leave()).unwrap();
    // A kick is Space-wide too: a channel's own access ends through
    // CHANNEL_ACCESS_REVOKED (ADR 0055 plan slice S34c).
    let revoke_action = RoomScopedControlAction::denial(&revoke()).unwrap();
    let unban = RoomScopedControlAction::observed_unban(&unban()).unwrap();
    let inherited = RoomScopedControlAction::revocation_cutoff(&inherited()).unwrap();
    for action in [&ban_action, &leave_action, &revoke_action, &unban] {
        assert!(decode_room_scoped_control_action(&envelope(action, false)).is_ok());
        assert!(matches!(
            decode_room_scoped_control_action(&envelope(action, true)),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
    assert!(decode_room_scoped_control_action(&envelope(&inherited, true)).is_ok());
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&inherited, false)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
    // A Space-scope denial names no writer lane: that would carry channel
    // information into the Space scope (ADR 0055 owner decision 28).
    let lane_ban = RoomScopedControlAction::denial(&RoomScopedDenialAction {
        cutoffs: cutoffs(vec![chain(None, 10, 3), chain(Some(14), 10, 1)]),
        ..ban()
    })
    .unwrap();
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&lane_ban, false)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
    for kind in [RoomScopeKind::ADMIN_CONTROL, RoomScopeKind::ACCOUNT_CATALOG] {
        let mut other = envelope(&ban_action, false);
        other.unsigned.id_body.scope.kind = kind;
        if kind == RoomScopeKind::ACCOUNT_CATALOG {
            other.unsigned.id_body.scope.subject_account_id = Some(AccountId::from_bytes([8; 32]));
        }
        other.unsigned.operation_id =
            derive_room_scoped_operation_id(&other.unsigned.id_body).unwrap();
        assert!(matches!(
            decode_room_scoped_control_action(&other),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
}

#[test]
fn scoped_control_rejects_unknown_kinds_and_noncanonical_payloads() {
    // 10 is CHANNEL_KEY_EPOCH since owner decision 20; 11-14 are
    // CATEGORY_CREATED/CATEGORY_UPDATED/CATEGORY_ARCHIVED/
    // CHANNEL_PLACEMENT_SET since plan slice S20; 15 is SPACE_AVATAR_SET
    // since plan slice S24a; 16 is SPACE_JOIN_POLICY_SET since plan slice
    // S25a; 17 was CHANNEL_KEY_EPOCH_SEALED from plan slice S27b1 until
    // S46a retired it; 18-24 are the role and Admin controls since plan slice
    // S33a, owner decision 30; 25 is CHANNEL_ACCESS_REVOKED since plan slice
    // S34c, owner decision 32; 26 is SPACE_MAILBOX_ROUTE since plan milestone
    // M07; 27 is SPACE_HISTORY_POLICY_SET since plan slice S35; 28-33 are
    // the channel and Space settings and pins since plan slice S41a; 34 is
    // DEVICE_REVOKED since plan slice S37g, owner decision 88; 35 is
    // OWNERSHIP_TRANSFERRED since plan slice S38; 36-38 are the word filter
    // and its approvals since test round 1, T34; 39 is the first unassigned
    // code.
    for code in [0, 39, u16::MAX] {
        assert!(matches!(
            RoomScopedControlKind::from_code(code),
            Err(RoomScopedControlShapeError::UnknownKind(unknown)) if unknown == code
        ));
    }
    assert!(matches!(
        RoomScopedControlKind::from_code(17),
        Err(RoomScopedControlShapeError::ReservedKind(17))
    ));
    // 3 is MEMBER_LEFT since ADR 0055 owner decision 28.
    for code in [0, 4, u16::MAX] {
        assert!(RoomScopedDenialKind::from_code(code).is_err());
    }
    assert_eq!(RoomScopedDenialKind::MEMBER_LEFT.code(), 3);
    let action = RoomScopedControlAction::denial(&ban()).unwrap();
    let bytes = encode_canonical_body(&action).unwrap();
    let mut wrong_version = bytes.clone();
    wrong_version[0] = 2;
    assert!(decode_canonical_body::<RoomScopedControlAction>(&wrong_version).is_err());
    assert!(decode_canonical_body::<RoomScopedControlAction>(&bytes[..bytes.len() - 1]).is_err());
    assert!(
        decode_canonical_body::<RoomScopedControlAction>(&vec![
            0;
            ROOM_SCOPED_CONTROL_BODY_BYTES + 9
        ])
        .is_err()
    );
    let mut nested_trailing = action.clone();
    let mut nested = nested_trailing.body.as_slice().to_vec();
    nested.push(0);
    nested_trailing.body = BoundedBytes::new(nested).unwrap();
    assert!(encode_canonical_body(&nested_trailing).is_err());
    let mut invalid = bytes.clone();
    invalid[1] = 8;
    assert!(decode_canonical_body::<RoomScopedControlAction>(&invalid).is_err());
    // A kind this build does not know leaves the wrapper well formed, and its
    // action unknown (P-FORWARD-COMPAT D3).
    let mut unknown = bytes.clone();
    unknown[1] = 0;
    let wrapper = decode_canonical_body::<RoomScopedControlAction>(&unknown).unwrap();
    assert!(matches!(
        wrapper.decode(),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(0)))
    ));
    let mut trailing = bytes;
    trailing.push(0);
    assert!(decode_canonical_body::<RoomScopedControlAction>(&trailing).is_err());
    let mut invalid = envelope(&action, false);
    invalid.unsigned.id_body.operation_kind = RoomOperationKind::MESSAGE;
    invalid.unsigned.operation_id =
        derive_room_scoped_operation_id(&invalid.unsigned.id_body).unwrap();
    assert!(matches!(
        decode_room_scoped_control_action(&invalid),
        Err(RoomScopedControlDecodeError::InvalidEnvelope)
    ));
}

// ADR 0055 plan slice S34c, owner decision 32: channel access grants to a
// member incarnation, a role or everyone, and their revocations.

/// Member `[8; 32]`'s membership incarnation `[11; 32]`.
fn member_grantee() -> RoomChannelAccessGrantee {
    RoomChannelAccessGrantee::Member {
        account_id: AccountId::from_bytes([8; 32]),
        membership_operation_id: RoomOperationId::from_bytes([11; 32]),
    }
}

fn access_granted(
    grantee: RoomChannelAccessGrantee,
    history: RoomHistoryEntitlement,
    mode: RoomChannelAccessMode,
) -> RoomChannelAccessGrantedAction {
    RoomChannelAccessGrantedAction {
        version: WireVersion::new(),
        grantee,
        history,
        mode,
        ext: Default::default(),
    }
}

/// The largest grant: a member's, read and write.
fn member_granted() -> RoomChannelAccessGrantedAction {
    access_granted(
        member_grantee(),
        RoomHistoryEntitlement::ALL_RETAINED,
        RoomChannelAccessMode::READ_WRITE,
    )
}

/// Role `[13; 32]`'s holders, reading from the grant on.
fn role_granted() -> RoomChannelAccessGrantedAction {
    access_granted(
        RoomChannelAccessGrantee::Role {
            role_id: RoomOperationId::from_bytes([13; 32]),
        },
        RoomHistoryEntitlement::FROM_GRANT,
        RoomChannelAccessMode::READ_ONLY,
    )
}

/// Every member, reading only: an announcement channel's grant.
fn everyone_granted() -> RoomChannelAccessGrantedAction {
    access_granted(
        RoomChannelAccessGrantee::Everyone,
        RoomHistoryEntitlement::ALL_RETAINED,
        RoomChannelAccessMode::READ_ONLY,
    )
}

/// A revocation of grant `[14; 32]`.
fn access_revoked() -> RoomChannelAccessRevokedAction {
    RoomChannelAccessRevokedAction {
        version: WireVersion::new(),
        grant_operation_id: RoomOperationId::from_bytes([14; 32]),
        ext: Default::default(),
    }
}

/// One channel access fixture: its vector name, its wrapper and the action
/// the wrapper decodes to.
struct AccessControl {
    name: &'static str,
    action: RoomScopedControlAction,
    decoded: DecodedRoomScopedControlAction,
}

fn channel_access_controls() -> Vec<AccessControl> {
    let mut controls: Vec<AccessControl> = [
        ("access_member", member_granted()),
        ("access_role", role_granted()),
        ("access_everyone", everyone_granted()),
    ]
    .into_iter()
    .map(|(name, grant)| AccessControl {
        name,
        action: RoomScopedControlAction::channel_access_granted(&grant).unwrap(),
        decoded: DecodedRoomScopedControlAction::ChannelAccessGranted(grant),
    })
    .collect();
    controls.push(AccessControl {
        name: "access_revoke",
        action: RoomScopedControlAction::channel_access_revoked(&access_revoked()).unwrap(),
        decoded: DecodedRoomScopedControlAction::ChannelAccessRevoked(access_revoked()),
    });
    controls
}

#[test]
fn channel_access_controls_match_independently_assembled_canonical_vectors() {
    for AccessControl {
        name,
        action,
        decoded,
    } in channel_access_controls()
    {
        assert_eq!(
            action.body.as_slice(),
            vector(&format!("{name}.payload")),
            "{name}"
        );
        let operation = envelope(&action, true);
        assert_eq!(
            encode_canonical_body(&action).unwrap(),
            vector(&format!("{name}.wrapper")),
            "{name}"
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned.id_body).unwrap(),
            vector(&format!("{name}.body")),
            "{name}"
        );
        assert_eq!(
            operation.unsigned.operation_id.as_bytes().as_slice(),
            vector(&format!("{name}.operation_id")),
            "{name}"
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned).unwrap(),
            vector(&format!("{name}.unsigned")),
            "{name}"
        );
        assert_eq!(
            decode_room_scoped_control_action(&operation).unwrap(),
            decoded,
            "{name}"
        );
        // Channel-authority only, with the channel's own proof: the Space
        // scope never names a channel.
        assert!(matches!(
            decode_room_scoped_control_action(&envelope(&action, false)),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
        let mut no_proof = operation;
        no_proof.unsigned.id_body.authority.channel_proof = None;
        no_proof.unsigned.operation_id =
            derive_room_scoped_operation_id(&no_proof.unsigned.id_body).unwrap();
        assert!(matches!(
            decode_room_scoped_control_action(&no_proof),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
}

#[test]
fn channel_access_controls_hit_their_exact_bounds() {
    // Every closed code is one byte, so every member grant is the maximum.
    for history in [
        RoomHistoryEntitlement::ALL_RETAINED,
        RoomHistoryEntitlement::FROM_GRANT,
    ] {
        for mode in [
            RoomChannelAccessMode::READ_WRITE,
            RoomChannelAccessMode::READ_ONLY,
        ] {
            let grant = access_granted(member_grantee(), history, mode);
            let bytes = encode_canonical_body(&grant).unwrap();
            assert_eq!(bytes.len(), ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES);
            assert_eq!(
                decode_canonical_body::<RoomChannelAccessGrantedAction>(&bytes).unwrap(),
                grant
            );
        }
    }
    // A role's grant carries one id, everyone's none.
    assert_eq!(
        encode_canonical_body(&role_granted()).unwrap().len(),
        ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES - 32
    );
    assert_eq!(
        encode_canonical_body(&everyone_granted()).unwrap().len(),
        ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES - 64
    );
    assert_eq!(
        encode_canonical_body(&access_revoked()).unwrap().len(),
        ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES
    );
    let oversized = vec![1; ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES + 1];
    assert!(decode_canonical_body::<RoomChannelAccessGrantedAction>(&oversized).is_err());
    let oversized = vec![1; ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES + 1];
    assert!(decode_canonical_body::<RoomChannelAccessRevokedAction>(&oversized).is_err());
}

#[test]
fn channel_access_controls_reject_zero_selectors_and_noncanonical_payloads() {
    let rejects =
        |input: &[u8]| decode_canonical_body::<RoomChannelAccessGrantedAction>(input).is_err();
    // A member's zero account or incarnation, a zero role, a zero grant.
    let member = vector("access_member.payload");
    for range in [2..34, 34..66] {
        let mut invalid = member.clone();
        invalid[range].fill(0);
        assert!(rejects(&invalid));
    }
    let mut zero_role = vector("access_role.payload");
    zero_role[2..34].fill(0);
    assert!(rejects(&zero_role));
    let mut zero_grant = vector("access_revoke.payload");
    zero_grant[1..33].fill(0);
    assert!(decode_canonical_body::<RoomChannelAccessRevokedAction>(&zero_grant).is_err());
    for grantee in [
        RoomChannelAccessGrantee::Member {
            account_id: AccountId::from_bytes([0; 32]),
            membership_operation_id: RoomOperationId::from_bytes([11; 32]),
        },
        RoomChannelAccessGrantee::Role {
            role_id: RoomOperationId::from_bytes([0; 32]),
        },
    ] {
        assert_eq!(
            grantee.validate_shape(),
            Err(RoomScopedControlShapeError::ZeroIdentifier)
        );
    }
    // The version, the grantee's tag, the history entitlement and the mode
    // are all closed: 0 and the next unassigned code fail to decode.
    for (index, value) in [
        (0, 0),
        (0, 2),
        (1, 0),
        (1, 4),
        (66, 0),
        (66, 3),
        (67, 0),
        (67, 3),
        (67, 127),
    ] {
        let mut invalid = member.clone();
        invalid[index] = value;
        assert!(rejects(&invalid));
    }
    for index in [0, 1, 66, 67] {
        let mut overlong = member.clone();
        overlong[index] |= 0x80;
        overlong.insert(index + 1, 0);
        assert!(rejects(&overlong));
    }
    let mut trailing = member.clone();
    trailing.push(0);
    assert!(rejects(&trailing));
    assert!(rejects(&member[..member.len() - 1]));
    // Everyone's grant carries nothing after its tag: an id there is no
    // history entitlement.
    let mut everyone = vector("access_everyone.payload");
    let tail = everyone.split_off(2);
    everyone.extend([8; 32]);
    everyone.extend(tail);
    assert!(rejects(&everyone));
    let wrapper = RoomScopedControlAction {
        version: WireVersion::new(),
        kind: RoomScopedControlKind::CHANNEL_ACCESS_GRANTED,
        body: BoundedBytes::new(trailing).unwrap(),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&wrapper).is_err());
}

/// Moves `operation`, a channel-scope operation, into `channel`: its scope,
/// its channel proof and its id.
fn move_to_channel(operation: &mut SignedRoomScopedOperation, channel: RoomChannelId) {
    let body = &mut operation.unsigned.id_body;
    body.scope.channel_id = Some(channel);
    let proof = body.authority.channel_proof.as_mut().unwrap();
    proof.scope = body.scope;
    proof.generation.scope_id = derive_room_scope_id(&proof.scope).unwrap();
    operation.unsigned.operation_id =
        derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
}

#[test]
fn channel_access_revocation_context_binds_a_grant_of_its_own_channel() {
    let grant = envelope(
        &RoomScopedControlAction::channel_access_granted(&member_granted()).unwrap(),
        true,
    );
    let revocation_of = |grant_operation_id| {
        envelope(
            &RoomScopedControlAction::channel_access_revoked(&RoomChannelAccessRevokedAction {
                grant_operation_id,
                ..access_revoked()
            })
            .unwrap(),
            true,
        )
    };
    let revocation = revocation_of(grant.unsigned.operation_id);
    validate_channel_access_revocation_context(&grant, &revocation).unwrap();

    let stray = revocation_of(RoomOperationId::from_bytes([14; 32]));
    let mut other_channel = revocation.clone();
    move_to_channel(&mut other_channel, RoomChannelId::from_bytes([7; 32]));
    let mut foreign_room = revocation.clone();
    move_to_room(&mut foreign_room, RoomId::from_bytes([22; 32]));
    for revocation in [&stray, &other_channel, &foreign_room] {
        assert!(matches!(
            validate_channel_access_revocation_context(&grant, revocation),
            Err(RoomChannelAccessContextError::BindingMismatch)
        ));
    }
    // Neither stands in for the other.
    assert!(matches!(
        validate_channel_access_revocation_context(&revocation, &revocation),
        Err(RoomChannelAccessContextError::WrongAction)
    ));
    assert!(matches!(
        validate_channel_access_revocation_context(&grant, &grant),
        Err(RoomChannelAccessContextError::WrongAction)
    ));
}

/// A channel records its own access revocation (ADR 0055 plan slice S34c):
/// the record binds a revocation in its own channel's scope, never another
/// channel's, and a grant takes nothing, so no record binds it.
#[test]
fn revocation_cutoff_context_binds_a_record_to_its_channels_access_revocation() {
    let subject = AccountId::from_bytes([9; 32]);
    let revocation = envelope(
        &RoomScopedControlAction::channel_access_revoked(&access_revoked()).unwrap(),
        true,
    );
    let record = record_for(revocation.unsigned.operation_id, subject);
    validate_revocation_cutoff_context(&revocation, &record).unwrap();

    let mut other_channel = record.clone();
    move_to_channel(&mut other_channel, RoomChannelId::from_bytes([7; 32]));
    let mut foreign_room = record.clone();
    move_to_room(&mut foreign_room, RoomId::from_bytes([22; 32]));
    let stray = record_for(RoomOperationId::from_bytes([13; 32]), subject);
    for record in [&other_channel, &foreign_room, &stray] {
        assert!(matches!(
            validate_revocation_cutoff_context(&revocation, record),
            Err(RoomScopedDenialContextError::BindingMismatch)
        ));
    }
    let grant = envelope(
        &RoomScopedControlAction::channel_access_granted(&everyone_granted()).unwrap(),
        true,
    );
    let grant_record = record_for(grant.unsigned.operation_id, subject);
    assert!(matches!(
        validate_revocation_cutoff_context(&grant, &grant_record),
        Err(RoomScopedDenialContextError::WrongAction)
    ));
}

#[test]
fn channel_access_revoked_kind_code_is_twenty_five() {
    assert_eq!(RoomScopedControlKind::CHANNEL_ACCESS_REVOKED.code(), 25);
    assert_eq!(
        RoomScopedControlKind::from_code(25).unwrap(),
        RoomScopedControlKind::CHANNEL_ACCESS_REVOKED
    );
    // 26 is SPACE_MAILBOX_ROUTE since plan milestone M07.
    assert_eq!(
        RoomScopedControlKind::from_code(26).unwrap(),
        RoomScopedControlKind::SPACE_MAILBOX_ROUTE
    );
    assert_eq!(RoomChannelAccessMode::READ_WRITE.code(), 1);
    assert_eq!(RoomChannelAccessMode::READ_ONLY.code(), 2);
    for code in [0, 3, u16::MAX] {
        assert!(RoomChannelAccessMode::from_code(code).is_err());
    }
}

// ADR 0055 plan slice S24a: the members-only Space avatar.

fn maximal_space_avatar_image() -> RoomAvatarContentRef {
    RoomAvatarContentRef {
        version: WireVersion::new(),
        branding_id: RoomBrandingId::from_bytes([0xAA; 32]),
        blob_hash: RoomBrandingBlobHash::from_bytes([0xBB; 32]),
        encoded_bytes: ROOM_AVATAR_ENCODED_BYTES as u32,
        media_type: RoomAvatarMediaType::PNG,
        pixel_width: ROOM_AVATAR_MAX_DIMENSION,
        pixel_height: ROOM_AVATAR_MAX_DIMENSION,
    }
}

/// A maximal-size, shape-valid `RoomScopedSpaceAvatar`: `ciphertext_bytes` is
/// derived with the exact same formula `RoomScopedSpaceAvatar::validate_shape`
/// checks it against (one content-container chunk at this encoded size), so
/// this fixture can never silently drift from that formula.
fn maximal_space_avatar() -> RoomScopedSpaceAvatar {
    let image = maximal_space_avatar_image();
    let chunk_count = content_chunk_count(u64::from(image.encoded_bytes)).unwrap();
    let ciphertext_bytes = CONTENT_CONTAINER_PREFIX_BYTES as u64
        + u64::from(image.encoded_bytes)
        + chunk_count * CONTENT_AEAD_TAG_BYTES as u64;
    RoomScopedSpaceAvatar {
        version: WireVersion::new(),
        image,
        content_key: RoomScopedSpaceAvatarKey::from_bytes([0xCC; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0xDD; 32]),
        ciphertext_bytes,
    }
}

#[test]
fn space_avatar_set_round_trips_with_and_without_an_avatar_and_hits_its_exact_bound() {
    let avatar = maximal_space_avatar();
    avatar.validate_shape().unwrap();

    let with_avatar = RoomSpaceAvatarSetAction {
        version: WireVersion::new(),
        avatar: Some(avatar),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&with_avatar).unwrap();
    assert_eq!(bytes.len(), ROOM_SPACE_AVATAR_SET_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomSpaceAvatarSetAction>(&bytes).unwrap(),
        with_avatar
    );

    // A cleared avatar is a valid, strictly smaller body: no avatar at all.
    let cleared = RoomSpaceAvatarSetAction {
        version: WireVersion::new(),
        avatar: None,
        ext: Default::default(),
    };
    let cleared_bytes = encode_canonical_body(&cleared).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomSpaceAvatarSetAction>(&cleared_bytes).unwrap(),
        cleared
    );
    assert!(cleared_bytes.len() < bytes.len());

    // Space-governance only: an otherwise identical channel-scoped envelope
    // is out of partition -- only current members (and an invitee during its
    // join exchange) ever see this action's content key.
    let action = RoomScopedControlAction::space_avatar_set(&with_avatar).unwrap();
    let operation = envelope(&action, false);
    assert_eq!(
        decode_room_scoped_control_action(&operation).unwrap(),
        DecodedRoomScopedControlAction::SpaceAvatarSet(with_avatar)
    );
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&action, true)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
}

#[test]
fn space_avatar_set_rejects_zero_key_zero_hash_inconsistent_size_and_bad_image() {
    let valid = maximal_space_avatar();
    valid.validate_shape().unwrap();

    let mut zero_key = valid.clone();
    zero_key.content_key = RoomScopedSpaceAvatarKey::from_bytes([0; 32]);
    assert_eq!(
        zero_key.validate_shape(),
        Err(RoomScopedControlShapeError::ZeroIdentifier)
    );

    let mut zero_hash = valid.clone();
    zero_hash.ciphertext_blob_hash = CiphertextBlobHash::from_bytes([0; 32]);
    assert_eq!(
        zero_hash.validate_shape(),
        Err(RoomScopedControlShapeError::ZeroIdentifier)
    );

    let mut short_ciphertext = valid.clone();
    short_ciphertext.ciphertext_bytes -= 1;
    assert_eq!(
        short_ciphertext.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidCiphertextSize)
    );

    let mut long_ciphertext = valid.clone();
    long_ciphertext.ciphertext_bytes += 1;
    assert_eq!(
        long_ciphertext.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidCiphertextSize)
    );

    let mut bad_image = valid;
    bad_image.image.encoded_bytes = 0;
    assert_eq!(
        bad_image.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidSpaceAvatarImage)
    );
}

#[test]
fn space_avatar_set_kind_code_is_fifteen() {
    // Code 16 was still unassigned when this probe was written for S24a; it
    // is SPACE_JOIN_POLICY_SET as of plan slice S25a -- see
    // `space_join_policy_set_kind_code_is_sixteen` for that probe now.
    assert_eq!(RoomScopedControlKind::SPACE_AVATAR_SET.code(), 15);
    assert!(RoomScopedControlKind::from_code(15).is_ok());
}

// ADR 0055 plan slice S25a, owner decision 23: the Space join policy.

/// Every [`RoomScopedJoinPolicy`] code is a single-byte Postcard varint, so
/// unlike `maximal_space_avatar`'s fixture there is no smaller/larger valid
/// shape for this action: every policy's encoding is already the exact
/// maximum, not just some "maximal" choice among them.
fn space_join_policy_set(policy: RoomScopedJoinPolicy) -> RoomSpaceJoinPolicySetAction {
    RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy,
        ext: Default::default(),
    }
}

#[test]
fn space_join_policy_set_round_trips_every_policy_and_hits_its_exact_bound() {
    for policy in [
        RoomScopedJoinPolicy::INVITE_ONLY,
        RoomScopedJoinPolicy::APPROVAL,
        RoomScopedJoinPolicy::OPEN,
    ] {
        let action = space_join_policy_set(policy);
        let bytes = encode_canonical_body(&action).unwrap();
        assert_eq!(bytes.len(), ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES);
        assert_eq!(
            decode_canonical_body::<RoomSpaceJoinPolicySetAction>(&bytes).unwrap(),
            action
        );

        // Space-governance only: an otherwise identical channel-scoped
        // envelope is out of partition, exactly as SPACE_AVATAR_SET's own is.
        let control = RoomScopedControlAction::space_join_policy_set(&action).unwrap();
        let operation = envelope(&control, false);
        assert_eq!(
            decode_room_scoped_control_action(&operation).unwrap(),
            DecodedRoomScopedControlAction::SpaceJoinPolicySet(action)
        );
        assert!(matches!(
            decode_room_scoped_control_action(&envelope(&control, true)),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
}

#[test]
fn space_join_policy_set_rejects_unknown_policy_codes() {
    let bytes =
        encode_canonical_body(&space_join_policy_set(RoomScopedJoinPolicy::INVITE_ONLY)).unwrap();
    // Byte 1 is the policy code; 0 and 4 are both outside the closed
    // INVITE_ONLY(1)/APPROVAL(2)/OPEN(3) range.
    for invalid_code in [0u8, 4u8] {
        let mut invalid = bytes.clone();
        invalid[1] = invalid_code;
        assert!(matches!(
            decode_canonical_body::<RoomSpaceJoinPolicySetAction>(&invalid),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) if code == u16::from(invalid_code)
        ));
    }
}

#[test]
fn space_join_policy_set_kind_code_is_sixteen() {
    // Code 17 was still unassigned when this probe was written for S25a; it
    // was CHANNEL_KEY_EPOCH_SEALED from plan slice S27b1 until S46a retired
    // it -- see `retired_channel_key_epoch_sealed_code_seventeen_is_reserved`.
    assert_eq!(RoomScopedControlKind::SPACE_JOIN_POLICY_SET.code(), 16);
    assert!(RoomScopedControlKind::from_code(16).is_ok());
}

// ADR 0055 plan slice S46a (decision 95): sealed epoch keys travel in the
// sealer's writer lane (`KEYS_SEALED_V2`, see `room_scoped_writer.rs`), and
// the control code that carried them before is reserved.

#[test]
fn retired_channel_key_epoch_sealed_code_seventeen_is_reserved() {
    assert_eq!(RoomScopedControlKind::RESERVED, &[17]);
    assert!(RoomScopedControlKind::is_reserved(17));
    for code in [16, 18] {
        assert!(!RoomScopedControlKind::is_reserved(code));
    }
    assert!(matches!(
        RoomScopedControlKind::from_code(17),
        Err(RoomScopedControlShapeError::ReservedKind(17))
    ));
    assert!(postcard::from_bytes::<RoomScopedControlKind>(&[17]).is_err());
    // A control envelope naming 17, however well formed its body, is refused
    // as malformed, never read as a newer build's unknown action: the kind is
    // the envelope's second field, after its version.
    let action = RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy: RoomScopedJoinPolicy::OPEN,
        ext: Default::default(),
    })
    .unwrap();
    let mut bytes = encode_canonical_body(&action).unwrap();
    assert_eq!(bytes[1], 16);
    bytes[1] = 17;
    let decoded = decode_canonical_body::<RoomScopedControlAction>(&bytes);
    assert!(decoded.is_err());
    assert!(!matches!(decoded, Err(CanonicalWireError::Unknown(_))));
}

// ADR 0055 plan slice S33a, owner decision 30: roles and the system Admin
// class.

fn role_name(name: &str) -> RoomChannelName {
    RoomChannelName::new(name.to_string()).unwrap()
}

/// `delete_others_messages`, `kick` and `ban`: 208, a two-byte varint.
fn moderator_permissions() -> RoomPermissions {
    RoomPermissions::from_bits(
        RoomPermissions::DELETE_OTHERS_MESSAGES.bits()
            | RoomPermissions::KICK.bits()
            | RoomPermissions::BAN.bits(),
    )
}

fn role_badge(id: &str) -> RoomIconId {
    RoomIconId::new(id.to_string()).unwrap()
}

/// A hoisted role coloured `0x3498DB` (the four-byte varint db b1 d2 01)
/// with the `crossed-swords` badge.
fn role_defined() -> RoomRoleDefinedAction {
    RoomRoleDefinedAction {
        version: WireVersion::new(),
        name: role_name("Moderators"),
        permissions: moderator_permissions(),
        color: Some(RoomRoleColor::new(0x3498DB).unwrap()),
        badge: Some(role_badge("crossed-swords")),
        hoist: true,
        ext: Default::default(),
    }
}

/// An update of role `[13; 32]`, renamed, cut down to `kick`, its colour
/// and badge cleared and no longer hoisted.
fn role_updated() -> RoomRoleUpdatedAction {
    RoomRoleUpdatedAction {
        version: WireVersion::new(),
        role_id: RoomOperationId::from_bytes([13; 32]),
        name: role_name("Mods"),
        permissions: RoomPermissions::KICK,
        color: None,
        badge: None,
        hoist: false,
        ext: Default::default(),
    }
}

fn role_deleted() -> RoomRoleDeletedAction {
    RoomRoleDeletedAction {
        version: WireVersion::new(),
        role_id: RoomOperationId::from_bytes([13; 32]),
        ext: Default::default(),
    }
}

/// Role `[13; 32]` for account `[8; 32]`'s membership incarnation
/// `[11; 32]`.
fn role_assigned() -> RoomRoleAssignedAction {
    RoomRoleAssignedAction {
        version: WireVersion::new(),
        role_id: RoomOperationId::from_bytes([13; 32]),
        subject_account_id: AccountId::from_bytes([8; 32]),
        subject_membership_operation_id: RoomOperationId::from_bytes([11; 32]),
        ext: Default::default(),
    }
}

fn role_unassigned() -> RoomRoleUnassignedAction {
    RoomRoleUnassignedAction {
        version: WireVersion::new(),
        assignment_operation_id: RoomOperationId::from_bytes([14; 32]),
        ext: Default::default(),
    }
}

fn admin_appointed() -> RoomAdminAppointedAction {
    RoomAdminAppointedAction {
        version: WireVersion::new(),
        subject_account_id: AccountId::from_bytes([8; 32]),
        subject_membership_operation_id: RoomOperationId::from_bytes([11; 32]),
        ext: Default::default(),
    }
}

fn admin_removed() -> RoomAdminRemovedAction {
    RoomAdminRemovedAction {
        version: WireVersion::new(),
        appointment_operation_id: RoomOperationId::from_bytes([15; 32]),
        ext: Default::default(),
    }
}

/// One role or Admin control fixture: its vector name, its wrapper and the
/// action the wrapper decodes to.
struct RoleControl {
    name: &'static str,
    action: RoomScopedControlAction,
    decoded: DecodedRoomScopedControlAction,
}

fn role_and_admin_controls() -> Vec<RoleControl> {
    vec![
        RoleControl {
            name: "role_define",
            action: RoomScopedControlAction::role_defined(&role_defined()).unwrap(),
            decoded: DecodedRoomScopedControlAction::RoleDefined(role_defined()),
        },
        RoleControl {
            name: "role_update",
            action: RoomScopedControlAction::role_updated(&role_updated()).unwrap(),
            decoded: DecodedRoomScopedControlAction::RoleUpdated(role_updated()),
        },
        RoleControl {
            name: "role_delete",
            action: RoomScopedControlAction::role_deleted(&role_deleted()).unwrap(),
            decoded: DecodedRoomScopedControlAction::RoleDeleted(role_deleted()),
        },
        RoleControl {
            name: "role_assign",
            action: RoomScopedControlAction::role_assigned(&role_assigned()).unwrap(),
            decoded: DecodedRoomScopedControlAction::RoleAssigned(role_assigned()),
        },
        RoleControl {
            name: "role_unassign",
            action: RoomScopedControlAction::role_unassigned(&role_unassigned()).unwrap(),
            decoded: DecodedRoomScopedControlAction::RoleUnassigned(role_unassigned()),
        },
        RoleControl {
            name: "admin_appoint",
            action: RoomScopedControlAction::admin_appointed(&admin_appointed()).unwrap(),
            decoded: DecodedRoomScopedControlAction::AdminAppointed(admin_appointed()),
        },
        RoleControl {
            name: "admin_remove",
            action: RoomScopedControlAction::admin_removed(&admin_removed()).unwrap(),
            decoded: DecodedRoomScopedControlAction::AdminRemoved(admin_removed()),
        },
    ]
}

#[test]
fn role_and_admin_controls_match_independently_assembled_canonical_vectors() {
    for RoleControl {
        name,
        action,
        decoded,
    } in role_and_admin_controls()
    {
        assert_eq!(
            action.body.as_slice(),
            vector(&format!("{name}.payload")),
            "{name}"
        );
        let operation = envelope(&action, false);
        assert_eq!(
            encode_canonical_body(&action).unwrap(),
            vector(&format!("{name}.wrapper")),
            "{name}"
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned.id_body).unwrap(),
            vector(&format!("{name}.body")),
            "{name}"
        );
        assert_eq!(
            operation.unsigned.operation_id.as_bytes().as_slice(),
            vector(&format!("{name}.operation_id")),
            "{name}"
        );
        assert_eq!(
            encode_canonical_body(&operation.unsigned).unwrap(),
            vector(&format!("{name}.unsigned")),
            "{name}"
        );
        assert_eq!(
            decode_room_scoped_control_action(&operation).unwrap(),
            decoded,
            "{name}"
        );
        // Space-wide governance only: roles and the Admin class name no
        // channel, so a channel-scoped envelope is out of partition.
        assert!(matches!(
            decode_room_scoped_control_action(&envelope(&action, true)),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
}

#[test]
fn role_and_admin_controls_hit_their_exact_bounds() {
    let longest = role_name(&"m".repeat(ROOM_CHANNEL_NAME_BYTES));
    let white = Some(RoomRoleColor::new(RoomRoleColor::MAX_RGB).unwrap());
    let widest = Some(role_badge(&"b".repeat(ROOM_ICON_ID_BYTES)));
    // Every bit set, unknown ones included: a mask keeps them, so they count.
    let full_mask = RoomPermissions::from_bits(u64::MAX);
    let defined = RoomRoleDefinedAction {
        name: longest.clone(),
        permissions: full_mask,
        color: white,
        badge: widest.clone(),
        ..role_defined()
    };
    let updated = RoomRoleUpdatedAction {
        name: longest,
        permissions: full_mask,
        color: white,
        badge: widest,
        hoist: true,
        ..role_updated()
    };
    for (bytes, bound) in [
        (
            encode_canonical_body(&defined).unwrap(),
            ROOM_ROLE_DEFINED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&updated).unwrap(),
            ROOM_ROLE_UPDATED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&role_deleted()).unwrap(),
            ROOM_ROLE_DELETED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&role_assigned()).unwrap(),
            ROOM_ROLE_ASSIGNED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&role_unassigned()).unwrap(),
            ROOM_ROLE_UNASSIGNED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&admin_appointed()).unwrap(),
            ROOM_ADMIN_APPOINTED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&admin_removed()).unwrap(),
            ROOM_ADMIN_REMOVED_ACTION_BYTES,
        ),
    ] {
        assert_eq!(bytes.len(), bound);
    }
    let bytes = encode_canonical_body(&defined).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomRoleDefinedAction>(&bytes).unwrap(),
        defined
    );
    let bytes = encode_canonical_body(&updated).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomRoleUpdatedAction>(&bytes).unwrap(),
        updated
    );
    // A name one byte longer is no bounded name at all, and nothing past a
    // bound decodes.
    assert!(RoomChannelName::new("m".repeat(ROOM_CHANNEL_NAME_BYTES + 1)).is_err());
    let oversized = vec![1; ROOM_ROLE_DEFINED_ACTION_BYTES + SMALL_EXTENSION_BYTES + 1];
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(&oversized).is_err());
    let oversized = vec![1; ROOM_ROLE_UPDATED_ACTION_BYTES + SMALL_EXTENSION_BYTES + 1];
    assert!(decode_canonical_body::<RoomRoleUpdatedAction>(&oversized).is_err());
}

#[test]
fn role_and_admin_controls_reject_malformed_shapes() {
    role_defined().validate_shape().unwrap();
    role_updated().validate_shape().unwrap();
    role_deleted().validate_shape().unwrap();
    role_assigned().validate_shape().unwrap();
    role_unassigned().validate_shape().unwrap();
    admin_appointed().validate_shape().unwrap();
    admin_removed().validate_shape().unwrap();

    // A role name is a display name, like a channel's.
    for name in ["", " Mods", "Mods ", "Mo\nds"] {
        let defined = RoomRoleDefinedAction {
            name: role_name(name),
            ..role_defined()
        };
        assert_eq!(
            defined.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidDisplayName)
        );
        let updated = RoomRoleUpdatedAction {
            name: role_name(name),
            ..role_updated()
        };
        assert_eq!(
            updated.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidDisplayName)
        );
    }

    let zero_operation = RoomOperationId::from_bytes([0; 32]);
    let zero_account = AccountId::from_bytes([0; 32]);
    for invalid in [
        RoomRoleUpdatedAction {
            role_id: zero_operation,
            ..role_updated()
        }
        .validate_shape(),
        RoomRoleDeletedAction {
            role_id: zero_operation,
            ..role_deleted()
        }
        .validate_shape(),
        RoomRoleAssignedAction {
            role_id: zero_operation,
            ..role_assigned()
        }
        .validate_shape(),
        RoomRoleAssignedAction {
            subject_account_id: zero_account,
            ..role_assigned()
        }
        .validate_shape(),
        RoomRoleAssignedAction {
            subject_membership_operation_id: zero_operation,
            ..role_assigned()
        }
        .validate_shape(),
        RoomRoleUnassignedAction {
            assignment_operation_id: zero_operation,
            ..role_unassigned()
        }
        .validate_shape(),
        RoomAdminAppointedAction {
            subject_account_id: zero_account,
            ..admin_appointed()
        }
        .validate_shape(),
        RoomAdminAppointedAction {
            subject_membership_operation_id: zero_operation,
            ..admin_appointed()
        }
        .validate_shape(),
        RoomAdminRemovedAction {
            appointment_operation_id: zero_operation,
            ..admin_removed()
        }
        .validate_shape(),
    ] {
        assert_eq!(invalid, Err(RoomScopedControlShapeError::ZeroIdentifier));
    }

    // The mask is open (P-FORWARD-COMPAT D8): bit 14 (0x4000, the
    // three-byte varint 80 80 01, in place of the vector's two-byte mask) is
    // no permission this build knows, so it is kept, re-encodes as received
    // and grants nothing. The mask follows the version and the
    // length-prefixed name: "Moderators" in the definition, "Mods" after the
    // role id in the update.
    let defined = vector("role_define.payload");
    let mut unknown_bit = defined.clone();
    let mask_at = 1 + 1 + "Moderators".len();
    unknown_bit.splice(mask_at..mask_at + 2, [0x80, 0x80, 0x01]);
    let read = decode_canonical_body::<RoomRoleDefinedAction>(&unknown_bit).unwrap();
    assert_eq!(read.permissions.bits() & 0x4000, 0x4000);
    assert!(!RoomPermissions::from_bits(0x4000).contains(RoomPermissions::VIEW_CHANNEL));
    assert!(RoomPermissions::ALL_ASSIGNABLE.contains(read.permissions));
    assert_eq!(encode_canonical_body(&read).unwrap(), unknown_bit);
    // `kick` (0x40) spelled as an overlong two-byte varint is noncanonical.
    let mut overlong = vector("role_update.payload");
    let mask_at = 1 + 32 + 1 + "Mods".len();
    overlong[mask_at] = 0xC0;
    overlong.insert(mask_at + 1, 0);
    assert!(decode_canonical_body::<RoomRoleUpdatedAction>(&overlong).is_err());
    for version in [0, 2] {
        let mut invalid = defined.clone();
        invalid[0] = version;
        assert!(decode_canonical_body::<RoomRoleDefinedAction>(&invalid).is_err());
    }
    let mut trailing = defined.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(&trailing).is_err());
    // Cut before its frozen look ends, a body reads the missing fields as empty
    // (P-FORWARD-COMPAT D5); cut into its core fields -- here inside the name -- it still
    // fails.
    let inside_the_name = 1 + 1 + "Moderators".len() - 1;
    let truncated = &defined[..inside_the_name];
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(truncated).is_err());
    // A zero selector fails to decode as it fails to encode.
    let mut zero_subject = vector("role_assign.payload");
    zero_subject[33..65].fill(0);
    assert!(decode_canonical_body::<RoomRoleAssignedAction>(&zero_subject).is_err());
    let mut zero_appointment = vector("admin_remove.payload");
    zero_appointment[1..33].fill(0);
    assert!(decode_canonical_body::<RoomAdminRemovedAction>(&zero_appointment).is_err());
}

/// Test round 1, T10: a role's colour is an RGB value and its badge a
/// kebab-case ASCII icon id within its bound, whether built or decoded.
#[test]
fn role_look_rejects_an_out_of_range_colour_and_a_malformed_badge() {
    assert_eq!(RoomRoleColor::new(0).unwrap().rgb(), 0);
    assert_eq!(
        RoomRoleColor::new(RoomRoleColor::MAX_RGB).unwrap().rgb(),
        0x00FF_FFFF
    );
    assert_eq!(
        RoomRoleColor::new(RoomRoleColor::MAX_RGB + 1),
        Err(RoomScopedControlShapeError::InvalidRoleColor)
    );
    assert_eq!(
        RoomRoleColor::new(u32::MAX),
        Err(RoomScopedControlShapeError::InvalidRoleColor)
    );
    let widest = "b".repeat(ROOM_ICON_ID_BYTES);
    for id in ["crown", "crossed-swords", "3d-hammer", "a", widest.as_str()] {
        assert_eq!(role_badge(id).as_str(), id);
    }
    let too_long = "b".repeat(ROOM_ICON_ID_BYTES + 1);
    for id in [
        "",
        "-",
        "Crown",
        "crossed_swords",
        "crossed swords",
        "-crown",
        "crown-",
        "crossed--swords",
        "kil\u{131}\u{e7}",
        "crown\n",
        too_long.as_str(),
    ] {
        assert_eq!(
            RoomIconId::new(id.to_string()),
            Err(RoomScopedControlShapeError::InvalidIconId),
            "{id:?}"
        );
    }

    // On the wire the definition's look follows its mask (at 12..14): the
    // colour's tag at 14 and its four-byte varint at 15..19, the badge's tag
    // at 19, its length at 20 and "crossed-swords" at 21..35, then the
    // hoist byte.
    let defined = vector("role_define.payload");
    decode_canonical_body::<RoomRoleDefinedAction>(&defined).unwrap();
    assert_eq!(&defined[14..19], &[0x01, 0xDB, 0xB1, 0xD2, 0x01]);
    assert_eq!(&defined[19..21], &[0x01, 14]);
    assert_eq!(&defined[21..35], b"crossed-swords");
    assert_eq!(defined.len(), 36);
    // 0x1000000, one past white, is still a four-byte varint.
    let mut past_white = defined.clone();
    past_white[15..19].copy_from_slice(&[0x80, 0x80, 0x80, 0x08]);
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(&past_white).is_err());
    for (at, byte) in [(21, b'C'), (28, b'_'), (21, b'-'), (34, b'-'), (25, 0xFF)] {
        let mut malformed = defined.clone();
        malformed[at] = byte;
        assert!(
            decode_canonical_body::<RoomRoleDefinedAction>(&malformed).is_err(),
            "{at} {byte}"
        );
    }
    let mut empty_badge = defined[..20].to_vec();
    empty_badge.extend_from_slice(&[0, 1]);
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(&empty_badge).is_err());
    let mut long_badge = defined[..20].to_vec();
    long_badge.push(u8::try_from(ROOM_ICON_ID_BYTES + 1).unwrap());
    long_badge.extend_from_slice(too_long.as_bytes());
    long_badge.push(1);
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(&long_badge).is_err());
    // A hoist byte is a Postcard bool: 0 or 1.
    let mut bad_hoist = defined.clone();
    bad_hoist[35] = 2;
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(&bad_hoist).is_err());

    // The update's look follows its mask (at 38): all three cleared.
    let updated = vector("role_update.payload");
    assert_eq!(&updated[39..], &[0, 0, 0]);
    let mut coloured = updated[..39].to_vec();
    coloured.extend_from_slice(&[1, 0x80, 0x80, 0x80, 0x08, 0, 0]);
    assert!(decode_canonical_body::<RoomRoleUpdatedAction>(&coloured).is_err());
    coloured[40..44].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x07]);
    assert_eq!(
        decode_canonical_body::<RoomRoleUpdatedAction>(&coloured)
            .unwrap()
            .color,
        Some(RoomRoleColor::new(RoomRoleColor::MAX_RGB).unwrap())
    );
}

#[test]
fn role_and_admin_contexts_bind_the_operation_they_name() {
    let definition = envelope(
        &RoomScopedControlAction::role_defined(&role_defined()).unwrap(),
        false,
    );
    let role_id = definition.unsigned.operation_id;
    for reference in [
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            role_id,
            ..role_updated()
        }),
        RoomScopedControlAction::role_deleted(&RoomRoleDeletedAction {
            role_id,
            ..role_deleted()
        }),
        RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
            role_id,
            ..role_assigned()
        }),
    ] {
        let operation = envelope(&reference.unwrap(), false);
        validate_role_reference_context(&definition, &operation).unwrap();
        let mut foreign = operation.clone();
        move_to_room(&mut foreign, RoomId::from_bytes([22; 32]));
        assert!(matches!(
            validate_role_reference_context(&definition, &foreign),
            Err(RoomScopedRoleContextError::BindingMismatch)
        ));
        // Neither stands in for the other.
        assert!(matches!(
            validate_role_reference_context(&operation, &operation),
            Err(RoomScopedRoleContextError::WrongAction)
        ));
        assert!(matches!(
            validate_role_reference_context(&definition, &definition),
            Err(RoomScopedRoleContextError::WrongAction)
        ));
    }
    // Another role's update.
    let other = envelope(
        &RoomScopedControlAction::role_updated(&role_updated()).unwrap(),
        false,
    );
    assert!(matches!(
        validate_role_reference_context(&definition, &other),
        Err(RoomScopedRoleContextError::BindingMismatch)
    ));
    // A channel's access grant to the role names it too (ADR 0055 plan slice
    // S34c), and one to another role or to a member does not.
    let role_grant = |grantee| {
        envelope(
            &RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
                grantee,
                ..role_granted()
            })
            .unwrap(),
            true,
        )
    };
    validate_role_reference_context(
        &definition,
        &role_grant(RoomChannelAccessGrantee::Role { role_id }),
    )
    .unwrap();
    let other_role = role_grant(role_granted().grantee);
    assert!(matches!(
        validate_role_reference_context(&definition, &other_role),
        Err(RoomScopedRoleContextError::BindingMismatch)
    ));
    assert!(matches!(
        validate_role_reference_context(&definition, &role_grant(member_grantee())),
        Err(RoomScopedRoleContextError::WrongAction)
    ));

    let assignment = envelope(
        &RoomScopedControlAction::role_assigned(&role_assigned()).unwrap(),
        false,
    );
    let unassignment = envelope(
        &RoomScopedControlAction::role_unassigned(&RoomRoleUnassignedAction {
            assignment_operation_id: assignment.unsigned.operation_id,
            ..role_unassigned()
        })
        .unwrap(),
        false,
    );
    validate_role_unassignment_context(&assignment, &unassignment).unwrap();
    let stray = envelope(
        &RoomScopedControlAction::role_unassigned(&role_unassigned()).unwrap(),
        false,
    );
    let mut foreign = unassignment.clone();
    move_to_room(&mut foreign, RoomId::from_bytes([22; 32]));
    for unassignment in [&stray, &foreign] {
        assert!(matches!(
            validate_role_unassignment_context(&assignment, unassignment),
            Err(RoomScopedRoleContextError::BindingMismatch)
        ));
    }
    assert!(matches!(
        validate_role_unassignment_context(&definition, &unassignment),
        Err(RoomScopedRoleContextError::WrongAction)
    ));

    let appointment = envelope(
        &RoomScopedControlAction::admin_appointed(&admin_appointed()).unwrap(),
        false,
    );
    let removal = envelope(
        &RoomScopedControlAction::admin_removed(&RoomAdminRemovedAction {
            appointment_operation_id: appointment.unsigned.operation_id,
            ..admin_removed()
        })
        .unwrap(),
        false,
    );
    validate_admin_removal_context(&appointment, &removal).unwrap();
    let stray = envelope(
        &RoomScopedControlAction::admin_removed(&admin_removed()).unwrap(),
        false,
    );
    let mut foreign = removal.clone();
    move_to_room(&mut foreign, RoomId::from_bytes([22; 32]));
    for removal in [&stray, &foreign] {
        assert!(matches!(
            validate_admin_removal_context(&appointment, removal),
            Err(RoomScopedRoleContextError::BindingMismatch)
        ));
    }
    // An assignment is no appointment, and an unassignment no removal.
    assert!(matches!(
        validate_admin_removal_context(&assignment, &removal),
        Err(RoomScopedRoleContextError::WrongAction)
    ));
    assert!(matches!(
        validate_admin_removal_context(&appointment, &unassignment),
        Err(RoomScopedRoleContextError::WrongAction)
    ));
}

#[test]
fn role_and_admin_kind_codes_are_eighteen_to_twenty_four() {
    for (kind, code) in [
        (RoomScopedControlKind::ROLE_DEFINED, 18),
        (RoomScopedControlKind::ROLE_UPDATED, 19),
        (RoomScopedControlKind::ROLE_DELETED, 20),
        (RoomScopedControlKind::ROLE_ASSIGNED, 21),
        (RoomScopedControlKind::ROLE_UNASSIGNED, 22),
        (RoomScopedControlKind::ADMIN_APPOINTED, 23),
        (RoomScopedControlKind::ADMIN_REMOVED, 24),
    ] {
        assert_eq!(kind.code(), code);
        assert_eq!(RoomScopedControlKind::from_code(code).unwrap(), kind);
    }
    // Code 25 was still unassigned when this probe was written for S33a; it
    // is CHANNEL_ACCESS_REVOKED as of plan slice S34c -- see
    // `channel_access_revoked_kind_code_is_twenty_five` for that probe now.
}

// Plan milestone M07: a member's hosted mailbox route.

fn mailbox_route() -> SpaceMailboxRouteAction {
    SpaceMailboxRouteAction {
        version: WireVersion::new(),
        mailbox_endpoint_id: IrohEndpointId::from_bytes([0x41; 32]),
        inbox_id: MailboxInboxId::from_bytes([0x42; 32]),
        intake_secret: SpaceMailboxIntakeSecret::from_bytes([0x43; 32]),
        ext: Default::default(),
    }
}

/// The route's canonical bytes, assembled field by field: V1 byte, then the
/// fixed-size endpoint, inbox and intake secret.
fn mailbox_route_bytes() -> Vec<u8> {
    let mut bytes = vec![0x01];
    bytes.extend([0x41; 32]);
    bytes.extend([0x42; 32]);
    bytes.extend([0x43; 32]);
    bytes
}

#[test]
fn space_mailbox_route_matches_independently_assembled_bytes_at_its_exact_bound() {
    let route = mailbox_route();
    let bytes = encode_canonical_body(&route).unwrap();
    assert_eq!(bytes, mailbox_route_bytes());
    assert_eq!(bytes.len(), ROOM_SPACE_MAILBOX_ROUTE_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<SpaceMailboxRouteAction>(&bytes).unwrap(),
        route
    );
    // The wrapper: V1 byte, kind 26, the body's one-byte length, the body.
    let action = RoomScopedControlAction::space_mailbox_route(&route).unwrap();
    assert_eq!(action.kind, RoomScopedControlKind::SPACE_MAILBOX_ROUTE);
    let mut wrapper = vec![0x01, 26, 97];
    wrapper.extend(mailbox_route_bytes());
    assert_eq!(encode_canonical_body(&action).unwrap(), wrapper);
    assert_eq!(
        decode_canonical_body::<RoomScopedControlAction>(&wrapper).unwrap(),
        action
    );
    let oversized = vec![1; ROOM_SPACE_MAILBOX_ROUTE_ACTION_BYTES + 1];
    assert!(decode_canonical_body::<SpaceMailboxRouteAction>(&oversized).is_err());
}

#[test]
fn space_mailbox_route_lives_in_the_space_scope_only() {
    let action = RoomScopedControlAction::space_mailbox_route(&mailbox_route()).unwrap();
    assert_eq!(
        decode_room_scoped_control_action(&envelope(&action, false)).unwrap(),
        DecodedRoomScopedControlAction::SpaceMailboxRoute(mailbox_route())
    );
    // A route names no channel, and only members may read its secret.
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&action, true)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
}

#[test]
fn space_mailbox_route_rejects_zero_fields_and_noncanonical_bytes() {
    mailbox_route().validate_shape().unwrap();
    let rejects = |input: &[u8]| decode_canonical_body::<SpaceMailboxRouteAction>(input).is_err();
    // A zero endpoint, inbox or intake secret.
    for range in [1..33, 33..65, 65..97] {
        let mut invalid = mailbox_route_bytes();
        invalid[range].fill(0);
        assert!(rejects(&invalid));
    }
    for invalid in [
        SpaceMailboxRouteAction {
            mailbox_endpoint_id: IrohEndpointId::from_bytes([0; 32]),
            ..mailbox_route()
        },
        SpaceMailboxRouteAction {
            inbox_id: MailboxInboxId::from_bytes([0; 32]),
            ..mailbox_route()
        },
        SpaceMailboxRouteAction {
            intake_secret: SpaceMailboxIntakeSecret::from_bytes([0; 32]),
            ..mailbox_route()
        },
    ] {
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::ZeroIdentifier)
        );
        assert!(RoomScopedControlAction::space_mailbox_route(&invalid).is_err());
    }
    // An unknown version, a trailing byte and a truncated body.
    let mut version = mailbox_route_bytes();
    version[0] = 2;
    assert!(rejects(&version));
    let mut trailing = mailbox_route_bytes();
    trailing.push(0);
    assert!(rejects(&trailing));
    let truncated = mailbox_route_bytes();
    assert!(rejects(&truncated[..truncated.len() - 1]));
    // The secret never reaches a log.
    let debug = format!("{:?}", mailbox_route());
    assert!(debug.contains("SpaceMailboxIntakeSecret([REDACTED])"));
    assert!(!debug.contains("67, 67"));
}

#[test]
fn space_mailbox_route_kind_code_is_twenty_six() {
    assert_eq!(RoomScopedControlKind::SPACE_MAILBOX_ROUTE.code(), 26);
    assert_eq!(
        RoomScopedControlKind::from_code(26).unwrap(),
        RoomScopedControlKind::SPACE_MAILBOX_ROUTE
    );
    // 27 is SPACE_HISTORY_POLICY_SET since plan slice S35 -- see
    // `space_history_policy_set_kind_code_is_twenty_seven` for that probe now.
    assert_eq!(
        RoomScopedControlKind::from_code(27).unwrap(),
        RoomScopedControlKind::SPACE_HISTORY_POLICY_SET
    );
}

// ADR 0055 plan slice S35: the history a new member reads.

fn space_history_policy_set(history: RoomHistoryEntitlement) -> RoomSpaceHistoryPolicySetAction {
    RoomSpaceHistoryPolicySetAction {
        version: WireVersion::new(),
        history,
        ext: Default::default(),
    }
}

/// Every [`RoomHistoryEntitlement`] code is a single-byte Postcard varint,
/// so each encoding, assembled field by field -- V1 byte, then the code --
/// is the exact bound, and the wrapper is V1 byte, kind 27, the body's
/// one-byte length and the body.
#[test]
fn space_history_policy_set_matches_independently_assembled_bytes_at_its_exact_bound() {
    for (history, code) in [
        (RoomHistoryEntitlement::ALL_RETAINED, 1_u8),
        (RoomHistoryEntitlement::FROM_GRANT, 2_u8),
    ] {
        let action = space_history_policy_set(history);
        let bytes = encode_canonical_body(&action).unwrap();
        assert_eq!(bytes, vec![0x01, code]);
        assert_eq!(bytes.len(), ROOM_SPACE_HISTORY_POLICY_SET_ACTION_BYTES);
        assert_eq!(
            decode_canonical_body::<RoomSpaceHistoryPolicySetAction>(&bytes).unwrap(),
            action
        );
        let control = RoomScopedControlAction::space_history_policy_set(&action).unwrap();
        assert_eq!(
            control.kind,
            RoomScopedControlKind::SPACE_HISTORY_POLICY_SET
        );
        let wrapper = vec![0x01, 27, 2, 0x01, code];
        assert_eq!(encode_canonical_body(&control).unwrap(), wrapper);
        assert_eq!(
            decode_canonical_body::<RoomScopedControlAction>(&wrapper).unwrap(),
            control
        );
    }
    let oversized = vec![1; ROOM_SPACE_HISTORY_POLICY_SET_ACTION_BYTES + 1];
    assert!(decode_canonical_body::<RoomSpaceHistoryPolicySetAction>(&oversized).is_err());
}

#[test]
fn space_history_policy_set_rejects_unknown_codes_and_noncanonical_bytes() {
    let rejects =
        |input: &[u8]| decode_canonical_body::<RoomSpaceHistoryPolicySetAction>(input).is_err();
    // Byte 1 is the entitlement code; 0 and 3 are outside the closed
    // ALL_RETAINED(1)/FROM_GRANT(2) range.
    for invalid_code in [0_u8, 3_u8] {
        assert!(rejects(&[0x01, invalid_code]));
    }
    // An unknown version, a trailing byte and a truncated body.
    assert!(rejects(&[0x02, 0x01]));
    assert!(rejects(&[0x01, 0x01, 0x00]));
    assert!(rejects(&[0x01]));
}

#[test]
fn space_history_policy_set_lives_in_the_space_scope_only() {
    let action = space_history_policy_set(RoomHistoryEntitlement::FROM_GRANT);
    let control = RoomScopedControlAction::space_history_policy_set(&action).unwrap();
    assert_eq!(
        decode_room_scoped_control_action(&envelope(&control, false)).unwrap(),
        DecodedRoomScopedControlAction::SpaceHistoryPolicySet(action)
    );
    // Space-wide governance: a channel names no Space policy.
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&control, true)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
}

#[test]
fn space_history_policy_set_kind_code_is_twenty_seven() {
    assert_eq!(RoomScopedControlKind::SPACE_HISTORY_POLICY_SET.code(), 27);
    assert_eq!(
        RoomScopedControlKind::from_code(27).unwrap(),
        RoomScopedControlKind::SPACE_HISTORY_POLICY_SET
    );
    // 28 is CHANNEL_UPDATED since plan slice S41a -- see
    // `channel_and_space_setting_kind_codes_are_twenty_eight_to_thirty_three`
    // for that probe now.
}

/// A channel founded in room `[1; 32]` with nonce `[4; 32]`, as the
/// `channel_text` and `channel_voice` vectors assemble it.
fn channel_created(channel_type: RoomChannelType, name: &str) -> RoomChannelCreatedAction {
    RoomChannelCreatedAction {
        version: WireVersion::new(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel_type,
        channel: RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            nonce: [4; 32],
        },
        name: RoomChannelName::new(name.to_string()).unwrap(),
        icon: None,
        ext: Default::default(),
    }
}

#[test]
fn channel_created_matches_independently_assembled_channel_type_vectors() {
    for (name, action) in [
        (
            "channel_text",
            channel_created(RoomChannelType::TEXT, "general"),
        ),
        (
            "channel_voice",
            channel_created(RoomChannelType::VOICE, "lounge"),
        ),
    ] {
        let payload = vector(&format!("{name}.payload"));
        assert_eq!(encode_canonical_body(&action).unwrap(), payload, "{name}");
        assert_eq!(
            decode_canonical_body::<RoomChannelCreatedAction>(&payload).unwrap(),
            action,
            "{name}"
        );
        let wrapper = RoomScopedControlAction::channel_created(&action).unwrap();
        assert_eq!(
            encode_canonical_body(&wrapper).unwrap(),
            vector(&format!("{name}.wrapper")),
            "{name}"
        );
        assert_eq!(
            wrapper.decode().unwrap(),
            DecodedRoomScopedControlAction::ChannelCreated(action),
            "{name}"
        );
    }
    // The channel type is one byte, so the longest name and icon reach the
    // bound.
    let longest = RoomChannelCreatedAction {
        icon: Some(RoomIconId::new("i".repeat(ROOM_ICON_ID_BYTES)).unwrap()),
        ..channel_created(RoomChannelType::VOICE, &"v".repeat(ROOM_CHANNEL_NAME_BYTES))
    };
    let bytes = encode_canonical_body(&longest).unwrap();
    assert_eq!(bytes.len(), ROOM_CHANNEL_CREATED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomChannelCreatedAction>(&bytes).unwrap(),
        longest
    );
}

/// Test round 1, T10: a channel's icon follows its name on the wire, the
/// Option tag then the length-prefixed id, and is held to the icon id's
/// shape however it arrives.
#[test]
fn channel_created_carries_an_optional_icon_of_icon_id_shape() {
    let plain = vector("channel_text.payload");
    assert_eq!(plain.last(), Some(&0x00));
    let with_icon = RoomChannelCreatedAction {
        icon: Some(RoomIconId::new("crossed-swords".to_string()).unwrap()),
        ..channel_created(RoomChannelType::TEXT, "general")
    };
    let mut expected = plain[..plain.len() - 1].to_vec();
    expected.push(0x01);
    expected.extend(prefixed(b"crossed-swords"));
    assert_eq!(encode_canonical_body(&with_icon).unwrap(), expected);
    assert_eq!(
        decode_canonical_body::<RoomChannelCreatedAction>(&expected).unwrap(),
        with_icon
    );
    let icon_at = expected.len() - "crossed-swords".len();
    for (offset, byte) in [(0, b'C'), (0, b'-'), (7, b'_'), (13, b'-'), (3, b' ')] {
        let mut malformed = expected.clone();
        malformed[icon_at + offset] = byte;
        assert!(
            decode_canonical_body::<RoomChannelCreatedAction>(&malformed).is_err(),
            "{offset} {byte}"
        );
    }
    let mut empty = plain[..plain.len() - 1].to_vec();
    empty.extend([0x01, 0x00]);
    assert!(decode_canonical_body::<RoomChannelCreatedAction>(&empty).is_err());
    let mut long = plain[..plain.len() - 1].to_vec();
    long.push(0x01);
    long.extend(prefixed(&[b'i'; ROOM_ICON_ID_BYTES + 1]));
    assert!(decode_canonical_body::<RoomChannelCreatedAction>(&long).is_err());
}

#[test]
fn channel_created_rejects_unknown_channel_type_codes() {
    assert_eq!(RoomChannelType::TEXT.code(), 1);
    assert_eq!(RoomChannelType::VOICE.code(), 2);
    for code in [0, 3, 127, u16::MAX] {
        assert_eq!(
            RoomChannelType::from_code(code),
            Err(RoomScopedControlShapeError::UnknownKind(code))
        );
    }
    let payload = vector("channel_text.payload");
    let rejects = |input: &[u8]| decode_canonical_body::<RoomChannelCreatedAction>(input).is_err();
    for code in [0, 3, 127] {
        let mut invalid = payload.clone();
        invalid[2] = code;
        assert!(matches!(
            decode_canonical_body::<RoomChannelCreatedAction>(&invalid),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(found))) if found == u16::from(code)
        ));
    }
    let mut overlong = payload.clone();
    overlong[2] |= 0x80;
    overlong.insert(3, 0);
    assert!(rejects(&overlong));
    // A control wrapper carrying an unknown type decodes to no action, and
    // stays well formed: it is kept as received.
    let mut unknown = payload;
    unknown[2] = 3;
    let wrapper = RoomScopedControlAction {
        version: WireVersion::new(),
        kind: RoomScopedControlKind::CHANNEL_CREATED,
        body: BoundedBytes::new(unknown).unwrap(),
        ext: Default::default(),
    };
    assert!(matches!(
        wrapper.decode(),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
    assert!(encode_canonical_body(&wrapper).is_ok());
}

// ADR 0055 plan slice S41a: channel and Space names, topics, deletion and
// pins.

/// A channel update leaving the icon as it is.
fn channel_updated(name: Option<&str>, topic: Option<&str>) -> RoomChannelUpdatedAction {
    RoomChannelUpdatedAction {
        version: WireVersion::new(),
        name: name.map(|name| RoomChannelName::new(name.to_string()).unwrap()),
        topic: topic.map(|topic| RoomChannelTopic::new(topic.to_string()).unwrap()),
        icon: None,
        ext: Default::default(),
    }
}

/// A channel update setting the icon to `icon`, or clearing it with `None`.
fn channel_icon_updated(icon: Option<&str>) -> RoomChannelUpdatedAction {
    RoomChannelUpdatedAction {
        icon: Some(icon.map(|icon| RoomIconId::new(icon.to_string()).unwrap())),
        ..channel_updated(None, None)
    }
}

fn space_updated(name: &str) -> RoomSpaceUpdatedAction {
    RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: RoomName::new(name.to_string()).unwrap(),
        ext: Default::default(),
    }
}

fn channel_archived() -> RoomChannelArchivedAction {
    RoomChannelArchivedAction {
        version: WireVersion::new(),
        ext: Default::default(),
    }
}

fn space_archived() -> RoomSpaceArchivedAction {
    RoomSpaceArchivedAction {
        version: WireVersion::new(),
        ext: Default::default(),
    }
}

fn message_pinned() -> RoomMessagePinnedAction {
    RoomMessagePinnedAction {
        version: WireVersion::new(),
        message_create_operation_id: RoomOperationId::from_bytes([0x21; 32]),
        ext: Default::default(),
    }
}

fn message_unpinned(pin_operation_id: RoomOperationId) -> RoomMessageUnpinnedAction {
    RoomMessageUnpinnedAction {
        version: WireVersion::new(),
        pin_operation_id,
        ext: Default::default(),
    }
}

/// `bytes` behind a Postcard varint length prefix, as a string field or a
/// control wrapper's body carries it.
fn prefixed(bytes: &[u8]) -> Vec<u8> {
    let mut prefixed = postcard::to_allocvec(&(bytes.len() as u64)).unwrap();
    prefixed.extend_from_slice(bytes);
    prefixed
}

/// Every body assembled field by field -- V1 byte, then each field -- and
/// its wrapper as V1 byte, kind, the body's length prefix and the body; the
/// largest name and topic reach each body's exact bound.
#[test]
fn channel_and_space_settings_match_independently_assembled_bytes_at_their_exact_bounds() {
    let mut renamed = vec![0x01, 0x01];
    renamed.extend(prefixed(b"lobby"));
    renamed.push(0x01);
    renamed.extend(prefixed(b"Rules:\nbe kind"));
    renamed.push(0x00);
    let mut iconned = vec![0x01, 0x00, 0x00, 0x01, 0x01];
    iconned.extend(prefixed(b"crown"));
    let mut space = vec![0x01];
    space.extend(prefixed(b"Hub"));
    let mut pinned = vec![0x01];
    pinned.extend([0x21; 32]);
    let mut unpinned = vec![0x01];
    unpinned.extend([0x22; 32]);
    let rename = channel_updated(Some("lobby"), Some("Rules:\nbe kind"));
    let unpin = message_unpinned(RoomOperationId::from_bytes([0x22; 32]));
    let cases = [
        (
            RoomScopedControlAction::channel_updated(&rename).unwrap(),
            28,
            renamed,
        ),
        // Only a cleared topic: no name, and an empty topic string.
        (
            RoomScopedControlAction::channel_updated(&channel_updated(None, Some(""))).unwrap(),
            28,
            vec![0x01, 0x00, 0x01, 0x00, 0x00],
        ),
        // Only a new icon, then only a cleared one (test round 1, T10).
        (
            RoomScopedControlAction::channel_updated(&channel_icon_updated(Some("crown"))).unwrap(),
            28,
            iconned,
        ),
        (
            RoomScopedControlAction::channel_updated(&channel_icon_updated(None)).unwrap(),
            28,
            vec![0x01, 0x00, 0x00, 0x01, 0x00],
        ),
        (
            RoomScopedControlAction::channel_archived(&channel_archived()).unwrap(),
            29,
            vec![0x01],
        ),
        (
            RoomScopedControlAction::space_updated(&space_updated("Hub")).unwrap(),
            30,
            space,
        ),
        (
            RoomScopedControlAction::space_archived(&space_archived()).unwrap(),
            31,
            vec![0x01],
        ),
        (
            RoomScopedControlAction::message_pinned(&message_pinned()).unwrap(),
            32,
            pinned,
        ),
        (
            RoomScopedControlAction::message_unpinned(&unpin).unwrap(),
            33,
            unpinned,
        ),
    ];
    for (action, kind, body) in cases {
        assert_eq!(action.kind.code(), kind);
        assert_eq!(action.body.as_slice(), body.as_slice());
        let mut wrapper = vec![0x01, kind as u8];
        wrapper.extend(prefixed(&body));
        assert_eq!(encode_canonical_body(&action).unwrap(), wrapper);
        assert_eq!(
            decode_canonical_body::<RoomScopedControlAction>(&wrapper).unwrap(),
            action
        );
        action.decode().unwrap();
    }

    let longest = RoomChannelUpdatedAction {
        icon: channel_icon_updated(Some(&"i".repeat(ROOM_ICON_ID_BYTES))).icon,
        ..channel_updated(
            Some(&"n".repeat(ROOM_CHANNEL_NAME_BYTES)),
            Some(&"t".repeat(ROOM_CHANNEL_TOPIC_BYTES)),
        )
    };
    let bytes = encode_canonical_body(&longest).unwrap();
    assert_eq!(bytes.len(), ROOM_CHANNEL_UPDATED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomChannelUpdatedAction>(&bytes).unwrap(),
        longest
    );
    let longest = space_updated(&"s".repeat(ROOM_NAME_BYTES));
    assert_eq!(
        encode_canonical_body(&longest).unwrap().len(),
        ROOM_SPACE_UPDATED_ACTION_BYTES
    );
    for (bytes, bound) in [
        (
            encode_canonical_body(&channel_archived()).unwrap(),
            ROOM_CHANNEL_ARCHIVED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&space_archived()).unwrap(),
            ROOM_SPACE_ARCHIVED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&message_pinned()).unwrap(),
            ROOM_MESSAGE_PINNED_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&unpin).unwrap(),
            ROOM_MESSAGE_UNPINNED_ACTION_BYTES,
        ),
    ] {
        assert_eq!(bytes.len(), bound);
    }
    assert!(RoomChannelTopic::new("t".repeat(ROOM_CHANNEL_TOPIC_BYTES + 1)).is_err());
    let mut oversized = vec![0x01, 0x00, 0x01];
    oversized.extend(prefixed(&[b't'; ROOM_CHANNEL_TOPIC_BYTES + 1]));
    assert!(decode_canonical_body::<RoomChannelUpdatedAction>(&oversized).is_err());
}

#[test]
fn channel_settings_and_pins_live_in_the_channel_scope_and_space_settings_in_the_space_scope() {
    let unpin = message_unpinned(RoomOperationId::from_bytes([0x22; 32]));
    let placed = [
        (
            RoomScopedControlAction::channel_updated(&channel_updated(Some("lobby"), None))
                .unwrap(),
            true,
        ),
        (
            RoomScopedControlAction::channel_archived(&channel_archived()).unwrap(),
            true,
        ),
        (
            RoomScopedControlAction::message_pinned(&message_pinned()).unwrap(),
            true,
        ),
        (
            RoomScopedControlAction::message_unpinned(&unpin).unwrap(),
            true,
        ),
        (
            RoomScopedControlAction::space_updated(&space_updated("Hub")).unwrap(),
            false,
        ),
        (
            RoomScopedControlAction::space_archived(&space_archived()).unwrap(),
            false,
        ),
    ];
    for (action, in_channel) in placed {
        assert_eq!(
            decode_room_scoped_control_action(&envelope(&action, in_channel)).unwrap(),
            action.decode().unwrap()
        );
        assert!(matches!(
            decode_room_scoped_control_action(&envelope(&action, !in_channel)),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
}

#[test]
fn channel_and_space_settings_reject_empty_updates_malformed_names_topics_and_zero_ids() {
    assert_eq!(
        channel_updated(None, None).validate_shape(),
        Err(RoomScopedControlShapeError::EmptyChannelUpdate)
    );
    assert!(RoomScopedControlAction::channel_updated(&channel_updated(None, None)).is_err());
    assert!(decode_canonical_body::<RoomChannelUpdatedAction>(&[0x01, 0x00, 0x00, 0x00]).is_err());
    // The icon change is itself an Option: a set icon of icon id shape, or
    // none. A bad icon id, a bad inner or outer tag and a missing icon field
    // fail to decode.
    channel_icon_updated(Some("crown"))
        .validate_shape()
        .unwrap();
    channel_icon_updated(None).validate_shape().unwrap();
    for body in [
        &[
            0x01, 0x00, 0x00, 0x01, 0x01, 0x05, b'C', b'r', b'o', b'w', b'n',
        ][..],
        &[
            0x01, 0x00, 0x00, 0x01, 0x01, 0x06, b'c', b'r', b'o', b'w', b'n', b'-',
        ][..],
        &[0x01, 0x00, 0x00, 0x01, 0x01, 0x00][..],
        &[0x01, 0x00, 0x00, 0x01, 0x02][..],
        &[0x01, 0x00, 0x00, 0x02][..],
    ] {
        assert!(
            decode_canonical_body::<RoomChannelUpdatedAction>(body).is_err(),
            "{body:?}"
        );
    }
    // Without its frozen icon field, a body is one an older build signed before the icon
    // existed: it reads as "no icon change".
    assert_eq!(
        decode_canonical_body::<RoomChannelUpdatedAction>(&[0x01, 0x01, 0x01, b'a', 0x00]).unwrap(),
        channel_updated(Some("a"), None)
    );
    for name in ["", " lobby", "lobby ", "lob\u{7}by", "lob\nby"] {
        assert_eq!(
            channel_updated(Some(name), None).validate_shape(),
            Err(RoomScopedControlShapeError::InvalidDisplayName),
            "{name:?}"
        );
        assert_eq!(
            space_updated(name).validate_shape(),
            Err(RoomScopedControlShapeError::InvalidDisplayName),
            "{name:?}"
        );
    }
    // A line feed is the only control character a topic keeps, and never
    // at either end.
    for topic in ["", "rules", "first line\nsecond line"] {
        let update = channel_updated(None, Some(topic));
        assert_eq!(update.validate_shape(), Ok(()), "{topic:?}");
    }
    for topic in [" rules", "rules\n", "tab\there", "bell\u{7}", "cr\rlf"] {
        assert_eq!(
            channel_updated(None, Some(topic)).validate_shape(),
            Err(RoomScopedControlShapeError::InvalidChannelTopic),
            "{topic:?}"
        );
    }
    let zero_pin = RoomMessagePinnedAction {
        message_create_operation_id: RoomOperationId::from_bytes([0; 32]),
        ..message_pinned()
    };
    assert_eq!(
        zero_pin.validate_shape(),
        Err(RoomScopedControlShapeError::ZeroIdentifier)
    );
    assert_eq!(
        message_unpinned(RoomOperationId::from_bytes([0; 32])).validate_shape(),
        Err(RoomScopedControlShapeError::ZeroIdentifier)
    );
    // An unknown version, a trailing byte and a truncated body.
    for body in [&[0x02][..], &[0x01, 0x00][..], &[][..]] {
        assert!(decode_canonical_body::<RoomChannelArchivedAction>(body).is_err());
        assert!(decode_canonical_body::<RoomSpaceArchivedAction>(body).is_err());
    }
    let pinned = encode_canonical_body(&message_pinned()).unwrap();
    let truncated = &pinned[..pinned.len() - 1];
    assert!(decode_canonical_body::<RoomMessagePinnedAction>(truncated).is_err());
    let mut zero = pinned;
    zero[1..].fill(0);
    assert!(decode_canonical_body::<RoomMessagePinnedAction>(&zero).is_err());
}

#[test]
fn message_unpin_context_binds_a_pin_of_its_own_channel() {
    let pin = envelope(
        &RoomScopedControlAction::message_pinned(&message_pinned()).unwrap(),
        true,
    );
    let unpin_of = |pin_operation_id| {
        let action = message_unpinned(pin_operation_id);
        envelope(
            &RoomScopedControlAction::message_unpinned(&action).unwrap(),
            true,
        )
    };
    let unpin = unpin_of(pin.unsigned.operation_id);
    validate_message_unpin_context(&pin, &unpin).unwrap();

    let stray = unpin_of(RoomOperationId::from_bytes([14; 32]));
    let mut other_channel = unpin.clone();
    move_to_channel(&mut other_channel, RoomChannelId::from_bytes([7; 32]));
    let mut foreign_room = unpin.clone();
    move_to_room(&mut foreign_room, RoomId::from_bytes([22; 32]));
    for unpin in [&stray, &other_channel, &foreign_room] {
        assert!(matches!(
            validate_message_unpin_context(&pin, unpin),
            Err(RoomScopedPinContextError::BindingMismatch)
        ));
    }
    // Neither stands in for the other.
    assert!(matches!(
        validate_message_unpin_context(&unpin, &unpin),
        Err(RoomScopedPinContextError::WrongAction)
    ));
    assert!(matches!(
        validate_message_unpin_context(&pin, &pin),
        Err(RoomScopedPinContextError::WrongAction)
    ));
}

#[test]
fn channel_and_space_setting_kind_codes_are_twenty_eight_to_thirty_three() {
    for (kind, code) in [
        (RoomScopedControlKind::CHANNEL_UPDATED, 28),
        (RoomScopedControlKind::CHANNEL_ARCHIVED, 29),
        (RoomScopedControlKind::SPACE_UPDATED, 30),
        (RoomScopedControlKind::SPACE_ARCHIVED, 31),
        (RoomScopedControlKind::MESSAGE_PINNED, 32),
        (RoomScopedControlKind::MESSAGE_UNPINNED, 33),
    ] {
        assert_eq!(kind.code(), code);
        assert_eq!(RoomScopedControlKind::from_code(code).unwrap(), kind);
    }
    // Code 34 is DEVICE_REVOKED as of plan slice S37g and 35
    // OWNERSHIP_TRANSFERRED as of plan slice S38 -- see
    // `ownership_transferred_kind_code_is_thirty_five` for the next
    // unassigned one.
}

// ADR 0055 plan slice S37g, owner decision 88: a device loss.

/// Account `[8; 32]`'s loss of device `[10; 32]` at generation 1, revoked in
/// manifest `[12; 32]`, whose author had admitted that device's Space-scope
/// chain up to `author_seq` 3.
fn device_revoked() -> RoomDeviceRevokedAction {
    RoomDeviceRevokedAction {
        version: WireVersion::new(),
        subject_account_id: AccountId::from_bytes([8; 32]),
        device_id: DeviceId::from_bytes([10; 32]),
        device_generation: 1,
        revoking_manifest_id: ManifestId::from_bytes([12; 32]),
        cutoffs: cutoffs(vec![chain(None, 10, 3)]),
        ext: Default::default(),
    }
}

/// The body assembled field by field -- V1 byte, subject, device, generation
/// varint, revoking manifest, then the cutoff list's length prefix and its
/// one entry (no writer lane, device, generation, sequence, tip) -- matches the
/// golden vector, and its wrapper is V1 byte, kind 34, the body's length
/// prefix and the body. A maximal body reaches the exact bound.
#[test]
fn device_revoked_matches_its_golden_vector_at_its_exact_bound() {
    let mut body = vec![0x01];
    body.extend([8; 32]);
    body.extend([10; 32]);
    body.push(0x01);
    body.extend([12; 32]);
    body.extend([0x01, 0x00]);
    body.extend([10; 32]);
    body.extend([0x01, 0x03]);
    body.extend([31; 32]);
    assert_eq!(body, vector("device_revoked.payload"));
    assert_eq!(encode_canonical_body(&device_revoked()).unwrap(), body);
    assert_eq!(
        decode_canonical_body::<RoomDeviceRevokedAction>(&body).unwrap(),
        device_revoked()
    );
    let action = RoomScopedControlAction::device_revoked(&device_revoked()).unwrap();
    assert_eq!(action.kind, RoomScopedControlKind::DEVICE_REVOKED);
    let mut wrapper = vec![0x01, 34];
    wrapper.extend(prefixed(&body));
    assert_eq!(wrapper, vector("device_revoked.wrapper"));
    assert_eq!(encode_canonical_body(&action).unwrap(), wrapper);
    assert_eq!(
        action.decode().unwrap(),
        DecodedRoomScopedControlAction::DeviceRevoked(device_revoked())
    );

    // The one chain a device holds in the Space scope, at its largest
    // generation and sequence.
    let device = DeviceId::from_bytes([10; 32]);
    let longest = RoomDeviceRevokedAction {
        device_generation: u32::MAX,
        cutoffs: cutoffs(vec![RoomScopedChainCutoff {
            writer_membership_operation_id: None,
            device_id: device,
            device_generation: u32::MAX,
            author_seq: u64::MAX,
            last_operation_id: RoomOperationId::from_bytes([31; 32]),
        }]),
        ..device_revoked()
    };
    let bytes = encode_canonical_body(&longest).unwrap();
    assert_eq!(bytes.len(), ROOM_DEVICE_REVOKED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomDeviceRevokedAction>(&bytes).unwrap(),
        longest
    );
    // Nothing of the device admitted: its chain is cut at 0.
    let empty = RoomDeviceRevokedAction {
        cutoffs: cutoffs(Vec::new()),
        ..device_revoked()
    };
    empty.validate_shape().unwrap();
    assert_eq!(
        encode_canonical_body(&empty).unwrap().len(),
        body.len() - 67
    );
}

/// A device loss names nonzero identifiers and a nonzero generation, and
/// cuts only the revoked device's own Space-scope chain; every malformed or
/// noncanonical body fails to decode.
#[test]
fn device_revoked_rejects_malformed_bodies() {
    device_revoked().validate_shape().unwrap();
    let zero = [
        RoomDeviceRevokedAction {
            subject_account_id: AccountId::from_bytes([0; 32]),
            ..device_revoked()
        },
        RoomDeviceRevokedAction {
            device_id: DeviceId::from_bytes([0; 32]),
            ..device_revoked()
        },
        RoomDeviceRevokedAction {
            device_generation: 0,
            ..device_revoked()
        },
        RoomDeviceRevokedAction {
            revoking_manifest_id: ManifestId::from_bytes([0; 32]),
            ..device_revoked()
        },
    ];
    for invalid in zero {
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::ZeroIdentifier)
        );
        assert!(encode_canonical_body(&invalid).is_err());
        assert!(RoomScopedControlAction::device_revoked(&invalid).is_err());
    }
    // Another device's chain, another generation's, a writer lane, the
    // device's chain twice, a zero sequence.
    for entries in [
        vec![chain(None, 11, 3)],
        vec![RoomScopedChainCutoff {
            device_generation: 2,
            ..chain(None, 10, 3)
        }],
        vec![chain(Some(14), 10, 3)],
        vec![chain(None, 10, 3), chain(None, 10, 4)],
        vec![chain(None, 10, 0)],
    ] {
        let invalid = RoomDeviceRevokedAction {
            cutoffs: cutoffs(entries),
            ..device_revoked()
        };
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidChainCutoffs)
        );
        assert!(encode_canonical_body(&invalid).is_err());
    }

    let body = vector("device_revoked.payload");
    let rejects = |input: &[u8]| decode_canonical_body::<RoomDeviceRevokedAction>(input).is_err();
    let mut wrong_version = body.clone();
    wrong_version[0] = 2;
    assert!(rejects(&wrong_version));
    assert!(rejects(&body[..body.len() - 1]));
    let mut trailing = body.clone();
    trailing.push(0);
    assert!(rejects(&trailing));
    // A generation varint padded to two bytes is noncanonical.
    let mut overlong = body.clone();
    overlong[65] |= 0x80;
    overlong.insert(66, 0);
    assert!(rejects(&overlong));
    // The cutoff's chain names device 11 instead of the revoked one.
    let mut other_device = body.clone();
    other_device[100..132].fill(11);
    assert!(rejects(&other_device));
    // A writer lane tag in the Space-scope cutoff.
    let mut lane = body.clone();
    lane[99] = 0x01;
    lane.splice(100..100, [14; 32]);
    assert!(rejects(&lane));
    // A zero revoking manifest.
    let mut zero_manifest = body;
    zero_manifest[66..98].fill(0);
    assert!(rejects(&zero_manifest));
}

/// A device loss lives in the Space scope and is authored by another device
/// of the account it names, never by the revoked device or another account.
#[test]
fn device_revoked_lives_in_the_space_scope_and_binds_a_sibling_author() {
    // `envelope` authors as account [2; 32] on device [5; 32], generation 1.
    let loss = |subject: u8, device: u8, generation: u32| {
        let action = RoomDeviceRevokedAction {
            subject_account_id: AccountId::from_bytes([subject; 32]),
            device_id: DeviceId::from_bytes([device; 32]),
            device_generation: generation,
            cutoffs: cutoffs(vec![RoomScopedChainCutoff {
                device_generation: generation,
                ..chain(None, device, 3)
            }]),
            ..device_revoked()
        };
        RoomScopedControlAction::device_revoked(&action).unwrap()
    };
    let sibling = loss(2, 10, 1);
    assert!(decode_room_scoped_control_action(&envelope(&sibling, false)).is_ok());
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&sibling, true)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
    validate_device_revoked_context(&envelope(&sibling, false)).unwrap();
    // The author's own device at another generation is another device.
    validate_device_revoked_context(&envelope(&loss(2, 5, 2), false)).unwrap();
    for invalid in [loss(8, 10, 1), loss(2, 5, 1)] {
        assert!(matches!(
            validate_device_revoked_context(&envelope(&invalid, false)),
            Err(RoomScopedDenialContextError::BindingMismatch)
        ));
    }
    assert!(matches!(
        validate_device_revoked_context(&envelope(
            &RoomScopedControlAction::denial(&ban()).unwrap(),
            false
        )),
        Err(RoomScopedDenialContextError::WrongAction)
    ));
}

/// A channel's record of a device loss names the loss's account and lists
/// the revoked device's chains alone -- its channel-authority chain and its
/// writer lanes -- and the revoked device never records its own loss.
#[test]
fn revocation_cutoff_context_binds_a_record_to_a_device_loss() {
    // `envelope` authors every operation as account [2; 32] on device
    // [5; 32]: the loss names that account's device [10; 32].
    let account = AccountId::from_bytes([2; 32]);
    let action = RoomDeviceRevokedAction {
        subject_account_id: account,
        ..device_revoked()
    };
    let loss = envelope(
        &RoomScopedControlAction::device_revoked(&action).unwrap(),
        false,
    );
    let record_of = |subject: AccountId, entries: Vec<RoomScopedChainCutoff>| {
        let record = RoomRevocationCutoffAction {
            version: WireVersion::new(),
            revocation_id: loss.unsigned.operation_id,
            subject_account_id: subject,
            cutoffs: cutoffs(entries),
            ext: Default::default(),
        };
        envelope(
            &RoomScopedControlAction::revocation_cutoff(&record).unwrap(),
            true,
        )
    };
    for entries in [
        vec![],
        vec![chain(None, 10, 2)],
        vec![chain(None, 10, 2), chain(Some(14), 10, 5)],
    ] {
        validate_revocation_cutoff_context(&loss, &record_of(account, entries)).unwrap();
    }
    let mut by_revoked_device = record_of(account, vec![chain(None, 10, 2)]);
    by_revoked_device.unsigned.id_body.author_device_id = DeviceId::from_bytes([10; 32]);
    by_revoked_device.unsigned.operation_id =
        derive_room_scoped_operation_id(&by_revoked_device.unsigned.id_body).unwrap();
    let mut foreign_room = record_of(account, vec![]);
    move_to_room(&mut foreign_room, RoomId::from_bytes([22; 32]));
    for record in [
        record_of(AccountId::from_bytes([8; 32]), vec![]),
        record_of(account, vec![chain(None, 11, 2)]),
        record_of(account, vec![chain(None, 10, 2), chain(Some(14), 11, 5)]),
        by_revoked_device,
        foreign_room,
    ] {
        assert!(matches!(
            validate_revocation_cutoff_context(&loss, &record),
            Err(RoomScopedDenialContextError::BindingMismatch)
        ));
    }
}

#[test]
fn device_revoked_kind_code_is_thirty_four() {
    assert_eq!(RoomScopedControlKind::DEVICE_REVOKED.code(), 34);
    assert_eq!(
        RoomScopedControlKind::from_code(34).unwrap(),
        RoomScopedControlKind::DEVICE_REVOKED
    );
}

// ADR 0055 plan slice S38: ownership transfer.

/// The owner's transfer of the Space to account `[8; 32]` under its
/// membership incarnation `[11; 32]`.
fn ownership_transferred() -> RoomOwnershipTransferredAction {
    RoomOwnershipTransferredAction {
        version: WireVersion::new(),
        new_owner_account_id: AccountId::from_bytes([8; 32]),
        new_owner_membership_operation_id: RoomOperationId::from_bytes([11; 32]),
        ext: Default::default(),
    }
}

/// The body assembled field by field -- V1 byte, new owner, membership
/// incarnation -- matches the golden vector, and every transfer is exactly
/// the bound; its wrapper is V1 byte, kind 35, the body's length prefix and
/// the body. Nothing past the bound decodes.
#[test]
fn ownership_transferred_matches_its_golden_vector_at_its_exact_bound() {
    let mut body = vec![0x01];
    body.extend([8; 32]);
    body.extend([11; 32]);
    assert_eq!(body, vector("ownership_transfer.payload"));
    assert_eq!(body.len(), ROOM_OWNERSHIP_TRANSFERRED_ACTION_BYTES);
    assert_eq!(
        encode_canonical_body(&ownership_transferred()).unwrap(),
        body
    );
    assert_eq!(
        decode_canonical_body::<RoomOwnershipTransferredAction>(&body).unwrap(),
        ownership_transferred()
    );
    let action = RoomScopedControlAction::ownership_transferred(&ownership_transferred()).unwrap();
    assert_eq!(action.kind, RoomScopedControlKind::OWNERSHIP_TRANSFERRED);
    let mut wrapper = vec![0x01, 35];
    wrapper.extend(prefixed(&body));
    assert_eq!(wrapper, vector("ownership_transfer.wrapper"));
    assert_eq!(encode_canonical_body(&action).unwrap(), wrapper);
    assert_eq!(
        action.decode().unwrap(),
        DecodedRoomScopedControlAction::OwnershipTransferred(ownership_transferred())
    );
    let oversized = vec![1; ROOM_OWNERSHIP_TRANSFERRED_ACTION_BYTES + 1];
    assert!(decode_canonical_body::<RoomOwnershipTransferredAction>(&oversized).is_err());
}

/// A transfer names a nonzero new owner and membership incarnation; every
/// malformed or noncanonical body fails to decode.
#[test]
fn ownership_transferred_rejects_malformed_bodies() {
    ownership_transferred().validate_shape().unwrap();
    for invalid in [
        RoomOwnershipTransferredAction {
            new_owner_account_id: AccountId::from_bytes([0; 32]),
            ..ownership_transferred()
        },
        RoomOwnershipTransferredAction {
            new_owner_membership_operation_id: RoomOperationId::from_bytes([0; 32]),
            ..ownership_transferred()
        },
    ] {
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::ZeroIdentifier)
        );
        assert!(encode_canonical_body(&invalid).is_err());
        assert!(RoomScopedControlAction::ownership_transferred(&invalid).is_err());
    }

    let body = vector("ownership_transfer.payload");
    let rejects =
        |input: &[u8]| decode_canonical_body::<RoomOwnershipTransferredAction>(input).is_err();
    let mut wrong_version = body.clone();
    wrong_version[0] = 2;
    assert!(rejects(&wrong_version));
    assert!(rejects(&body[..body.len() - 1]));
    let mut trailing = body.clone();
    trailing.push(0);
    assert!(rejects(&trailing));
    let mut zero_owner = body.clone();
    zero_owner[1..33].fill(0);
    assert!(rejects(&zero_owner));
    let mut zero_membership = body;
    zero_membership[33..65].fill(0);
    assert!(rejects(&zero_membership));
}

/// A transfer lives in the Space scope and never names its own author as
/// the new owner; a channel's record of it names its author, the old owner,
/// as the subject that lost something.
#[test]
fn ownership_transferred_lives_in_the_space_scope_and_names_another_owner() {
    // `envelope` authors every operation as account [2; 32].
    let action = RoomScopedControlAction::ownership_transferred(&ownership_transferred()).unwrap();
    let transfer = envelope(&action, false);
    assert_eq!(
        decode_room_scoped_control_action(&transfer).unwrap(),
        DecodedRoomScopedControlAction::OwnershipTransferred(ownership_transferred())
    );
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&action, true)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
    validate_ownership_transfer_context(&transfer).unwrap();
    let to_self = RoomScopedControlAction::ownership_transferred(&RoomOwnershipTransferredAction {
        new_owner_account_id: AccountId::from_bytes([2; 32]),
        ..ownership_transferred()
    })
    .unwrap();
    assert!(matches!(
        validate_ownership_transfer_context(&envelope(&to_self, false)),
        Err(RoomOwnershipTransferContextError::BindingMismatch)
    ));
    assert!(matches!(
        validate_ownership_transfer_context(&envelope(
            &RoomScopedControlAction::denial(&ban()).unwrap(),
            false
        )),
        Err(RoomOwnershipTransferContextError::WrongAction)
    ));

    let record_of = |subject: u8| {
        let record = RoomRevocationCutoffAction {
            version: WireVersion::new(),
            revocation_id: transfer.unsigned.operation_id,
            subject_account_id: AccountId::from_bytes([subject; 32]),
            cutoffs: cutoffs(Vec::new()),
            ext: Default::default(),
        };
        envelope(
            &RoomScopedControlAction::revocation_cutoff(&record).unwrap(),
            true,
        )
    };
    validate_revocation_cutoff_context(&transfer, &record_of(2)).unwrap();
    assert!(matches!(
        validate_revocation_cutoff_context(&transfer, &record_of(8)),
        Err(RoomScopedDenialContextError::BindingMismatch)
    ));
}

#[test]
fn ownership_transferred_kind_code_is_thirty_five() {
    assert_eq!(RoomScopedControlKind::OWNERSHIP_TRANSFERRED.code(), 35);
    assert_eq!(
        RoomScopedControlKind::from_code(35).unwrap(),
        RoomScopedControlKind::OWNERSHIP_TRANSFERRED
    );
    // 36 is WORD_FILTER_SET since test round 1, T34 -- see
    // `word_filter_kind_codes_are_thirty_six_to_thirty_eight`.
    assert_eq!(
        RoomScopedControlKind::from_code(36).unwrap(),
        RoomScopedControlKind::WORD_FILTER_SET
    );
}

// Test round 1, T34: the word filter and its approvals.

fn word_filter_entry(
    text: &str,
    match_mode: RoomWordFilterMatch,
    action: RoomWordFilterAction,
) -> RoomWordFilterEntry {
    RoomWordFilterEntry {
        text: BoundedString::new(text.to_owned()).unwrap(),
        match_mode,
        action,
    }
}

/// English masked and Turkish held, held messages kept seven days.
fn word_filter_set() -> RoomWordFilterSetAction {
    RoomWordFilterSetAction {
        version: WireVersion::new(),
        presets: BoundedVec::new(vec![
            RoomWordFilterPreset {
                list: RoomWordFilterPresetList::ENGLISH,
                action: RoomWordFilterAction::MASK,
            },
            RoomWordFilterPreset {
                list: RoomWordFilterPresetList::TURKISH,
                action: RoomWordFilterAction::HOLD,
            },
        ])
        .unwrap(),
        hold_days: 7,
        ext: Default::default(),
    }
}

/// Page 3: `salak*` held, `spam` blocked.
fn word_filter_entries_set() -> RoomWordFilterEntriesSetAction {
    RoomWordFilterEntriesSetAction {
        version: WireVersion::new(),
        page: 3,
        entries: BoundedVec::new(vec![
            word_filter_entry(
                "salak",
                RoomWordFilterMatch::PREFIX,
                RoomWordFilterAction::HOLD,
            ),
            word_filter_entry(
                "spam",
                RoomWordFilterMatch::WORD,
                RoomWordFilterAction::BLOCK,
            ),
        ])
        .unwrap(),
        ext: Default::default(),
    }
}

fn message_approved() -> RoomMessageApprovedAction {
    RoomMessageApprovedAction {
        version: WireVersion::new(),
        revision_operation_id: RoomOperationId::from_bytes([9; 32]),
        ext: Default::default(),
    }
}

/// Each body assembled field by field matches its golden vector, and its
/// wrapper is V1 byte, kind, the body's length prefix and the body; a
/// settings record with both presets, a full page of 64-byte entries and an
/// approval each reach their exact bound, and nothing past it decodes.
#[test]
fn word_filter_controls_match_their_golden_vectors_at_their_exact_bounds() {
    let settings = vec![0x01, 0x02, 0x01, 0x01, 0x02, 0x02, 0x07];
    let mut entries = vec![0x01, 0x03, 0x02];
    entries.extend(prefixed(b"salak"));
    entries.extend([0x02, 0x02]);
    entries.extend(prefixed(b"spam"));
    entries.extend([0x01, 0x03]);
    let mut approved = vec![0x01];
    approved.extend([9; 32]);
    let cases = [
        (
            "word_filter_set",
            RoomScopedControlAction::word_filter_set(&word_filter_set()).unwrap(),
            36,
            settings,
        ),
        (
            "word_filter_entries_set",
            RoomScopedControlAction::word_filter_entries_set(&word_filter_entries_set()).unwrap(),
            37,
            entries,
        ),
        (
            "message_approved",
            RoomScopedControlAction::message_approved(&message_approved()).unwrap(),
            38,
            approved,
        ),
    ];
    for (name, action, kind, body) in cases {
        assert_eq!(body, vector(&format!("{name}.payload")), "{name}");
        assert_eq!(action.kind.code(), kind);
        assert_eq!(action.body.as_slice(), body.as_slice(), "{name}");
        let mut wrapper = vec![0x01, kind as u8];
        wrapper.extend(prefixed(&body));
        assert_eq!(wrapper, vector(&format!("{name}.wrapper")), "{name}");
        assert_eq!(encode_canonical_body(&action).unwrap(), wrapper);
    }
    assert_eq!(
        RoomScopedControlAction::word_filter_set(&word_filter_set())
            .unwrap()
            .decode()
            .unwrap(),
        DecodedRoomScopedControlAction::WordFilterSet(word_filter_set())
    );
    assert_eq!(
        RoomScopedControlAction::word_filter_entries_set(&word_filter_entries_set())
            .unwrap()
            .decode()
            .unwrap(),
        DecodedRoomScopedControlAction::WordFilterEntriesSet(word_filter_entries_set())
    );
    assert_eq!(
        RoomScopedControlAction::message_approved(&message_approved())
            .unwrap()
            .decode()
            .unwrap(),
        DecodedRoomScopedControlAction::MessageApproved(message_approved())
    );

    let longest = "a".repeat(ROOM_WORD_FILTER_ENTRY_BYTES);
    let full_page = RoomWordFilterEntriesSetAction {
        version: WireVersion::new(),
        page: 9,
        entries: BoundedVec::new(
            (0..ROOM_WORD_FILTER_PAGE_ENTRIES)
                .map(|_| {
                    word_filter_entry(
                        &longest,
                        RoomWordFilterMatch::PREFIX,
                        RoomWordFilterAction::BLOCK,
                    )
                })
                .collect(),
        )
        .unwrap(),
        ext: Default::default(),
    };
    let widest_settings = RoomWordFilterSetAction {
        hold_days: 90,
        ..word_filter_set()
    };
    for (bytes, bound) in [
        (
            encode_canonical_body(&widest_settings).unwrap(),
            ROOM_WORD_FILTER_SET_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&full_page).unwrap(),
            ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES,
        ),
        (
            encode_canonical_body(&message_approved()).unwrap(),
            ROOM_MESSAGE_APPROVED_ACTION_BYTES,
        ),
    ] {
        assert_eq!(bytes.len(), bound);
    }
    RoomScopedControlAction::word_filter_entries_set(&full_page).unwrap();
    let oversized = [1; ROOM_WORD_FILTER_SET_ACTION_BYTES + 1];
    assert!(decode_canonical_body::<RoomWordFilterSetAction>(&oversized).is_err());
    let oversized = [1; ROOM_MESSAGE_APPROVED_ACTION_BYTES + 1];
    assert!(decode_canonical_body::<RoomMessageApprovedAction>(&oversized).is_err());
}

/// Presets are strictly ascending by list and a record keeps held messages
/// 1 to 90 days; a page is below the tenth and every entry is unpadded, free
/// of control characters and `*`, and holds a letter or digit; an approval
/// names a nonzero revision. Unknown codes and noncanonical bytes fail to
/// decode.
#[test]
fn word_filter_controls_reject_malformed_bodies() {
    word_filter_set().validate_shape().unwrap();
    word_filter_entries_set().validate_shape().unwrap();
    message_approved().validate_shape().unwrap();

    let english = RoomWordFilterPreset {
        list: RoomWordFilterPresetList::ENGLISH,
        action: RoomWordFilterAction::MASK,
    };
    let turkish = RoomWordFilterPreset {
        list: RoomWordFilterPresetList::TURKISH,
        action: RoomWordFilterAction::BLOCK,
    };
    for (presets, hold_days, error) in [
        (
            vec![english, english],
            7,
            RoomScopedControlShapeError::InvalidWordFilterPresets,
        ),
        (
            vec![turkish, english],
            7,
            RoomScopedControlShapeError::InvalidWordFilterPresets,
        ),
        (
            vec![english],
            0,
            RoomScopedControlShapeError::InvalidWordFilterHoldDays,
        ),
        (
            Vec::new(),
            91,
            RoomScopedControlShapeError::InvalidWordFilterHoldDays,
        ),
    ] {
        let invalid = RoomWordFilterSetAction {
            version: WireVersion::new(),
            presets: BoundedVec::new(presets).unwrap(),
            hold_days,
            ext: Default::default(),
        };
        assert_eq!(invalid.validate_shape(), Err(error));
        assert!(encode_canonical_body(&invalid).is_err());
        assert!(RoomScopedControlAction::word_filter_set(&invalid).is_err());
    }

    let page_ten = RoomWordFilterEntriesSetAction {
        page: 10,
        ..word_filter_entries_set()
    };
    assert_eq!(
        page_ten.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidWordFilterPage)
    );
    assert!(RoomScopedControlAction::word_filter_entries_set(&page_ten).is_err());
    for text in ["", " spam", "spam ", "sp*m", "sp\u{7}am", "!!!", "\u{200b}"] {
        let invalid = RoomWordFilterEntriesSetAction {
            entries: BoundedVec::new(vec![word_filter_entry(
                text,
                RoomWordFilterMatch::WORD,
                RoomWordFilterAction::MASK,
            )])
            .unwrap(),
            ..word_filter_entries_set()
        };
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidWordFilterEntry),
            "{text:?}"
        );
        assert!(encode_canonical_body(&invalid).is_err(), "{text:?}");
    }
    // Two words, a Turkish entry with its own letters and a leetspeak one
    // are entries.
    for text in ["hate speech", "\u{0131}\u{015f}\u{00e7}i", "4ss"] {
        let entry = word_filter_entry(text, RoomWordFilterMatch::WORD, RoomWordFilterAction::HOLD);
        entry.validate_shape().unwrap();
    }

    let zero = RoomMessageApprovedAction {
        revision_operation_id: RoomOperationId::from_bytes([0; 32]),
        ..message_approved()
    };
    assert_eq!(
        zero.validate_shape(),
        Err(RoomScopedControlShapeError::ZeroIdentifier)
    );
    assert!(RoomScopedControlAction::message_approved(&zero).is_err());

    let settings = vector("word_filter_set.payload");
    let entries = vector("word_filter_entries_set.payload");
    let approved = vector("message_approved.payload");
    let rejects_settings =
        |input: &[u8]| decode_canonical_body::<RoomWordFilterSetAction>(input).is_err();
    let rejects_entries =
        |input: &[u8]| decode_canonical_body::<RoomWordFilterEntriesSetAction>(input).is_err();
    for (at, byte) in [(0, 2), (2, 3), (3, 0), (3, 4), (6, 0), (6, 91)] {
        let mut malformed = settings.clone();
        malformed[at] = byte;
        assert!(rejects_settings(&malformed), "{at} {byte}");
    }
    assert!(rejects_settings(&settings[..settings.len() - 1]));
    let mut trailing = settings.clone();
    trailing.push(0);
    assert!(rejects_settings(&trailing));
    // The first entry's text sits at 4..9, its match code at 9 and its
    // action at 10.
    for (at, byte) in [(0, 2), (1, 10), (9, 3), (10, 0), (10, 4), (4, b'*')] {
        let mut malformed = entries.clone();
        malformed[at] = byte;
        assert!(rejects_entries(&malformed), "{at} {byte}");
    }
    let mut trailing = entries;
    trailing.push(0);
    assert!(rejects_entries(&trailing));
    let mut zero_revision = approved;
    zero_revision[1..].fill(0);
    assert!(decode_canonical_body::<RoomMessageApprovedAction>(&zero_revision).is_err());
}

/// The word filter lives in the Space scope only, and an approval in its
/// channel's scope only.
#[test]
fn word_filter_controls_live_in_their_scopes() {
    for action in [
        RoomScopedControlAction::word_filter_set(&word_filter_set()).unwrap(),
        RoomScopedControlAction::word_filter_entries_set(&word_filter_entries_set()).unwrap(),
    ] {
        decode_room_scoped_control_action(&envelope(&action, false)).unwrap();
        assert!(matches!(
            decode_room_scoped_control_action(&envelope(&action, true)),
            Err(RoomScopedControlDecodeError::WrongScope)
        ));
    }
    let approval = RoomScopedControlAction::message_approved(&message_approved()).unwrap();
    assert_eq!(
        decode_room_scoped_control_action(&envelope(&approval, true)).unwrap(),
        DecodedRoomScopedControlAction::MessageApproved(message_approved())
    );
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&approval, false)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
}

#[test]
fn word_filter_kind_codes_are_thirty_six_to_thirty_eight() {
    for (code, kind) in [
        (36, RoomScopedControlKind::WORD_FILTER_SET),
        (37, RoomScopedControlKind::WORD_FILTER_ENTRIES_SET),
        (38, RoomScopedControlKind::MESSAGE_APPROVED),
    ] {
        assert_eq!(kind.code(), code);
        assert_eq!(RoomScopedControlKind::from_code(code).unwrap(), kind);
    }
    assert!(RoomScopedControlKind::from_code(39).is_err());
    for (code, known) in [(1, true), (2, true), (3, false)] {
        assert_eq!(RoomWordFilterMatch::from_code(code).is_ok(), known);
        assert_eq!(RoomWordFilterPresetList::from_code(code).is_ok(), known);
    }
    for code in [1, 2, 3] {
        RoomWordFilterAction::from_code(code).unwrap();
    }
    for code in [0, 4] {
        assert!(RoomWordFilterAction::from_code(code).is_err());
    }
}

/// P-FORWARD-COMPAT D5: bodies signed and stored before their frozen tail fields -- the channel
/// icon and the role look -- decode with those fields empty, so an update never makes what an
/// older build signed unreadable; a body cut short of every shape fails.
#[test]
fn bodies_from_before_their_appended_fields_decode_with_them_empty() {
    let created = channel_created(RoomChannelType::TEXT, "general");
    let bytes = encode_canonical_body(&created).unwrap();
    assert_eq!(bytes.last(), Some(&0));
    assert_eq!(
        decode_canonical_body::<RoomChannelCreatedAction>(&bytes[..bytes.len() - 1]).unwrap(),
        created
    );

    let renamed = channel_updated(Some("lounge"), None);
    let bytes = encode_canonical_body(&renamed).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomChannelUpdatedAction>(&bytes[..bytes.len() - 1]).unwrap(),
        renamed
    );

    let defined = RoomRoleDefinedAction {
        color: None,
        badge: None,
        hoist: false,
        ..role_defined()
    };
    let bytes = encode_canonical_body(&defined).unwrap();
    assert_eq!(&bytes[bytes.len() - 3..], &[0, 0, 0]);
    assert_eq!(
        decode_canonical_body::<RoomRoleDefinedAction>(&bytes[..bytes.len() - 3]).unwrap(),
        defined
    );
    assert!(decode_canonical_body::<RoomRoleDefinedAction>(&bytes[..bytes.len() - 5]).is_err());

    let updated = role_updated();
    let bytes = encode_canonical_body(&updated).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomRoleUpdatedAction>(&bytes[..bytes.len() - 3]).unwrap(),
        updated
    );
}

fn governance_checkpoint() -> RoomGovernanceCheckpointAction {
    RoomGovernanceCheckpointAction {
        version: WireVersion::new(),
        previous: Some(RoomOperationId::from_bytes([0x41; 32])),
        covered_chains: u32::MAX,
        covered_root: [0x42; 32],
        state_rows: u32::MAX,
        state_root: [0x43; 32],
        stub_count: u32::MAX,
        stub_root: [0x44; 32],
        ext: Default::default(),
    }
}

/// P-SPACE-CHECKPOINTS section 2: a checkpoint is kind 40, an even code an
/// older build ignores; its body is fixed-size whatever the Space's size, it
/// decodes in the Space scope and a channel's (slice SC5), and one naming a
/// zero previous checkpoint, no chain or no row is malformed.
#[test]
fn governance_checkpoint_is_kind_forty_fixed_size_and_governance_scoped() {
    assert_eq!(RoomScopedControlKind::GOVERNANCE_CHECKPOINT.code(), 40);
    assert_eq!(
        RoomScopedControlKind::from_code(40).unwrap(),
        RoomScopedControlKind::GOVERNANCE_CHECKPOINT
    );
    let body = governance_checkpoint();
    body.validate_shape().unwrap();
    assert_eq!(
        encode_canonical_body(&body).unwrap().len(),
        ROOM_GOVERNANCE_CHECKPOINT_ACTION_BYTES
    );
    let action = RoomScopedControlAction::governance_checkpoint(&body).unwrap();
    assert_eq!(
        decode_room_scoped_control_action(&envelope(&action, false)).unwrap(),
        DecodedRoomScopedControlAction::GovernanceCheckpoint(body.clone())
    );
    assert_eq!(
        decode_room_scoped_control_action(&envelope(&action, true)).unwrap(),
        DecodedRoomScopedControlAction::GovernanceCheckpoint(body.clone())
    );
    for malformed in [
        RoomGovernanceCheckpointAction {
            previous: Some(RoomOperationId::from_bytes([0; 32])),
            ..body.clone()
        },
        RoomGovernanceCheckpointAction {
            covered_chains: 0,
            ..body.clone()
        },
        RoomGovernanceCheckpointAction {
            state_rows: 0,
            ..body.clone()
        },
    ] {
        assert!(malformed.validate_shape().is_err());
        assert!(encode_canonical_body(&malformed).is_err());
    }
    let first = RoomGovernanceCheckpointAction {
        previous: None,
        stub_count: 0,
        ..body
    };
    first.validate_shape().unwrap();
}

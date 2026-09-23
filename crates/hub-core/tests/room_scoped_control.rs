use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{
        ChannelEpochKeyGrant, ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned,
    },
    codec::{decode_canonical_body, encode_canonical_body},
    content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, content_chunk_count},
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, DeviceId, EncryptionKeyId, ManifestId,
        RoomBrandingBlobHash, RoomBrandingId, RoomChannelId, RoomId, RoomOperationId,
    },
    limits::{
        ROOM_AVATAR_ENCODED_BYTES, ROOM_AVATAR_MAX_DIMENSION,
        ROOM_CHANNEL_KEY_EPOCH_SEALED_ACTION_BYTES, ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS,
        ROOM_SCOPED_CONTROL_BODY_BYTES, ROOM_SCOPED_OBSERVED_BANS,
        ROOM_SPACE_AVATAR_SET_ACTION_BYTES, ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES,
    },
    room_metadata::{RoomAvatarContentRef, RoomAvatarMediaType},
    room_operation::RoomOperationKind,
    room_permissions::RoomHistoryEntitlement,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::*,
    room_scoped_operation::*,
    wire::{
        ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, SparseMerkleRoot, WireVersion,
    },
};

fn cutoff() -> RoomScopedCutoffCommitment {
    RoomScopedCutoffCommitment {
        lane_count: 1,
        lane_map_root: SparseMerkleRoot::from_bytes([10; 32]),
        witness_manifest: [9; 32],
    }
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
            RoomScopedControlAction::denial(&RoomScopedDenialAction {
                kind: RoomScopedDenialKind::GRANT_REVOKED,
                grant_operation_id: Some(RoomOperationId::from_bytes([11; 32])),
                ..ban()
            })
            .unwrap(),
            false,
        ),
        (
            "ban",
            RoomScopedControlAction::denial(&ban()).unwrap(),
            false,
        ),
        (
            "unban",
            RoomScopedControlAction::observed_unban(&unban()).unwrap(),
            false,
        ),
        (
            "cutoff",
            RoomScopedControlAction::public_denial_cutoff(&inherited()).unwrap(),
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

fn ban() -> RoomScopedDenialAction {
    RoomScopedDenialAction {
        version: WireVersion::new(),
        kind: RoomScopedDenialKind::ACCOUNT_BANNED,
        subject_account_id: AccountId::from_bytes([8; 32]),
        grant_operation_id: None,
        cutoff: cutoff(),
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
    }
}

fn inherited() -> RoomPublicDenialCutoffAction {
    RoomPublicDenialCutoffAction {
        version: WireVersion::new(),
        public_denial_id: RoomOperationId::from_bytes([13; 32]),
        subject_account_id: AccountId::from_bytes([8; 32]),
        cutoff: cutoff(),
    }
}

fn target_invite() -> RoomTargetInviteAction {
    RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: AccountId::from_bytes([8; 32]),
        invite_nonce: [9; 32],
        expires_at_ms: default_room_target_invite_expiry(1000).unwrap(),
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
    operation.unsigned.id_body.operation_body =
        BoundedBytes::new(encode_canonical_body(action).unwrap()).unwrap();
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
    };
    let cancelled = RoomTargetInviteCancellationAction {
        version: WireVersion::new(),
        invite_operation_id: invite.unsigned.operation_id,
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
        let mut body = original;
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
            ..payload
        })
        .unwrap();
        decode_room_scoped_control_action(&envelope(&custom, false)).unwrap();
    }
    let maximum = RoomTargetInviteAction {
        expires_at_ms: u64::MAX,
        ..payload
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
        decode_canonical_body::<RoomTargetInviteAction>(&vec![
            0;
            hub_core::limits::ROOM_TARGET_INVITE_BODY_BYTES
                + 1
        ])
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
        operation_body: BoundedBytes::new(encode_canonical_body(action).unwrap()).unwrap(),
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
fn scoped_control_denials_and_cutoffs_reject_inconsistent_commitments() {
    let valid = ban();
    valid.validate_shape().unwrap();
    let mut invalid = valid;
    invalid.grant_operation_id = Some(RoomOperationId::from_bytes([11; 32]));
    assert_eq!(
        invalid.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidGrant)
    );
    invalid = valid;
    invalid.kind = RoomScopedDenialKind::GRANT_REVOKED;
    assert!(invalid.validate_shape().is_err());
    invalid.grant_operation_id = Some(RoomOperationId::from_bytes([0; 32]));
    assert!(invalid.validate_shape().is_err());
    invalid.grant_operation_id = Some(RoomOperationId::from_bytes([11; 32]));
    invalid.validate_shape().unwrap();
    for (count, root, manifest) in [
        (0, [10; 32], [9; 32]),
        (1, [0; 32], [9; 32]),
        (10001, [10; 32], [9; 32]),
        (1, [10; 32], [0; 32]),
    ] {
        let invalid = RoomScopedCutoffCommitment {
            lane_count: count,
            lane_map_root: SparseMerkleRoot::from_bytes(root),
            witness_manifest: manifest,
        };
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomScopedControlShapeError::InvalidCutoff)
        );
    }
    RoomScopedCutoffCommitment {
        lane_count: 0,
        lane_map_root: SparseMerkleRoot::from_bytes([0; 32]),
        ..cutoff()
    }
    .validate_shape()
    .unwrap();
    invalid = valid;
    invalid.subject_account_id = AccountId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&invalid).is_err());
    let mut invalid = inherited();
    invalid.public_denial_id = RoomOperationId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&invalid).is_err());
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
    let unban = RoomScopedControlAction::observed_unban(&unban()).unwrap();
    let inherited = RoomScopedControlAction::public_denial_cutoff(&inherited()).unwrap();
    for action in [&ban_action, &unban] {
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
    let revoke = RoomScopedControlAction::denial(&RoomScopedDenialAction {
        kind: RoomScopedDenialKind::GRANT_REVOKED,
        grant_operation_id: Some(RoomOperationId::from_bytes([11; 32])),
        ..ban()
    })
    .unwrap();
    for channel in [false, true] {
        assert!(decode_room_scoped_control_action(&envelope(&revoke, channel)).is_ok());
    }
    let mut missing = envelope(&revoke, true);
    missing.unsigned.id_body.authority.channel_proof = None;
    missing.unsigned.operation_id =
        derive_room_scoped_operation_id(&missing.unsigned.id_body).unwrap();
    assert!(matches!(
        decode_room_scoped_control_action(&missing),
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
    // S25a; 17 is CHANNEL_KEY_EPOCH_SEALED since plan slice S27b1, owner
    // decision 26; 18 is the first unassigned code.
    for code in [0, 18, u16::MAX] {
        assert!(RoomScopedControlKind::from_code(code).is_err());
    }
    for code in [0, 3, u16::MAX] {
        assert!(RoomScopedDenialKind::from_code(code).is_err());
    }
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
    for replacement in [0, 8] {
        let mut invalid = bytes.clone();
        invalid[1] = replacement;
        assert!(decode_canonical_body::<RoomScopedControlAction>(&invalid).is_err());
    }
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

#[test]
fn channel_access_grants_match_independent_canonical_vectors() {
    for (name, history) in [
        ("access_all", RoomHistoryEntitlement::ALL_RETAINED),
        ("access_from", RoomHistoryEntitlement::FROM_GRANT),
    ] {
        let grant = RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            subject_account_id: AccountId::from_bytes([8; 32]),
            subject_membership_operation_id: RoomOperationId::from_bytes([11; 32]),
            history,
        };
        let bytes = encode_canonical_body(&grant).unwrap();
        assert_eq!(bytes.len(), 66);
        assert_eq!(bytes, vector(&format!("{name}.payload")));
        assert_eq!(
            decode_canonical_body::<RoomChannelAccessGrantedAction>(&bytes).unwrap(),
            grant
        );
        let action = RoomScopedControlAction::channel_access_granted(&grant).unwrap();
        let operation = envelope(&action, true);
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
        assert_eq!(
            decode_room_scoped_control_action(&operation).unwrap(),
            DecodedRoomScopedControlAction::ChannelAccessGranted(grant)
        );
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
fn channel_access_grants_reject_zero_selectors_and_noncanonical_payloads() {
    let bytes = vector("access_all.payload");
    for range in [1..33, 33..65] {
        let mut invalid = bytes.clone();
        invalid[range].fill(0);
        assert!(decode_canonical_body::<RoomChannelAccessGrantedAction>(&invalid).is_err());
    }
    for (index, value) in [(0, 0), (0, 2), (65, 0), (65, 3), (65, 127)] {
        let mut invalid = bytes.clone();
        invalid[index] = value;
        assert!(decode_canonical_body::<RoomChannelAccessGrantedAction>(&invalid).is_err());
    }
    for index in [0, 65] {
        let mut overlong = bytes.clone();
        overlong[index] |= 0x80;
        overlong.insert(index + 1, 0);
        assert!(decode_canonical_body::<RoomChannelAccessGrantedAction>(&overlong).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomChannelAccessGrantedAction>(&trailing).is_err());
    assert!(decode_canonical_body::<RoomChannelAccessGrantedAction>(&bytes[..65]).is_err());
    let wrapper = RoomScopedControlAction {
        version: WireVersion::new(),
        kind: RoomScopedControlKind::CHANNEL_ACCESS_GRANTED,
        body: BoundedBytes::new(trailing).unwrap(),
    };
    assert!(encode_canonical_body(&wrapper).is_err());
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
        assert!(decode_canonical_body::<RoomSpaceJoinPolicySetAction>(&invalid).is_err());
    }
}

#[test]
fn space_join_policy_set_kind_code_is_sixteen() {
    // Code 17 was still unassigned when this probe was written for S25a; it
    // is CHANNEL_KEY_EPOCH_SEALED as of plan slice S27b1 -- see
    // `channel_key_epoch_sealed_kind_code_is_seventeen` for that probe now.
    assert_eq!(RoomScopedControlKind::SPACE_JOIN_POLICY_SET.code(), 16);
    assert!(RoomScopedControlKind::from_code(16).is_ok());
}

// ADR 0055 plan slice S27b1, owner decision 26: sealed channel epoch key
// grants, moved into the channel's own operation log.

/// A shape-valid, maximum-size [`ChannelEpochKeyGrant`] (455 canonical
/// bytes, the same ceiling `crates/hub-core/tests/channel_key_epoch.rs`'s own
/// `epoch_grant` fixture hits): every selector is a fixed 32/48/64-byte
/// identity, so only the two `u32` generation varints and the `u64` sequence
/// varint affect encoded length, and `u32::MAX`/`u64::MAX` push every one of
/// them to its own maximum Postcard varint width.
fn maximal_epoch_key_grant(
    epoch_id: ChannelKeyEpochId,
    grantor_account_id: AccountId,
    grantor_device_id: DeviceId,
    grantor_manifest_id: ManifestId,
    target_device_id: DeviceId,
) -> ChannelEpochKeyGrant {
    ChannelEpochKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelEpochKeyGrantUnsigned {
            version: WireVersion::new(),
            aad: ChannelEpochKeyGrantAad {
                version: WireVersion::new(),
                epoch_id,
                grantor_account_id,
                grantor_device_id,
                grantor_device_generation: u32::MAX,
                grantor_manifest_id,
                target_account_id: AccountId::from_bytes([40; 32]),
                target_device_id,
                target_device_generation: u32::MAX,
                target_manifest_id: ManifestId::from_bytes([41; 32]),
                target_encryption_key_id: EncryptionKeyId::from_bytes([42; 32]),
                recipient_access_grant_operation_id: RoomOperationId::from_bytes([43; 32]),
                grant_sequence: u64::MAX,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([44; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([45; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([46; 64]),
    }
}

/// [`ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS`] maximal grants (see
/// [`maximal_epoch_key_grant`]) sharing one grantor and all naming
/// `epoch_id`, with strictly ascending `target_device_id`s -- a shape-valid,
/// maximum-size `grants` list.
fn maximal_channel_key_epoch_sealed_grants(
    epoch_id: ChannelKeyEpochId,
) -> Vec<ChannelEpochKeyGrant> {
    let grantor_account_id = AccountId::from_bytes([21; 32]);
    let grantor_device_id = DeviceId::from_bytes([22; 32]);
    let grantor_manifest_id = ManifestId::from_bytes([23; 32]);
    (1..=ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS as u8)
        .map(|target| {
            maximal_epoch_key_grant(
                epoch_id,
                grantor_account_id,
                grantor_device_id,
                grantor_manifest_id,
                DeviceId::from_bytes([target; 32]),
            )
        })
        .collect()
}

fn channel_key_epoch_sealed(epoch_id: ChannelKeyEpochId) -> ChannelKeyEpochSealedAction {
    ChannelKeyEpochSealedAction {
        version: WireVersion::new(),
        epoch_id,
        grants: BoundedVec::new(maximal_channel_key_epoch_sealed_grants(epoch_id)).unwrap(),
    }
}

#[test]
fn channel_key_epoch_sealed_round_trips_and_hits_its_exact_bound() {
    let epoch_id = ChannelKeyEpochId::from_bytes([9; 32]);
    let action = channel_key_epoch_sealed(epoch_id);
    action.validate_shape().unwrap();
    let bytes = encode_canonical_body(&action).unwrap();
    assert_eq!(bytes.len(), ROOM_CHANNEL_KEY_EPOCH_SEALED_ACTION_BYTES);
    assert_eq!(
        decode_canonical_body::<ChannelKeyEpochSealedAction>(&bytes).unwrap(),
        action
    );

    // Channel-authority only: this scope binds the sealed grants to one
    // channel, so an otherwise identical Space-scoped envelope is out of
    // partition, exactly as CHANNEL_KEY_EPOCH's own is.
    let control = RoomScopedControlAction::channel_key_epoch_sealed(&action).unwrap();
    let operation = envelope(&control, true);
    assert_eq!(
        decode_room_scoped_control_action(&operation).unwrap(),
        DecodedRoomScopedControlAction::ChannelKeyEpochSealed(action)
    );
    assert!(matches!(
        decode_room_scoped_control_action(&envelope(&control, false)),
        Err(RoomScopedControlDecodeError::WrongScope)
    ));
}

#[test]
fn channel_key_epoch_sealed_rejects_malformed_grant_lists() {
    let epoch_id = ChannelKeyEpochId::from_bytes([9; 32]);
    let valid = channel_key_epoch_sealed(epoch_id);
    valid.validate_shape().unwrap();

    // Zero epoch id.
    let mut zero_epoch = valid.clone();
    zero_epoch.epoch_id = ChannelKeyEpochId::from_bytes([0; 32]);
    assert_eq!(
        zero_epoch.validate_shape(),
        Err(RoomScopedControlShapeError::ZeroIdentifier)
    );

    // Empty grants.
    let empty = ChannelKeyEpochSealedAction {
        grants: BoundedVec::new(vec![]).unwrap(),
        ..valid.clone()
    };
    assert_eq!(
        empty.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidChannelKeyEpochSealedGrants)
    );

    // A grant that fails its own shape (zero target account id).
    let mut invalid_grant = valid.clone();
    let mut grants = invalid_grant.grants.into_inner();
    grants[0].unsigned.aad.target_account_id = AccountId::from_bytes([0; 32]);
    invalid_grant.grants = BoundedVec::new(grants).unwrap();
    assert_eq!(
        invalid_grant.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidChannelEpochKeyGrant)
    );

    // A grant naming a different epoch than the action's own.
    let mut epoch_mismatch = valid.clone();
    let mut grants = epoch_mismatch.grants.into_inner();
    grants[0].unsigned.aad.epoch_id = ChannelKeyEpochId::from_bytes([200; 32]);
    epoch_mismatch.grants = BoundedVec::new(grants).unwrap();
    assert_eq!(
        epoch_mismatch.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidChannelKeyEpochSealedGrants)
    );

    // Two grants from different grantors.
    let mut mixed_grantor = valid.clone();
    let mut grants = mixed_grantor.grants.into_inner();
    grants[1].unsigned.aad.grantor_account_id = AccountId::from_bytes([99; 32]);
    mixed_grantor.grants = BoundedVec::new(grants).unwrap();
    assert_eq!(
        mixed_grantor.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidChannelKeyEpochSealedGrants)
    );

    // Unsorted targets.
    let mut unsorted = valid.clone();
    let mut grants = unsorted.grants.into_inner();
    grants.swap(0, 1);
    unsorted.grants = BoundedVec::new(grants).unwrap();
    assert_eq!(
        unsorted.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidChannelKeyEpochSealedGrants)
    );

    // Duplicate targets.
    let mut duplicate = valid.clone();
    let mut grants = duplicate.grants.into_inner();
    grants[1].unsigned.aad.target_device_id = grants[0].unsigned.aad.target_device_id;
    duplicate.grants = BoundedVec::new(grants).unwrap();
    assert_eq!(
        duplicate.validate_shape(),
        Err(RoomScopedControlShapeError::InvalidChannelKeyEpochSealedGrants)
    );
}

#[test]
fn channel_key_epoch_sealed_kind_code_is_seventeen() {
    assert_eq!(RoomScopedControlKind::CHANNEL_KEY_EPOCH_SEALED.code(), 17);
    assert!(RoomScopedControlKind::from_code(17).is_ok());
    assert!(RoomScopedControlKind::from_code(18).is_err());
}

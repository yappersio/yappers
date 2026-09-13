use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, RoomOperationId},
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedControlAction, decode_room_scoped_control_action,
    },
    room_scoped_operation::{
        RoomScopedOperationUnsigned, SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_room_scoped_operation_signature,
};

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

struct FixedEntropy;
impl EntropySource for FixedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(5);
        Ok(())
    }
}

fn signed(name: &str) -> (DeviceKeyBundle, SignedRoomScopedOperation) {
    let device = DeviceKeyBundle::generate(1, &mut FixedEntropy).unwrap();
    let unsigned: RoomScopedOperationUnsigned =
        decode_canonical_body(&vector(&format!("{name}.unsigned"))).unwrap();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    (device, signed)
}

#[test]
fn scoped_control_signatures_match_independent_transcripts_and_ed25519_vectors() {
    for name in [
        "ban",
        "revoke",
        "unban",
        "cutoff",
        "access_all",
        "access_from",
        "invite",
        "invite_accept",
        "invite_cancel",
    ] {
        let (device, signed) = signed(name);
        assert_eq!(
            device.signing_key().public_key().as_bytes().as_slice(),
            vector("public_key")
        );
        assert_eq!(
            signature_preimage(
                SignatureDomain::RoomScopedOperation,
                &encode_canonical_body(&signed.unsigned).unwrap()
            )
            .unwrap(),
            vector(&format!("{name}.transcript"))
        );
        assert_eq!(
            signed.device_signature.as_bytes().as_slice(),
            vector(&format!("{name}.signature"))
        );
        verify_room_scoped_operation_signature(device.signing_key().public_key(), &signed).unwrap();
        decode_room_scoped_control_action(&signed).unwrap();
    }
}

#[test]
fn target_invite_decision_signatures_and_linked_request_bind_exact_context() {
    let (key, invite) = signed("invite");
    let (_, acceptance) = signed("invite_accept");
    let (_, cancellation) = signed("invite_cancel");
    let request: hub_core::room_target_join::SignedRoomTargetJoinRequest =
        decode_canonical_body(&vector("invite_request.signed")).unwrap();
    let request_key = hub_core::wire::Ed25519PublicKey::from_bytes(
        ed25519_dalek::SigningKey::from_bytes(&[7; 32])
            .verifying_key()
            .to_bytes(),
    );
    hub_crypto::verify_room_target_join_request_signature(request_key, &request).unwrap();
    hub_core::room_scoped_control::validate_target_invite_acceptance_context(
        &invite,
        &request,
        &acceptance,
    )
    .unwrap();
    hub_core::room_scoped_control::validate_target_invite_cancellation_context(
        &invite,
        &cancellation,
    )
    .unwrap();
    for original in [acceptance, cancellation] {
        for field in 0..4 {
            let mut changed = original.clone();
            let action = match decode_room_scoped_control_action(&changed).unwrap() {
                DecodedRoomScopedControlAction::TargetInviteAccepted(mut body) => {
                    match field {
                        0 => body.invite_operation_id = RoomOperationId::from_bytes([22; 32]),
                        1 => {
                            body.request_digest =
                                hub_core::ids::RoomTargetJoinRequestDigest::from_bytes([22; 32])
                        }
                        2 => body.target_account_id = AccountId::from_bytes([22; 32]),
                        _ => changed.unsigned.id_body.created_at_ms += 1,
                    }
                    RoomScopedControlAction::target_invite_accepted(&body).unwrap()
                }
                DecodedRoomScopedControlAction::TargetInviteCancelled(mut body) => {
                    match field {
                        0=>body.invite_operation_id=RoomOperationId::from_bytes([22;32]),
                        1=>changed.unsigned.id_body.author_account_id=AccountId::from_bytes([22;32]),
                        2=>changed.unsigned.id_body.authority.authorizing_grant=hub_core::room_scoped_operation::RoomScopedGrantReference {kind:hub_core::room_scoped_operation::RoomScopedGrantKind::PUBLIC_OPERATION,operation_id:Some(RoomOperationId::from_bytes([22;32]))},
                        _=>changed.unsigned.id_body.created_at_ms+=1,
                    }
                    RoomScopedControlAction::target_invite_cancelled(&body).unwrap()
                }
                _ => panic!("decision vector"),
            };
            changed.unsigned.id_body.operation_body =
                BoundedBytes::new(encode_canonical_body(&action).unwrap()).unwrap();
            changed.unsigned.operation_id =
                derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
            decode_room_scoped_control_action(&changed).unwrap();
            assert_eq!(
                verify_room_scoped_operation_signature(key.signing_key().public_key(), &changed)
                    .unwrap_err(),
                CryptoError::InvalidSignature
            );
        }
    }
}

#[test]
fn channel_access_signatures_bind_subject_membership_history_and_scope() {
    for name in ["access_all", "access_from"] {
        let (device, signed) = signed(name);
        for mutation in 0..4 {
            let mut changed = signed.clone();
            let DecodedRoomScopedControlAction::ChannelAccessGranted(mut grant) =
                decode_room_scoped_control_action(&changed).unwrap()
            else {
                panic!("access vector");
            };
            match mutation {
                0 => grant.subject_account_id = AccountId::from_bytes([20; 32]),
                1 => grant.subject_membership_operation_id = RoomOperationId::from_bytes([21; 32]),
                2 => {
                    grant.history = if grant.history
                        == hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED
                    {
                        hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT
                    } else {
                        hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED
                    }
                }
                3 => {
                    changed.unsigned.id_body.scope.channel_id =
                        Some(hub_core::ids::RoomChannelId::from_bytes([22; 32]));
                    let proof = changed
                        .unsigned
                        .id_body
                        .authority
                        .channel_proof
                        .as_mut()
                        .unwrap();
                    proof.scope = changed.unsigned.id_body.scope;
                    proof.generation.scope_id =
                        hub_core::room_scope::derive_room_scope_id(&proof.scope).unwrap();
                }
                _ => unreachable!(),
            }
            changed.unsigned.id_body.operation_body = BoundedBytes::new(
                encode_canonical_body(
                    &RoomScopedControlAction::channel_access_granted(&grant).unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
            changed.unsigned.operation_id =
                derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
            decode_room_scoped_control_action(&changed).unwrap();
            assert_eq!(
                verify_room_scoped_operation_signature(device.signing_key().public_key(), &changed)
                    .unwrap_err(),
                CryptoError::InvalidSignature
            );
        }
    }
}

#[test]
fn target_invite_signatures_bind_actor_target_nonce_window_and_permission_proof() {
    let (device, original) = signed("invite");
    for mutation in 0..10 {
        let mut changed = original.clone();
        let DecodedRoomScopedControlAction::TargetInviteCreated(mut invite) =
            decode_room_scoped_control_action(&changed).unwrap()
        else {
            panic!("invite vector");
        };
        match mutation {
            0 => invite.target_account_id = AccountId::from_bytes([22; 32]),
            1 => invite.invite_nonce = [22; 32],
            2 => invite.expires_at_ms += 1,
            3 => changed.unsigned.id_body.created_at_ms += 1,
            4 => changed.unsigned.id_body.author_account_id = AccountId::from_bytes([22; 32]),
            5 => {
                changed.unsigned.id_body.author_device_id =
                    hub_core::ids::DeviceId::from_bytes([22; 32])
            }
            6 => changed.unsigned.id_body.author_device_generation += 1,
            7 => {
                changed.unsigned.id_body.author_manifest_id =
                    hub_core::ids::ManifestId::from_bytes([22; 32])
            }
            8 => {
                changed.unsigned.id_body.authority.authorizing_grant =
                    hub_core::room_scoped_operation::RoomScopedGrantReference {
                        kind:
                            hub_core::room_scoped_operation::RoomScopedGrantKind::PUBLIC_OPERATION,
                        operation_id: Some(RoomOperationId::from_bytes([22; 32])),
                    }
            }
            9 => {
                changed.unsigned.id_body.scope.room_id =
                    hub_core::ids::RoomId::from_bytes([22; 32]);
                let proof = &mut changed.unsigned.id_body.authority.space_proof;
                proof.scope = changed.unsigned.id_body.scope;
                proof.generation.scope_id =
                    hub_core::room_scope::derive_room_scope_id(&proof.scope).unwrap();
            }
            _ => unreachable!(),
        }
        changed.unsigned.id_body.operation_body = BoundedBytes::new(
            encode_canonical_body(
                &RoomScopedControlAction::target_invite_created(&invite).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        changed.unsigned.operation_id =
            derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
        decode_room_scoped_control_action(&changed).unwrap();
        assert_eq!(
            verify_room_scoped_operation_signature(device.signing_key().public_key(), &changed)
                .unwrap_err(),
            CryptoError::InvalidSignature
        );
    }
    // Expiry is acceptance policy, not cryptographic signature validity.
    assert!(
        hub_core::room_scoped_control::validate_target_invite_acceptance_time(&original, u64::MAX)
            .is_err()
    );
    verify_room_scoped_operation_signature(device.signing_key().public_key(), &original).unwrap();
}

#[test]
fn scoped_control_signature_rejects_rebound_denial_subject_witness_and_observed_set() {
    for name in ["ban", "revoke", "unban", "cutoff"] {
        let (device, signed) = signed(name);
        for change_subject in [false, true] {
            let changed = match decode_room_scoped_control_action(&signed).unwrap() {
                DecodedRoomScopedControlAction::Denial(mut body) => {
                    if change_subject {
                        body.subject_account_id = AccountId::from_bytes([20; 32]);
                    } else if body.grant_operation_id.is_some() {
                        body.grant_operation_id = Some(RoomOperationId::from_bytes([20; 32]));
                    } else {
                        body.cutoff.witness_manifest = [20; 32];
                    }
                    RoomScopedControlAction::denial(&body).unwrap()
                }
                DecodedRoomScopedControlAction::ObservedUnban(mut body) => {
                    if change_subject {
                        body.subject_account_id = AccountId::from_bytes([20; 32]);
                    } else {
                        body.observed_ban_ids =
                            hub_core::bounded::BoundedVec::new(vec![RoomOperationId::from_bytes(
                                [20; 32],
                            )])
                            .unwrap();
                    }
                    RoomScopedControlAction::observed_unban(&body).unwrap()
                }
                DecodedRoomScopedControlAction::PublicDenialCutoff(mut body) => {
                    if change_subject {
                        body.subject_account_id = AccountId::from_bytes([20; 32]);
                    } else {
                        body.public_denial_id = RoomOperationId::from_bytes([20; 32]);
                    }
                    RoomScopedControlAction::public_denial_cutoff(&body).unwrap()
                }
                DecodedRoomScopedControlAction::ChannelAccessGranted(_) => {
                    unreachable!("this regression selects only denial vectors")
                }
                DecodedRoomScopedControlAction::TargetInviteCreated(_) => {
                    unreachable!("this regression selects only denial vectors")
                }
                DecodedRoomScopedControlAction::TargetInviteAccepted(_)
                | DecodedRoomScopedControlAction::TargetInviteCancelled(_) => {
                    unreachable!("this regression selects only denial vectors")
                }
            };
            let mut rebound = signed.clone();
            rebound.unsigned.id_body.operation_body =
                BoundedBytes::new(encode_canonical_body(&changed).unwrap()).unwrap();
            rebound.unsigned.operation_id =
                derive_room_scoped_operation_id(&rebound.unsigned.id_body).unwrap();
            decode_room_scoped_control_action(&rebound).unwrap();
            assert_eq!(
                verify_room_scoped_operation_signature(device.signing_key().public_key(), &rebound)
                    .unwrap_err(),
                CryptoError::InvalidSignature
            );
        }
    }
}

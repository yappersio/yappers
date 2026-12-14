#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::decode_canonical_body,
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, RoomChannelId, RoomOperationId},
    room_permissions::RoomHistoryEntitlement,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantedAction, RoomChannelAccessGrantee,
        RoomChannelAccessMode, RoomChannelAccessRevokedAction, RoomScopedControlAction,
        decode_room_scoped_control_action,
    },
    room_scoped_governance::{GovernanceHeader, GovernanceRecord},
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `action` as a GOVERNANCE operation's body (ADR 0055 plan slice S46m): a
/// governance record whose header is empty, as in the shared vectors.
fn governance_body(action: &RoomScopedControlAction) -> Vec<u8> {
    encode_canonical_body(&GovernanceRecord {
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        },
        action: action.clone(),
    })
    .unwrap()
}

struct FixedEntropy;
impl EntropySource for FixedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(5);
        Ok(())
    }
}

/// Fixed entropy of a chosen byte, for finding a vector's original device key.
struct FixedEntropySeed(u8);
impl EntropySource for FixedEntropySeed {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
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
        "leave",
        "unban",
        "access_member",
        "access_role",
        "access_everyone",
        "access_revoke",
        "invite",
        "invite_accept",
        "invite_cancel",
        "role_define",
        "role_update",
        "role_delete",
        "role_assign",
        "role_unassign",
        "admin_appoint",
        "admin_remove",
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
    let DecodedRoomScopedControlAction::TargetInviteAccepted(accepted) =
        decode_room_scoped_control_action(&acceptance).unwrap()
    else {
        panic!("acceptance vector");
    };
    let request_key = hub_core::wire::Ed25519PublicKey::from_bytes(
        ed25519_dalek::SigningKey::from_bytes(&[7; 32])
            .verifying_key()
            .to_bytes(),
    );
    // The acceptance now carries the complete signed join request inline.
    hub_crypto::verify_room_target_join_request_signature(request_key, &accepted.request).unwrap();
    hub_core::room_scoped_control::validate_target_invite_acceptance_context(&invite, &acceptance)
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
                        // A tampered field inside the inline request: still a
                        // shape-valid signed request, but no longer the one
                        // the target actually signed, so the binding fails.
                        1 => {
                            body.request.unsigned.requester_account_id =
                                AccountId::from_bytes([22; 32])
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
                BoundedBytes::new(governance_body(&action)).unwrap();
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

/// ADR 0055 plan slice S34c, owner decision 32: a channel access grant's
/// signature binds its grantee, history entitlement, mode and channel, and a
/// revocation's the grant it names and its channel.
#[test]
fn channel_access_signatures_bind_grantee_history_mode_grant_and_channel() {
    for name in [
        "access_member",
        "access_role",
        "access_everyone",
        "access_revoke",
    ] {
        let (device, signed) = signed(name);
        let rejects = |changed: &SignedRoomScopedOperation| {
            decode_room_scoped_control_action(changed).unwrap();
            assert_eq!(
                verify_room_scoped_operation_signature(device.signing_key().public_key(), changed)
                    .unwrap_err(),
                CryptoError::InvalidSignature
            );
        };
        for mutation in 0..3_u8 {
            let action = match decode_room_scoped_control_action(&signed).unwrap() {
                DecodedRoomScopedControlAction::ChannelAccessGranted(grant) => {
                    RoomScopedControlAction::channel_access_granted(&mutated_grant(grant, mutation))
                }
                DecodedRoomScopedControlAction::ChannelAccessRevoked(revocation) => {
                    let revocation = RoomChannelAccessRevokedAction {
                        grant_operation_id: RoomOperationId::from_bytes([20 + mutation; 32]),
                        ..revocation.clone()
                    };
                    RoomScopedControlAction::channel_access_revoked(&revocation)
                }
                decoded => panic!("{name} is no channel access vector: {decoded:?}"),
            }
            .unwrap();
            let mut changed = signed.clone();
            changed.unsigned.id_body.operation_body =
                BoundedBytes::new(governance_body(&action)).unwrap();
            changed.unsigned.operation_id =
                derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
            rejects(&changed);
        }
        // The very same action in another channel.
        let mut moved = signed.clone();
        moved.unsigned.id_body.scope.channel_id = Some(RoomChannelId::from_bytes([22; 32]));
        let channel_scope = moved
            .unsigned
            .id_body
            .authority
            .channel_scope
            .as_mut()
            .unwrap();
        *channel_scope = moved.unsigned.id_body.scope;
        moved.unsigned.operation_id =
            derive_room_scoped_operation_id(&moved.unsigned.id_body).unwrap();
        rejects(&moved);
    }
}

/// `grant` with its grantee (`mutation` 0), history entitlement (1) or mode
/// (2) changed.
fn mutated_grant(
    mut grant: RoomChannelAccessGrantedAction,
    mutation: u8,
) -> RoomChannelAccessGrantedAction {
    let other = RoomOperationId::from_bytes([21; 32]);
    match mutation {
        0 => {
            grant.grantee = match grant.grantee {
                RoomChannelAccessGrantee::Member { account_id, .. } => {
                    RoomChannelAccessGrantee::Member {
                        account_id,
                        membership_operation_id: other,
                    }
                }
                RoomChannelAccessGrantee::Role { .. } | RoomChannelAccessGrantee::Everyone => {
                    RoomChannelAccessGrantee::Role { role_id: other }
                }
            }
        }
        1 => {
            grant.history = match grant.history {
                RoomHistoryEntitlement::ALL_RETAINED => RoomHistoryEntitlement::FROM_GRANT,
                _ => RoomHistoryEntitlement::ALL_RETAINED,
            }
        }
        _ => {
            grant.mode = match grant.mode {
                RoomChannelAccessMode::READ_WRITE => RoomChannelAccessMode::READ_ONLY,
                _ => RoomChannelAccessMode::READ_WRITE,
            }
        }
    }
    grant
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
                changed.unsigned.id_body.authority.space_scope = changed.unsigned.id_body.scope;
            }
            _ => unreachable!(),
        }
        let action = RoomScopedControlAction::target_invite_created(&invite).unwrap();
        changed.unsigned.id_body.operation_body =
            BoundedBytes::new(governance_body(&action)).unwrap();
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
fn scoped_control_signature_rejects_rebound_denial_subject_and_observed_set() {
    for name in ["ban", "revoke", "leave", "unban"] {
        let (device, signed) = signed(name);
        for change_subject in [false, true] {
            let changed = match decode_room_scoped_control_action(&signed).unwrap() {
                DecodedRoomScopedControlAction::Denial(mut body) => {
                    if change_subject {
                        body.subject_account_id = AccountId::from_bytes([20; 32]);
                    } else if body.grant_operation_id.is_some() {
                        body.grant_operation_id = Some(RoomOperationId::from_bytes([20; 32]));
                    } else {
                        // A ban names nothing else to rebind.
                        continue;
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
                DecodedRoomScopedControlAction::SpaceCreated(_)
                | DecodedRoomScopedControlAction::ChannelCreated(_)
                | DecodedRoomScopedControlAction::ChannelAppSet(_)
                | DecodedRoomScopedControlAction::ChannelKeyEpoch(_)
                | DecodedRoomScopedControlAction::CategoryCreated(_)
                | DecodedRoomScopedControlAction::CategoryUpdated(_)
                | DecodedRoomScopedControlAction::CategoryArchived(_)
                | DecodedRoomScopedControlAction::ChannelPlacementSet(_)
                | DecodedRoomScopedControlAction::SpaceAvatarSet(_)
                | DecodedRoomScopedControlAction::SpaceJoinPolicySet(_)
                | DecodedRoomScopedControlAction::SpaceInfrastructureSet(_)
                | DecodedRoomScopedControlAction::RoleDefined(_)
                | DecodedRoomScopedControlAction::RoleUpdated(_)
                | DecodedRoomScopedControlAction::RoleDeleted(_)
                | DecodedRoomScopedControlAction::RoleAssigned(_)
                | DecodedRoomScopedControlAction::RoleUnassigned(_)
                | DecodedRoomScopedControlAction::AdminAppointed(_)
                | DecodedRoomScopedControlAction::AdminRemoved(_)
                | DecodedRoomScopedControlAction::ChannelAccessRevoked(_)
                | DecodedRoomScopedControlAction::SpaceHistoryPolicySet(_)
                | DecodedRoomScopedControlAction::ChannelUpdated(_)
                | DecodedRoomScopedControlAction::ChannelArchived(_)
                | DecodedRoomScopedControlAction::SpaceUpdated(_)
                | DecodedRoomScopedControlAction::SpaceArchived(_)
                | DecodedRoomScopedControlAction::MessagePinned(_)
                | DecodedRoomScopedControlAction::MessageUnpinned(_)
                | DecodedRoomScopedControlAction::LossVoided(_)
                | DecodedRoomScopedControlAction::AutoModSet(_)
                | DecodedRoomScopedControlAction::AutoModLinkDomainsSet(_)
                | DecodedRoomScopedControlAction::MemberTimedOut(_)
                | DecodedRoomScopedControlAction::SpaceJoinGuardSet(_)
                | DecodedRoomScopedControlAction::OnboardingSet(_)
                | DecodedRoomScopedControlAction::OnboardingAccepted(_)
                | DecodedRoomScopedControlAction::CreationBucketOpened(_)
                | DecodedRoomScopedControlAction::ThreadCreated(_)
                | DecodedRoomScopedControlAction::ThreadUpdated(_)
                | DecodedRoomScopedControlAction::ForumTagsSet(_)
                | DecodedRoomScopedControlAction::OwnershipOffered(_)
                | DecodedRoomScopedControlAction::OwnershipAccepted(_)
                | DecodedRoomScopedControlAction::OwnershipOfferClosed(_)
                | DecodedRoomScopedControlAction::WordFilterSet(_)
                | DecodedRoomScopedControlAction::WordFilterEntriesSet(_)
                | DecodedRoomScopedControlAction::MessageApproved(_)
                | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_)
                | DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_)
                | DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_)
                | DecodedRoomScopedControlAction::ChannelPermissionSyncSet(_)
                | DecodedRoomScopedControlAction::MemberPurged(_)
                | DecodedRoomScopedControlAction::DevicePastFixed(_)
                | DecodedRoomScopedControlAction::ContentPruned(_)
                | DecodedRoomScopedControlAction::ChannelSlowModeSet(_)
                | DecodedRoomScopedControlAction::NewMemberWaitSet(_)
                | DecodedRoomScopedControlAction::JoinLinkCreated(_)
                | DecodedRoomScopedControlAction::JoinLinkRevoked(_)
                | DecodedRoomScopedControlAction::SpaceSoundAdded(_)
                | DecodedRoomScopedControlAction::SpaceSoundUpdated(_)
                | DecodedRoomScopedControlAction::SpaceSoundRemoved(_)
                | DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_)
                | DecodedRoomScopedControlAction::GovernanceCheckpoint(_)
                | DecodedRoomScopedControlAction::Unknown(_) => {
                    unreachable!("this regression selects only denial vectors")
                }
            };
            let mut rebound = signed.clone();
            rebound.unsigned.id_body.operation_body =
                BoundedBytes::new(governance_body(&changed)).unwrap();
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

/// ADR 0055 plan slice S33a, owner decision 30: a role or Admin control's
/// signature binds the mask it grants, the role, subject, assignment or
/// appointment it names.
#[test]
fn role_and_admin_signatures_bind_their_mask_subject_and_reference() {
    for name in [
        "role_define",
        "role_update",
        "role_delete",
        "role_assign",
        "role_unassign",
        "admin_appoint",
        "admin_remove",
    ] {
        let (device, signed) = signed(name);
        let other = RoomOperationId::from_bytes([20; 32]);
        let changed = match decode_room_scoped_control_action(&signed).unwrap() {
            DecodedRoomScopedControlAction::RoleDefined(mut body) => {
                body.permissions = hub_core::room_permissions::RoomPermissions::ALL_ASSIGNABLE;
                RoomScopedControlAction::role_defined(&body).unwrap()
            }
            DecodedRoomScopedControlAction::RoleUpdated(mut body) => {
                body.role_id = other;
                RoomScopedControlAction::role_updated(&body).unwrap()
            }
            DecodedRoomScopedControlAction::RoleDeleted(mut body) => {
                body.role_id = other;
                RoomScopedControlAction::role_deleted(&body).unwrap()
            }
            DecodedRoomScopedControlAction::RoleAssigned(mut body) => {
                body.subject_account_id = AccountId::from_bytes([20; 32]);
                RoomScopedControlAction::role_assigned(&body).unwrap()
            }
            DecodedRoomScopedControlAction::RoleUnassigned(mut body) => {
                body.assignment_operation_id = other;
                RoomScopedControlAction::role_unassigned(&body).unwrap()
            }
            DecodedRoomScopedControlAction::AdminAppointed(mut body) => {
                body.subject_membership_operation_id = other;
                RoomScopedControlAction::admin_appointed(&body).unwrap()
            }
            DecodedRoomScopedControlAction::AdminRemoved(mut body) => {
                body.appointment_operation_id = other;
                RoomScopedControlAction::admin_removed(&body).unwrap()
            }
            decoded => panic!("{name} is no role or Admin vector: {decoded:?}"),
        };
        let mut rebound = signed.clone();
        rebound.unsigned.id_body.operation_body =
            BoundedBytes::new(governance_body(&changed)).unwrap();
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

/// ADR 0063: an ownership offer, acceptance and close carry their author
/// account's root signature over the digest of their whole id body with the
/// signature zeroed. It verifies from the operation alone; any change to the
/// place, subject, authority, parents or time, a replay of another record's
/// signature, or another account's root, fails. A root never signs a record
/// another account authors.
#[test]
fn ownership_title_records_carry_their_author_root_signature() {
    use hub_core::{
        bounded::BoundedVec,
        room_scoped_control::{
            RoomOwnershipAcceptedAction, RoomOwnershipOfferClosedAction,
            RoomOwnershipOfferedAction, SpaceTitleRecordSigned,
        },
        wire::{Ed25519Signature, WireVersion},
    };
    use hub_crypto::{AccountMnemonic, governance::verify_space_title_record};

    struct Filled(u8);
    impl EntropySource for Filled {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            Ok(())
        }
    }
    let root_of = |byte| {
        AccountMnemonic::generate(&mut Filled(byte))
            .unwrap()
            .derive_root_signing_key()
            .unwrap()
    };
    let root = root_of(9);
    let stranger = root_of(10);
    let (_, template) = signed("admin_appoint");
    let operation = |action: &RoomScopedControlAction,
                     seq: u64,
                     mutate: &dyn Fn(&mut SignedRoomScopedOperation)| {
        let mut operation = template.clone();
        let body = &mut operation.unsigned.id_body;
        body.author_account_id = root.account_id();
        body.author_seq = seq;
        body.previous_operation_id = Some(RoomOperationId::from_bytes([30; 32]));
        body.operation_body = BoundedBytes::new(governance_body(action)).unwrap();
        mutate(&mut operation);
        operation.unsigned.operation_id =
            derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
        operation
    };
    let unchanged = |_: &mut SignedRoomScopedOperation| {};
    fn offer(signature: Ed25519Signature) -> RoomOwnershipOfferedAction {
        RoomOwnershipOfferedAction {
            version: WireVersion::new(),
            new_owner_account_id: AccountId::from_bytes([8; 32]),
            new_owner_membership_operation_id: RoomOperationId::from_bytes([11; 32]),
            account_signature: signature,
            ext: Default::default(),
        }
    }
    fn offered(signature: Ed25519Signature) -> RoomScopedControlAction {
        RoomScopedControlAction::ownership_offered(&offer(signature)).unwrap()
    }
    fn accepted(signature: Ed25519Signature) -> RoomScopedControlAction {
        RoomScopedControlAction::ownership_accepted(&RoomOwnershipAcceptedAction {
            version: WireVersion::new(),
            offer_operation_id: RoomOperationId::from_bytes([12; 32]),
            account_signature: signature,
            ext: Default::default(),
        })
        .unwrap()
    }
    fn closed(signature: Ed25519Signature) -> RoomScopedControlAction {
        RoomScopedControlAction::ownership_offer_closed(&RoomOwnershipOfferClosedAction {
            version: WireVersion::new(),
            offer_operation_id: RoomOperationId::from_bytes([12; 32]),
            account_signature: signature,
            ext: Default::default(),
        })
        .unwrap()
    }
    let unsigned = Ed25519Signature::from_bytes([0; 64]);
    let builds: [fn(Ed25519Signature) -> RoomScopedControlAction; 3] = [offered, accepted, closed];
    for build in builds {
        let draft = operation(&build(unsigned), 7, &unchanged);
        let (title, _) = SpaceTitleRecordSigned::of_operation(&draft).unwrap();
        assert_eq!(
            stranger.sign_space_title_record(&title).unwrap_err(),
            CryptoError::SigningIdentityMismatch
        );
        let signature = root.sign_space_title_record(&title).unwrap();
        verify_space_title_record(&operation(&build(signature), 7, &unchanged)).unwrap();
        // Another place on the chain, an unsigned record, a stranger's root.
        assert_eq!(
            verify_space_title_record(&operation(&build(signature), 8, &unchanged)).unwrap_err(),
            CryptoError::InvalidSignature
        );
        assert!(verify_space_title_record(&draft).is_err());
        let mut foreign = title;
        foreign.author_account_id = stranger.account_id();
        foreign.body_digest[0] ^= 1;
        let forged = stranger.sign_space_title_record(&foreign).unwrap();
        assert!(verify_space_title_record(&operation(&build(forged), 7, &unchanged)).is_err());
    }
    // A forked offer: changed authority, parents or time keeps no signature.
    let draft = operation(&offered(unsigned), 7, &unchanged);
    let (title, _) = SpaceTitleRecordSigned::of_operation(&draft).unwrap();
    let signature = root.sign_space_title_record(&title).unwrap();
    let signed_offer = operation(&offered(signature), 7, &unchanged);
    verify_space_title_record(&signed_offer).unwrap();
    for mutate in [
        &(|operation: &mut SignedRoomScopedOperation| {
            let grant = &mut operation.unsigned.id_body.authority.authorizing_grant;
            grant.kind = hub_core::room_scoped_operation::RoomScopedGrantKind::PUBLIC_OPERATION;
            grant.operation_id = Some(RoomOperationId::from_bytes([31; 32]));
        }) as &dyn Fn(&mut SignedRoomScopedOperation),
        &|operation: &mut SignedRoomScopedOperation| {
            operation.unsigned.id_body.causal_parents =
                BoundedVec::new(vec![RoomOperationId::from_bytes([40; 32])]).unwrap();
        },
        &|operation: &mut SignedRoomScopedOperation| {
            operation.unsigned.id_body.created_at_ms += 1;
        },
    ] {
        let mut forked = signed_offer.clone();
        mutate(&mut forked);
        forked.unsigned.operation_id =
            derive_room_scoped_operation_id(&forked.unsigned.id_body).unwrap();
        assert_eq!(
            verify_space_title_record(&forked).unwrap_err(),
            CryptoError::InvalidSignature
        );
    }
    // Another heir under the offer's signature.
    let rebound = RoomOwnershipOfferedAction {
        new_owner_account_id: AccountId::from_bytes([20; 32]),
        ..offer(signature)
    };
    assert_eq!(
        verify_space_title_record(&operation(
            &RoomScopedControlAction::ownership_offered(&rebound).unwrap(),
            7,
            &unchanged,
        ))
        .unwrap_err(),
        CryptoError::InvalidSignature
    );
    // A record that is no title record.
    assert_eq!(
        verify_space_title_record(&template).unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

/// ADR 0063 OWN-1: a signature replayed from one title record onto another
/// operation, even one with the same action, never verifies.
#[test]
fn a_replayed_title_record_signature_never_verifies() {
    use hub_core::{
        room_scoped_control::{RoomOwnershipOfferedAction, SpaceTitleRecordSigned},
        wire::{Ed25519Signature, WireVersion},
    };
    use hub_crypto::{AccountMnemonic, governance::verify_space_title_record};

    struct Filled(u8);
    impl EntropySource for Filled {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            Ok(())
        }
    }
    let root = AccountMnemonic::generate(&mut Filled(9))
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let (_, template) = signed("admin_appoint");
    let operation = |signature: Ed25519Signature, seq: u64, created_at_ms: u64| {
        let mut operation = template.clone();
        let body = &mut operation.unsigned.id_body;
        let action = RoomScopedControlAction::ownership_offered(&RoomOwnershipOfferedAction {
            version: WireVersion::new(),
            new_owner_account_id: AccountId::from_bytes([8; 32]),
            new_owner_membership_operation_id: RoomOperationId::from_bytes([11; 32]),
            account_signature: signature,
            ext: Default::default(),
        })
        .unwrap();
        body.author_account_id = root.account_id();
        body.author_seq = seq;
        body.previous_operation_id = Some(RoomOperationId::from_bytes([30; 32]));
        body.created_at_ms = created_at_ms;
        body.operation_body = BoundedBytes::new(governance_body(&action)).unwrap();
        operation.unsigned.operation_id =
            derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
        operation
    };
    let unsigned = Ed25519Signature::from_bytes([0; 64]);
    let draft = operation(unsigned, 7, 1_000);
    let (title, _) = SpaceTitleRecordSigned::of_operation(&draft).unwrap();
    let signature = root.sign_space_title_record(&title).unwrap();
    verify_space_title_record(&operation(signature, 7, 1_000)).unwrap();
    for replayed in [
        operation(signature, 8, 1_000),
        operation(signature, 7, 1_001),
    ] {
        assert_eq!(
            verify_space_title_record(&replayed).unwrap_err(),
            CryptoError::InvalidSignature
        );
    }
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_room_scoped_control_signature_vectors() {
    for name in [
        "ban",
        "revoke",
        "leave",
        "unban",
        "access_member",
        "access_role",
        "access_everyone",
        "access_revoke",
        "invite",
        "invite_accept",
        "invite_cancel",
        "role_define",
        "role_update",
        "role_delete",
        "role_assign",
        "role_unassign",
        "admin_appoint",
        "admin_remove",
    ] {
        let (_, signed) = signed(name);
        println!(
            "{name}.transcript={}",
            hex(&signature_preimage(
                SignatureDomain::RoomScopedOperation,
                &encode_canonical_body(&signed.unsigned).unwrap()
            )
            .unwrap())
        );
        println!(
            "{name}.signature={}",
            hex(signed.device_signature.as_bytes())
        );
    }
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_invite_request_vectors() {
    let invite_operation_id =
        RoomOperationId::from_bytes(vector("invite.operation_id").try_into().unwrap());
    let mut unsigned: hub_core::room_target_join::RoomTargetJoinRequestUnsigned =
        decode_canonical_body(&vector("invite_request.unsigned")).unwrap();
    unsigned.invite_operation_id = invite_operation_id;
    let device = (0u8..=32)
        .find_map(|seed| {
            let candidate = DeviceKeyBundle::generate(
                unsigned.requester_device_generation,
                &mut FixedEntropySeed(seed),
            )
            .unwrap();
            (candidate.device_id() == unsigned.requester_device_id).then_some(candidate)
        })
        .expect("the request's device key");
    let signed = device
        .sign_room_target_join_request(unsigned.clone())
        .unwrap();
    let unsigned_bytes = encode_canonical_body(&unsigned).unwrap();
    println!("invite_request.unsigned={}", hex(&unsigned_bytes));
    println!(
        "invite_request.digest={}",
        hex(
            hub_core::room_target_join::derive_room_target_join_request_digest(&unsigned)
                .unwrap()
                .as_bytes()
        )
    );
    println!(
        "invite_request.transcript={}",
        hex(&signature_preimage(SignatureDomain::RoomTargetJoinRequest, &unsigned_bytes).unwrap())
    );
    println!(
        "invite_request.signature={}",
        hex(signed.device_signature.as_bytes())
    );
    println!(
        "invite_request.signed={}",
        hex(&encode_canonical_body(&signed).unwrap())
    );
}

/// Regenerates the `invite_accept.*` lines for the shared vectors file after
/// `RoomTargetInviteAcceptanceAction` moved from a request digest to the
/// complete inline signed join request. Every input below except the
/// invite's id and the inline request, both read from their own vectors, is
/// hard-coded from the retired `invite_accept.unsigned` and
/// `invite_accept.payload` vectors (same actor, device, manifest,
/// generation, grant and `created_at_ms` as before) rather than read from
/// those lines, since this generator must still work once they are
/// overwritten with this test's own output. Since plan slice S46m the
/// operation body is a governance record with the empty header.
#[test]
#[ignore = "vector generator: run with --ignored --exact --nocapture and paste its output over the invite_accept.* lines"]
fn generate_invite_accept_vectors() {
    let invite_operation_id =
        RoomOperationId::from_bytes(vector("invite.operation_id").try_into().unwrap());
    let target_account_id = AccountId::from_bytes([8; 32]);
    let request: hub_core::room_target_join::SignedRoomTargetJoinRequest =
        decode_canonical_body(&vector("invite_request.signed")).unwrap();

    let accepted = hub_core::room_scoped_control::RoomTargetInviteAcceptanceAction {
        version: hub_core::wire::WireVersion::new(),
        invite_operation_id,
        target_account_id,
        request,
        ext: Default::default(),
    };
    let action = RoomScopedControlAction::target_invite_accepted(&accepted).unwrap();
    let payload_hex = hex(&encode_canonical_body(&accepted).unwrap());
    let wrapper_hex = hex(&encode_canonical_body(&action).unwrap());

    let scope = hub_core::room_scope::RoomScopeIdBody {
        version: hub_core::wire::WireVersion::new(),
        kind: hub_core::room_scope::RoomScopeKind::SPACE_GOVERNANCE,
        room_id: hub_core::ids::RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    let space_scope = scope;
    let id_body = hub_core::room_scoped_operation::RoomScopedOperationIdBody {
        ext: Default::default(),
        version: hub_core::wire::WireVersion::new(),
        scope,
        author_account_id: AccountId::from_bytes([12; 32]),
        author_device_id: hub_core::ids::DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: hub_core::ids::ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: hub_core::bounded::BoundedVec::new(vec![invite_operation_id]).unwrap(),
        authority: hub_core::room_scoped_operation::RoomScopedOperationAuthority {
            space_scope,
            channel_scope: None,
            authorizing_grant: hub_core::room_scoped_operation::RoomScopedGrantReference {
                kind: hub_core::room_scoped_operation::RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes([14; 32])),
            },
        },
        created_at_ms: 1002,
        operation_kind: hub_core::room_operation::RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(governance_body(&action)).unwrap(),
    };
    let body_hex = hex(&encode_canonical_body(&id_body).unwrap());
    let operation_id = derive_room_scoped_operation_id(&id_body).unwrap();
    let unsigned = RoomScopedOperationUnsigned {
        version: hub_core::wire::WireVersion::new(),
        operation_id,
        id_body,
    };
    let unsigned_bytes = encode_canonical_body(&unsigned).unwrap();
    let unsigned_hex = hex(&unsigned_bytes);
    let transcript_hex =
        hex(&signature_preimage(SignatureDomain::RoomScopedOperation, &unsigned_bytes).unwrap());
    let device = DeviceKeyBundle::generate(1, &mut FixedEntropy).unwrap();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    let signature_hex = hex(signed.device_signature.as_bytes());

    println!("invite_accept.payload={payload_hex}");
    println!("invite_accept.wrapper={wrapper_hex}");
    println!("invite_accept.body={body_hex}");
    println!(
        "invite_accept.operation_id={}",
        hex(operation_id.as_bytes())
    );
    println!("invite_accept.unsigned={unsigned_hex}");
    println!("invite_accept.transcript={transcript_hex}");
    println!("invite_accept.signature={signature_hex}");
}

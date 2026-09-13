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
    for name in ["ban", "revoke", "unban", "cutoff"] {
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

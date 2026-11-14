#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::wire::Ed25519Signature;
use hub_core::{
    codec::decode_canonical_body,
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomOperationId},
    room_scoped_operation::{
        RoomScopedGrantKind, RoomScopedGrantReference, RoomScopedOperationIdBody,
        RoomScopedOperationUnsigned, SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_room_scoped_operation_signature,
};

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../../testdata/wire-v1/room-scoped-operation-vectors.txt")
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

struct FixedEntropy(u8);
impl EntropySource for FixedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

fn fixture() -> (DeviceKeyBundle, RoomScopedOperationUnsigned) {
    (
        DeviceKeyBundle::generate(1, &mut FixedEntropy(5)).unwrap(),
        decode_canonical_body(&vector("unsigned")).unwrap(),
    )
}

fn group_fixture() -> (DeviceKeyBundle, RoomScopedOperationUnsigned) {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        room::RoomName,
        room_operation::RoomOperationKind,
        room_permissions::RoomPermissions,
        room_scoped_control::*,
        room_scoped_governance::{GovernanceHeader, GovernanceRecord},
        wire::WireVersion,
    };
    let (device, mut unsigned) = fixture();
    let body = &mut unsigned.id_body;
    let genesis = RoomScopedGenesisIdBody {
        version: WireVersion::new(),
        space_kind: SpaceKind::GROUP,
        group_channels: Some(GroupChannelSeeds {
            text_nonce: [201; 32],
            voice_nonce: [202; 32],
        }),
        creator_account_id: body.author_account_id,
        creator_device_id: device.device_id(),
        creator_device_generation: device.generation(),
        nonce: [9; 32],
    };
    body.scope.room_id = derive_room_scoped_room_id(&genesis).unwrap();
    body.author_device_id = device.device_id();
    body.author_device_generation = device.generation();
    body.author_seq = 1;
    body.previous_operation_id = None;
    body.causal_parents = BoundedVec::new(vec![]).unwrap();
    body.authority.space_scope = body.scope;
    body.authority.channel_scope = None;
    body.authority.authorizing_grant = RoomScopedGrantReference {
        kind: RoomScopedGrantKind::PUBLIC_GENESIS,
        operation_id: None,
    };
    body.operation_kind = RoomOperationKind::GOVERNANCE;
    let action = RoomScopedControlAction::space_created(&RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis,
        name: RoomName::new("Circle".into()).unwrap(),
        default_member_permissions: RoomPermissions::GROUP_MEMBER_DEFAULT,
        ext: Default::default(),
    })
    .unwrap();
    body.operation_body = BoundedBytes::new(
        encode_canonical_body(&GovernanceRecord {
            header: GovernanceHeader {
                writes: BoundedVec::new(vec![]).unwrap(),
                reads: BoundedVec::new(vec![]).unwrap(),
                authority: BoundedVec::new(vec![]).unwrap(),
                ext: Default::default(),
            },
            action,
        })
        .unwrap(),
    )
    .unwrap();
    unsigned.operation_id = derive_room_scoped_operation_id(body).unwrap();
    (device, unsigned)
}

#[test]
fn group_genesis_signature_binds_kind_slots_and_current_domain() {
    use hub_core::{
        bounded::BoundedBytes, room_scoped_control::*, room_scoped_governance::GovernanceRecord,
    };
    let (device, unsigned) = group_fixture();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    validate_space_created_context(&signed).unwrap();
    verify_room_scoped_operation_signature(device.signing_key().public_key(), &signed).unwrap();
    for mutation in 0..3 {
        let mut changed = signed.clone();
        let mut record: GovernanceRecord =
            decode_canonical_body(changed.unsigned.id_body.operation_body.as_slice()).unwrap();
        let DecodedRoomScopedControlAction::SpaceCreated(mut creation) =
            record.action.decode().unwrap()
        else {
            panic!("genesis")
        };
        match mutation {
            0 => {
                creation.genesis.space_kind = SpaceKind::SPACE;
                creation.genesis.group_channels = None;
            }
            1 => creation.genesis.group_channels.as_mut().unwrap().text_nonce = [203; 32],
            _ => {
                creation
                    .genesis
                    .group_channels
                    .as_mut()
                    .unwrap()
                    .voice_nonce = [203; 32]
            }
        }
        record.action = RoomScopedControlAction::space_created(&creation).unwrap();
        changed.unsigned.id_body.operation_body =
            BoundedBytes::new(encode_canonical_body(&record).unwrap()).unwrap();
        changed.unsigned.operation_id =
            derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
        assert!(
            verify_room_scoped_operation_signature(device.signing_key().public_key(), &changed)
                .is_err()
        );
        assert!(validate_space_created_context(&changed).is_err());
    }
    let group_vector = |name: &str| -> Vec<u8> {
        let value = include_str!("../../../testdata/wire-v1/group-genesis-vectors.txt")
            .lines()
            .find_map(|line| {
                line.strip_prefix(name)
                    .and_then(|tail| tail.strip_prefix('='))
            })
            .unwrap();
        (0..value.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
            .collect()
    };
    assert_eq!(
        encode_canonical_body(&signed.unsigned).unwrap(),
        group_vector("unsigned")
    );
    assert_eq!(
        signed.device_signature.as_bytes().as_slice(),
        group_vector("signature")
    );
    assert_eq!(
        signature_preimage(
            SignatureDomain::RoomScopedOperation,
            &encode_canonical_body(&signed.unsigned).unwrap()
        )
        .unwrap(),
        group_vector("transcript")
    );
    let mut wrong_domain = signed;
    wrong_domain.device_signature =
        Ed25519Signature::from_bytes(group_vector("wrong_domain_signature").try_into().unwrap());
    assert!(
        verify_room_scoped_operation_signature(device.signing_key().public_key(), &wrong_domain)
            .is_err()
    );
}

#[test]
fn scoped_signature_matches_independent_ed25519_and_transcript_vectors() {
    // Canonical bytes were assembled separately; Node/OpenSSL signed the fixed test seed.
    let (device, unsigned) = fixture();
    assert_eq!(
        device.signing_key().public_key().as_bytes().as_slice(),
        vector("public_key")
    );
    assert_eq!(
        signature_preimage(
            SignatureDomain::RoomScopedOperation,
            &encode_canonical_body(&unsigned).unwrap()
        )
        .unwrap(),
        vector("transcript")
    );
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    assert_eq!(
        signed.device_signature.as_bytes().as_slice(),
        vector("signature")
    );
    verify_room_scoped_operation_signature(device.signing_key().public_key(), &signed).unwrap();
    let encoded = encode_canonical_body(&signed).unwrap();
    assert_eq!(
        decode_canonical_body::<SignedRoomScopedOperation>(&encoded).unwrap(),
        signed
    );
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_room_scoped_signing_vectors() {
    let (device, unsigned) = fixture();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    println!(
        "public_key={}",
        hex(device.signing_key().public_key().as_bytes())
    );
    println!(
        "transcript={}",
        hex(&signature_preimage(
            SignatureDomain::RoomScopedOperation,
            &encode_canonical_body(&signed.unsigned).unwrap()
        )
        .unwrap())
    );
    println!("signature={}", hex(signed.device_signature.as_bytes()));
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_group_genesis_vectors() {
    use ed25519_dalek::Signer;
    use hub_core::{frame::WIRE_VERSION, message::MessageType};

    let (device, unsigned) = group_fixture();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let unsigned_bytes = encode_canonical_body(&signed.unsigned).unwrap();
    println!("unsigned={}", hex(&unsigned_bytes));
    println!(
        "transcript={}",
        hex(&signature_preimage(SignatureDomain::RoomScopedOperation, &unsigned_bytes).unwrap())
    );
    println!("signature={}", hex(signed.device_signature.as_bytes()));

    // The retired `hub.room-operation-signature.v1` transcript over the same
    // body: the signature must not verify under the scoped domain.
    let wrong_domain = b"hub.room-operation-signature.v1";
    let mut wrong_transcript = b"HUBSIG\0\0".to_vec();
    wrong_transcript.extend(u16::try_from(wrong_domain.len()).unwrap().to_be_bytes());
    wrong_transcript.extend(wrong_domain);
    wrong_transcript.extend(WIRE_VERSION.to_be_bytes());
    wrong_transcript.extend(MessageType::Room.code().to_be_bytes());
    wrong_transcript.extend(u32::try_from(unsigned_bytes.len()).unwrap().to_be_bytes());
    wrong_transcript.extend(&unsigned_bytes);
    let wrong_key = ed25519_dalek::SigningKey::from_bytes(&[5; 32]);
    assert_eq!(
        wrong_key.verifying_key().to_bytes(),
        *device.signing_key().public_key().as_bytes()
    );
    println!(
        "wrong_domain_signature={}",
        hex(&wrong_key.sign(&wrong_transcript).to_bytes())
    );
}

#[test]
fn scoped_signature_rejects_another_devices_key() {
    let (device, unsigned) = fixture();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    let other = DeviceKeyBundle::generate(1, &mut FixedEntropy(6)).unwrap();
    assert_eq!(
        verify_room_scoped_operation_signature(other.signing_key().public_key(), &signed)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn scoped_signature_binds_scope_account_manifest_and_grant() {
    let (device, unsigned) = fixture();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    let changes: [fn(&mut RoomScopedOperationIdBody); 4] = [
        |body| body.author_account_id = AccountId::from_bytes([8; 32]),
        |body| body.author_manifest_id = ManifestId::from_bytes([8; 32]),
        |body| {
            body.authority.authorizing_grant = RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes([8; 32])),
            }
        },
        |body| {
            body.scope.room_id = RoomId::from_bytes([8; 32]);
            body.authority.space_scope.room_id = body.scope.room_id;
        },
    ];
    for change in changes {
        let mut changed = signed.clone();
        change(&mut changed.unsigned.id_body);
        // A valid replacement identifier must not hide a changed signed context.
        changed.unsigned.operation_id =
            derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
        assert_eq!(
            verify_room_scoped_operation_signature(device.signing_key().public_key(), &changed)
                .unwrap_err(),
            CryptoError::InvalidSignature
        );
    }
}

#[test]
fn scoped_signer_rejects_wrong_device_or_generation() {
    let (device, unsigned) = fixture();
    for generation_mismatch in [false, true] {
        let mut changed = unsigned.clone();
        if generation_mismatch {
            changed.id_body.author_device_generation = 2;
        } else {
            changed.id_body.author_device_id = DeviceId::from_bytes([8; 32]);
        }
        changed.operation_id = derive_room_scoped_operation_id(&changed.id_body).unwrap();
        assert_eq!(
            device.sign_room_scoped_operation(changed).unwrap_err(),
            CryptoError::SigningIdentityMismatch
        );
    }
}

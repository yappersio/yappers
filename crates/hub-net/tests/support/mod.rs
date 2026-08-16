#![allow(dead_code)]

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, RootGovernanceEnvelope, ScopeIdBody,
        SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
    },
    ids::{IrohEndpointId, MailboxInboxId, RoomAuthorityTransferId, RoomId, RoomOperationId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, TransportBinding,
        TransportBindingUnsigned, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthorityPage, ManifestAuthoritySubject, paginate_manifest_authority_pages,
    },
    room::{RoomGenesis, RoomGenesisIntent, RoomLimitProfile, RoomVisibility, derive_room_id},
    room_join::{RoomBootstrapMembership, RoomMembershipWitness},
    room_session::{
        RoomSessionAuthorityHeads, RoomSessionAuthoritySubject, RoomSessionHello,
        RoomSessionProtocol, derive_room_session_authority_subject_id,
    },
    room_sibling_session::{
        ROOM_SIBLING_PROTOCOL_DISCRIMINATOR, RoomSiblingAuthorityHeads,
        RoomSiblingAuthorityReference, RoomSiblingAuthoritySubject, RoomSiblingHello,
        RoomSiblingRole, derive_room_sibling_authority_subject_id,
    },
    room_sync::{
        RoomAuthorityTransferAuthor, RoomAuthorityTransferPlan, plan_room_authority_transfer,
    },
    wire::{
        DeviceOperationKind, DocumentKind, RoomSessionNonce, RoomSiblingRecoveryNonce,
        RoomSiblingSessionNonce, WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SECOND_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct MarkerEntropy(u8);

impl EntropySource for MarkerEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.checked_add(1).ok_or(EntropyError::Unavailable)?;
        Ok(())
    }
}

pub fn manifest_authority(marker: u8) -> hub_core::manifest_authority::ManifestAuthorityCarrier {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device = DeviceKeyBundle::generate(1, &mut MarkerEntropy(marker)).unwrap();
    let proof = single_device_manifest_proof(
        &root,
        &device,
        IrohEndpointId::from_bytes([marker.wrapping_add(1); 32]),
    );
    let commitment =
        hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proof.manifest,
            proof.governance_operations.as_slice(),
        )
        .unwrap();
    let binding = device
        .sign_manifest_authority_binding(
            hub_core::manifest_authority::ManifestAuthorityBindingUnsigned {
                version: WireVersion::new(),
                subject: hub_core::manifest_authority::ManifestAuthoritySubject::Packet(
                    hub_core::ids::PacketId::from_bytes([marker.wrapping_add(2); 32]),
                ),
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                commitment,
            },
        )
        .unwrap();
    hub_core::manifest_authority::ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding,
        inline_manifest_proof: Some(
            ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
        ),
    }
}

pub fn single_device_identity(
    marker: u8,
    endpoint_id: IrohEndpointId,
) -> (Arc<DeviceKeyBundle>, ManifestGovernanceProof) {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(marker)).unwrap());
    let proof = single_device_manifest_proof(&root, &device, endpoint_id);
    (device, proof)
}

pub fn room_authority_transfer_plan(
    room_id: RoomId,
    marker: u8,
    operation_count: usize,
) -> RoomAuthorityTransferPlan {
    let root = AccountMnemonic::import(SECOND_MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device = DeviceKeyBundle::generate(1, &mut MarkerEntropy(marker)).unwrap();
    let mailbox = MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]);
    let transport_binding = binding(
        &root,
        &device,
        IrohEndpointId::from_bytes([marker.wrapping_add(2); 32]),
    );
    let mut previous = None;
    let mut operations = Vec::with_capacity(operation_count);
    for logical_height in 0..operation_count {
        let operation = root
            .authorize_device(
                &device,
                transport_binding.clone(),
                mailbox,
                GovernanceRefs::new(previous.into_iter().collect()).unwrap(),
                logical_height as u64,
            )
            .unwrap();
        previous = Some(operation.unsigned.governance_op_id);
        operations.push(operation);
    }
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation: 1,
        governance_heads: GovernanceRefs::new(vec![previous.unwrap()]).unwrap(),
        active_devices: ActiveDevices::new(vec![entry(&device, transport_binding)]).unwrap(),
        mailbox_inbox_id: mailbox,
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    };
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let author = RoomAuthorityTransferAuthor {
        version: WireVersion::new(),
        room_id,
        transfer_id: RoomAuthorityTransferId::from_bytes([marker; 16]),
        author_index: 0,
        author_account_id: root.account_id(),
        manifest_commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &manifest,
            &operations,
        )
        .unwrap(),
        forward_operation_id: None,
    };
    plan_room_authority_transfer(&[author], &[operations]).unwrap()
}

pub fn session_fixture(
    protocol: RoomSessionProtocol,
    endpoint_a: IrohEndpointId,
    endpoint_b: IrohEndpointId,
    heads_a: Vec<[u8; 32]>,
    heads_b: Vec<[u8; 32]>,
) -> (
    Arc<DeviceKeyBundle>,
    Arc<DeviceKeyBundle>,
    RoomSessionHello,
    RoomSessionHello,
) {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device_a = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(10)).unwrap());
    let device_b = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(20)).unwrap());
    let proof = manifest_proof(&root, &device_a, &device_b, endpoint_a, endpoint_b);
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let hello =
        |device: &DeviceKeyBundle, endpoint_id: IrohEndpointId, nonce: u8, heads: Vec<[u8; 32]>| {
            session_hello(SessionHelloFixtureInput {
                protocol,
                room_id: RoomId::from_bytes([90; 32]),
                device,
                endpoint_id,
                proof: &proof,
                nonce,
                now,
                heads,
                bootstrap_membership: None,
            })
        };
    let hello_a = hello(&device_a, endpoint_a, 50, heads_a);
    let hello_b = hello(&device_b, endpoint_b, 51, heads_b);
    (device_a, device_b, hello_a, hello_b)
}

pub fn bootstrap_session_fixture(
    endpoint_member: IrohEndpointId,
    endpoint_provider: IrohEndpointId,
) -> (
    Arc<DeviceKeyBundle>,
    Arc<DeviceKeyBundle>,
    RoomSessionHello,
    RoomSessionHello,
    RoomGenesis,
) {
    let member_root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let provider_root = AccountMnemonic::import(SECOND_MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let member_device = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(40)).unwrap());
    let provider_device = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(50)).unwrap());
    let member_proof = single_device_manifest_proof(&member_root, &member_device, endpoint_member);
    let provider_proof =
        single_device_manifest_proof(&provider_root, &provider_device, endpoint_provider);
    let genesis = signed_room_genesis(
        &provider_root,
        &provider_device,
        provider_proof.manifest.manifest_id,
    );
    let membership = RoomBootstrapMembership {
        version: WireVersion::new(),
        room_id: derive_room_id(&genesis).unwrap(),
        member_account_id: member_root.account_id(),
        membership_witness: RoomMembershipWitness::admin_grant(RoomOperationId::from_bytes(
            [91; 32],
        )),
        provider_account_id: provider_root.account_id(),
        bootstrap_nonce: [92; 32],
    };
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let hello = |device: &DeviceKeyBundle,
                 endpoint_id: IrohEndpointId,
                 proof: &ManifestGovernanceProof,
                 nonce: u8,
                 heads: Vec<[u8; 32]>| {
        session_hello(SessionHelloFixtureInput {
            protocol: RoomSessionProtocol::BOOTSTRAP,
            room_id: membership.room_id,
            device,
            endpoint_id,
            proof,
            nonce,
            now,
            heads,
            bootstrap_membership: Some(membership.clone()),
        })
    };
    let member_hello = hello(&member_device, endpoint_member, &member_proof, 60, vec![]);
    let provider_hello = hello(
        &provider_device,
        endpoint_provider,
        &provider_proof,
        61,
        vec![[93; 32]],
    );
    (
        member_device,
        provider_device,
        member_hello,
        provider_hello,
        genesis,
    )
}

pub fn sibling_session_fixture(
    endpoint_receiver: IrohEndpointId,
    endpoint_provider: IrohEndpointId,
    recovery_nonce: u8,
    receiver_session_nonce: u8,
    provider_session_nonce: u8,
) -> (
    Arc<DeviceKeyBundle>,
    Arc<DeviceKeyBundle>,
    RoomSiblingHello,
    RoomSiblingHello,
) {
    let (receiver, provider, receiver_hello, provider_hello, _) =
        sibling_session_fixture_for_mnemonic(
            MNEMONIC,
            endpoint_receiver,
            endpoint_provider,
            recovery_nonce,
            receiver_session_nonce,
            provider_session_nonce,
        );
    (receiver, provider, receiver_hello, provider_hello)
}

pub fn sibling_transfer_fixture(
    endpoint_receiver: IrohEndpointId,
    endpoint_provider: IrohEndpointId,
    recovery_nonce: u8,
    receiver_session_nonce: u8,
    provider_session_nonce: u8,
) -> (
    Arc<DeviceKeyBundle>,
    Arc<DeviceKeyBundle>,
    RoomSiblingHello,
    RoomSiblingHello,
    RoomGenesis,
) {
    sibling_session_fixture_for_mnemonic(
        MNEMONIC,
        endpoint_receiver,
        endpoint_provider,
        recovery_nonce,
        receiver_session_nonce,
        provider_session_nonce,
    )
}

pub fn foreign_sibling_session_fixture(
    endpoint_receiver: IrohEndpointId,
    endpoint_provider: IrohEndpointId,
    recovery_nonce: u8,
    receiver_session_nonce: u8,
    provider_session_nonce: u8,
) -> (
    Arc<DeviceKeyBundle>,
    Arc<DeviceKeyBundle>,
    RoomSiblingHello,
    RoomSiblingHello,
) {
    let (receiver, provider, receiver_hello, provider_hello, _) =
        sibling_session_fixture_for_mnemonic(
            SECOND_MNEMONIC,
            endpoint_receiver,
            endpoint_provider,
            recovery_nonce,
            receiver_session_nonce,
            provider_session_nonce,
        );
    (receiver, provider, receiver_hello, provider_hello)
}

fn sibling_session_fixture_for_mnemonic(
    mnemonic: &str,
    endpoint_receiver: IrohEndpointId,
    endpoint_provider: IrohEndpointId,
    recovery_nonce: u8,
    receiver_session_nonce: u8,
    provider_session_nonce: u8,
) -> (
    Arc<DeviceKeyBundle>,
    Arc<DeviceKeyBundle>,
    RoomSiblingHello,
    RoomSiblingHello,
    RoomGenesis,
) {
    let root = AccountMnemonic::import(mnemonic)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let receiver = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(10)).unwrap());
    let provider = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(20)).unwrap());
    let proof = manifest_proof(
        &root,
        &receiver,
        &provider,
        endpoint_receiver,
        endpoint_provider,
    );
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let genesis = signed_room_genesis(&root, &provider, proof.manifest.manifest_id);
    let room_id = derive_room_id(&genesis).unwrap();
    let authority_reference =
        RoomSiblingAuthorityReference::created(genesis.source_operation.unsigned.operation_id);
    let receiver_hello = sibling_hello(
        RoomSiblingRole::RECEIVER,
        &receiver,
        &provider,
        endpoint_receiver,
        endpoint_provider,
        &proof,
        authority_reference.clone(),
        recovery_nonce,
        receiver_session_nonce,
        now,
        Vec::new(),
        room_id,
    );
    let provider_hello = sibling_hello(
        RoomSiblingRole::PROVIDER,
        &provider,
        &receiver,
        endpoint_provider,
        endpoint_receiver,
        &proof,
        authority_reference,
        recovery_nonce,
        provider_session_nonce,
        now,
        vec![[93; 32]],
        room_id,
    );
    (receiver, provider, receiver_hello, provider_hello, genesis)
}

#[allow(clippy::too_many_arguments)]
fn sibling_hello(
    role: RoomSiblingRole,
    device: &DeviceKeyBundle,
    expected_peer: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
    expected_peer_endpoint_id: IrohEndpointId,
    proof: &ManifestGovernanceProof,
    authority_reference: RoomSiblingAuthorityReference,
    recovery_nonce: u8,
    session_nonce: u8,
    now: u64,
    room_core_heads: Vec<[u8; 32]>,
    room_id: RoomId,
) -> RoomSiblingHello {
    let entry = proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device.device_id())
        .unwrap();
    let subject = RoomSiblingAuthoritySubject {
        version: WireVersion::new(),
        protocol_discriminator: ROOM_SIBLING_PROTOCOL_DISCRIMINATOR,
        role,
        room_id,
        authority_reference,
        recovery_nonce: RoomSiblingRecoveryNonce::from_bytes([recovery_nonce; 32]),
        account_id: proof.manifest.id_body.account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        manifest_id: proof.manifest.manifest_id,
        device_signing_public_key: entry.signing_public_key,
        endpoint_id,
        transport_binding: entry.transport_binding.clone(),
        expected_peer_device_id: expected_peer.device_id(),
        expected_peer_device_generation: expected_peer.generation(),
        expected_peer_endpoint_id,
        session_nonce: RoomSiblingSessionNonce::from_bytes([session_nonce; 32]),
        issued_at_ms: now,
        expires_at_ms: now + 30_000,
        room_core_heads: RoomSiblingAuthorityHeads::new(room_core_heads).unwrap(),
    };
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &proof.manifest,
        proof.governance_operations.as_slice(),
    )
    .unwrap();
    let binding = device
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::RoomSiblingSession(
                derive_room_sibling_authority_subject_id(&subject).unwrap(),
            ),
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            commitment,
        })
        .unwrap();
    RoomSiblingHello {
        version: WireVersion::new(),
        protocol_discriminator: subject.protocol_discriminator,
        role: subject.role,
        room_id: subject.room_id,
        authority_reference: subject.authority_reference,
        recovery_nonce: subject.recovery_nonce,
        account_id: subject.account_id,
        device_id: subject.device_id,
        device_generation: subject.device_generation,
        manifest_id: subject.manifest_id,
        device_signing_public_key: subject.device_signing_public_key,
        endpoint_id: subject.endpoint_id,
        transport_binding: subject.transport_binding,
        expected_peer_device_id: subject.expected_peer_device_id,
        expected_peer_device_generation: subject.expected_peer_device_generation,
        expected_peer_endpoint_id: subject.expected_peer_endpoint_id,
        session_nonce: subject.session_nonce,
        issued_at_ms: subject.issued_at_ms,
        expires_at_ms: subject.expires_at_ms,
        room_core_heads: subject.room_core_heads,
        manifest_authority: ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
            ),
        },
    }
}

pub fn rebind_sibling_authority(hello: &mut RoomSiblingHello, device: &DeviceKeyBundle) {
    let subject_id = derive_room_sibling_authority_subject_id(&hello.authority_subject()).unwrap();
    let commitment = hello.manifest_authority.binding.unsigned.commitment.clone();
    hello.manifest_authority.binding = device
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::RoomSiblingSession(subject_id),
            signer_device_id: hello.device_id,
            signer_device_generation: hello.device_generation,
            commitment,
        })
        .unwrap();
}

pub fn page_sibling_authority(hello: &mut RoomSiblingHello) -> Vec<ManifestAuthorityPage> {
    let proof = decode_canonical_body::<ManifestGovernanceProof>(
        hello
            .manifest_authority
            .inline_manifest_proof
            .as_ref()
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    hello.manifest_authority.inline_manifest_proof = None;
    paginate_manifest_authority_pages(
        &hello.manifest_authority,
        proof.governance_operations.as_slice(),
    )
    .unwrap()
}

struct SessionHelloFixtureInput<'a> {
    protocol: RoomSessionProtocol,
    room_id: RoomId,
    device: &'a DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
    proof: &'a ManifestGovernanceProof,
    nonce: u8,
    now: u64,
    heads: Vec<[u8; 32]>,
    bootstrap_membership: Option<RoomBootstrapMembership>,
}

fn session_hello(input: SessionHelloFixtureInput<'_>) -> RoomSessionHello {
    let SessionHelloFixtureInput {
        protocol,
        room_id,
        device,
        endpoint_id,
        proof,
        nonce,
        now,
        heads,
        bootstrap_membership,
    } = input;
    let entry = proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device.device_id())
        .unwrap();
    let subject = RoomSessionAuthoritySubject {
        version: WireVersion::new(),
        protocol,
        room_id,
        terminal_session_scope: None,
        account_id: proof.manifest.id_body.account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        endpoint_id,
        manifest_id: proof.manifest.manifest_id,
        device_signing_public_key: entry.signing_public_key,
        baseline_transport_binding: entry.transport_binding.clone(),
        nonce: RoomSessionNonce::from_bytes([nonce; 32]),
        issued_at_ms: now,
        expires_at_ms: now + 30_000,
        room_core_heads: RoomSessionAuthorityHeads::new(heads).unwrap(),
        room_sync_inventory_cursor: None,
        room_sync_inventory_scope: None,
        bootstrap_membership,
    };
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &proof.manifest,
        proof.governance_operations.as_slice(),
    )
    .unwrap();
    let binding = device
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::RoomSession(
                derive_room_session_authority_subject_id(&subject).unwrap(),
            ),
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            commitment,
        })
        .unwrap();
    RoomSessionHello {
        version: WireVersion::new(),
        protocol: subject.protocol,
        room_id: subject.room_id,
        terminal_session_scope: subject.terminal_session_scope,
        account_id: subject.account_id,
        device_id: subject.device_id,
        device_generation: subject.device_generation,
        endpoint_id: subject.endpoint_id,
        manifest_id: subject.manifest_id,
        device_signing_public_key: subject.device_signing_public_key,
        baseline_transport_binding: subject.baseline_transport_binding,
        nonce: subject.nonce,
        issued_at_ms: subject.issued_at_ms,
        expires_at_ms: subject.expires_at_ms,
        room_core_heads: subject.room_core_heads,
        room_sync_inventory_cursor: subject.room_sync_inventory_cursor,
        room_sync_inventory_scope: subject.room_sync_inventory_scope,
        bootstrap_membership: subject.bootstrap_membership,
        manifest_authority: ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
            ),
        },
    }
}

pub fn page_session_authority(hello: &mut RoomSessionHello) -> Vec<ManifestAuthorityPage> {
    let proof = decode_canonical_body::<ManifestGovernanceProof>(
        hello
            .manifest_authority
            .inline_manifest_proof
            .as_ref()
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    hello.manifest_authority.inline_manifest_proof = None;
    paginate_manifest_authority_pages(
        &hello.manifest_authority,
        proof.governance_operations.as_slice(),
    )
    .unwrap()
}

pub fn rebind_session_authority(hello: &mut RoomSessionHello, device: &DeviceKeyBundle) {
    let subject_id = derive_room_session_authority_subject_id(&hello.authority_subject()).unwrap();
    let commitment = hello.manifest_authority.binding.unsigned.commitment.clone();
    hello.manifest_authority.binding = device
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::RoomSession(subject_id),
            signer_device_id: hello.device_id,
            signer_device_generation: hello.device_generation,
            commitment,
        })
        .unwrap();
}

fn signed_room_genesis(
    root: &RootSigningKey,
    creator: &DeviceKeyBundle,
    manifest_id: hub_core::ids::ManifestId,
) -> RoomGenesis {
    let scope_id = derive_scope_id(&ScopeIdBody::account(root.account_id())).unwrap();
    let document_id = derive_document_id(&DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    })
    .unwrap();
    let intent = RoomGenesisIntent {
        version: WireVersion::new(),
        nonce: [0x41; 32],
        visibility: RoomVisibility::UNLISTED,
        join_policy: hub_core::room::RoomJoinPolicy::APPROVAL_REQUIRED,
        name: BoundedString::new("Bootstrap room".to_owned()).unwrap(),
        limits: RoomLimitProfile {
            max_channels: 8,
            max_categories: 8,
            segment_max_operations: 128,
            segment_max_bytes: RoomLimitProfile::MIN_SEGMENT_BYTES,
        },
    };
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        scope_id,
        document_id,
        author_device_id: creator.device_id(),
        author_device_generation: creator.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::ROOM_GENESIS,
        schema_version: 1,
        payload: BoundedBytes::new(encode_canonical_body(&intent).unwrap()).unwrap(),
    };
    RoomGenesis {
        version: WireVersion::new(),
        source_operation: creator
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap(),
    }
}

fn manifest_proof(
    root: &RootSigningKey,
    device_a: &DeviceKeyBundle,
    device_b: &DeviceKeyBundle,
    endpoint_a: IrohEndpointId,
    endpoint_b: IrohEndpointId,
) -> ManifestGovernanceProof {
    let mailbox = MailboxInboxId::from_bytes([30; 32]);
    let binding_a = binding(root, device_a, endpoint_a);
    let binding_b = binding(root, device_b, endpoint_b);
    let authorize_a = root
        .authorize_device(
            device_a,
            binding_a.clone(),
            mailbox,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let authorize_b = root
        .authorize_device(
            device_b,
            binding_b.clone(),
            mailbox,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let mut devices = vec![entry(device_a, binding_a), entry(device_b, binding_b)];
    devices.sort_by_key(|device| device.device_id);
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation: 2,
        governance_heads: GovernanceRefs::new(vec![authorize_b.unsigned.governance_op_id]).unwrap(),
        active_devices: ActiveDevices::new(devices).unwrap(),
        mailbox_inbox_id: mailbox,
    };
    let mut operations: Vec<RootGovernanceEnvelope> = vec![authorize_a, authorize_b];
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        },
        governance_operations: GovernanceProofOperations::new(operations).unwrap(),
        checkpoint: None,
    }
}

fn single_device_manifest_proof(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
) -> ManifestGovernanceProof {
    let mailbox = MailboxInboxId::from_bytes([31; 32]);
    let transport_binding = binding(root, device, endpoint_id);
    let authorization = root
        .authorize_device(
            device,
            transport_binding.clone(),
            mailbox,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation: 1,
        governance_heads: GovernanceRefs::new(vec![authorization.unsigned.governance_op_id])
            .unwrap(),
        active_devices: ActiveDevices::new(vec![entry(device, transport_binding)]).unwrap(),
        mailbox_inbox_id: mailbox,
    };
    ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        },
        governance_operations: GovernanceProofOperations::new(vec![authorization]).unwrap(),
        checkpoint: None,
    }
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint_id,
            addressing_generation: 1,
            direct_addresses: hub_core::manifest::DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: hub_core::manifest::RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn entry(device: &DeviceKeyBundle, transport_binding: TransportBinding) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        transport_binding,
    }
}

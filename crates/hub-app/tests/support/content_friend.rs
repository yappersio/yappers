use std::sync::Arc;

use hub_app::{FriendRequestIngress, HubApp};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    friend::{
        FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendRequestBody, FriendRequestPayload,
    },
    hub_card::HubCardUnsigned,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    wire::{
        ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, RelationshipEventKind,
        WireVersion,
    },
};
use hub_crypto::{PacketMetadata, encrypt_packet};
use hub_net::FriendControlBody;

use super::{LocalAccount, PatternEntropy, SECOND_MNEMONIC, support};

#[allow(dead_code)]
pub async fn establish_accepted_peer(app: &Arc<HubApp>, local: &LocalAccount) -> AccountId {
    establish_accepted_peer_account(app, local)
        .await
        .root
        .account_id()
}

pub(super) async fn establish_accepted_peer_account(
    app: &Arc<HubApp>,
    local: &LocalAccount,
) -> LocalAccount {
    establish_accepted_peer_account_with(app, local, SECOND_MNEMONIC, 70, 41).await
}

pub(super) async fn establish_accepted_peer_account_with(
    app: &Arc<HubApp>,
    local: &LocalAccount,
    mnemonic: &str,
    device_marker: u8,
    request_marker: u8,
) -> LocalAccount {
    let peer = LocalAccount::new_with(mnemonic, device_marker);
    let live = support::live_authenticated_peer(peer.endpoint_secret.clone()).await;
    let request_id = FriendRequestId::from_bytes([request_marker; 16]);
    let local_proof = proof_bytes(local);

    FriendRequestIngress::with_clock(
        Arc::clone(app),
        Arc::clone(&local.device),
        local_proof.clone(),
        || 2_000,
    )
    .unwrap()
    .receive(
        live.peer(),
        FriendControlBody::Request(request_body(&peer, local, request_id, request_marker)),
    )
    .unwrap();
    app.friend_authoring()
        .accept(
            Arc::clone(&local.device),
            local_proof,
            &card(local),
            peer.root.account_id(),
            request_id,
            2_500,
            &mut PatternEntropy(97),
        )
        .unwrap();
    peer
}

fn request_body(
    sender: &LocalAccount,
    receiver: &LocalAccount,
    request_id: FriendRequestId,
    marker: u8,
) -> FriendRequestBody {
    let event_body = RelationshipContactRequested {
        version: WireVersion::new(),
        request_id,
        peer_account: receiver.root.account_id(),
        display_name: FriendDisplayName::new("Content peer".to_owned()).unwrap(),
        avatar_included: false,
    };
    let id_body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id: sender.root.account_id(),
        peer_account: receiver.root.account_id(),
        author_device_id: sender.device.device_id(),
        author_device_generation: sender.device.generation(),
        author_manifest_id: sender.manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
        created_at_ms: 1_000,
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&event_body).unwrap()).unwrap(),
    };
    let event = sender
        .device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let payload = FriendRequestPayload {
        version: WireVersion::new(),
        request_id,
        proof: RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(vec![event]).unwrap(),
        }),
        return_hub_card: card(sender),
        display_name: FriendDisplayName::new("Content peer".to_owned()).unwrap(),
        small_avatar: None,
    };
    let plaintext = encode_canonical_body(&payload).unwrap();
    let packet = encrypt_packet(
        &sender.device,
        &sender.manifest,
        &receiver.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([marker.wrapping_add(1); 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
            expires_at_ms: None,
            kind: PacketKind::FRIEND_REQUEST,
            content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut PatternEntropy(marker.wrapping_add(2)),
    )
    .unwrap();
    FriendRequestBody {
        version: WireVersion::new(),
        sender_manifest_governance_proof: packet_authority(
            &sender.device,
            proof_bytes(sender),
            &packet,
        ),
        packet,
    }
}

fn packet_authority(
    device: &hub_crypto::DeviceKeyBundle,
    proof_bytes: ManifestProofBytes,
    packet: &hub_core::packet::PacketEnvelope,
) -> hub_core::manifest_authority::ManifestAuthorityCarrier {
    let proof =
        hub_core::codec::decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
            .unwrap();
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
                    packet.packet_id,
                ),
                signer_device_id: packet.from_device,
                signer_device_generation: packet.from_device_generation,
                commitment,
            },
        )
        .unwrap();
    hub_core::manifest_authority::ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding,
        inline_manifest_proof: Some(proof_bytes),
    }
}

fn proof(account: &LocalAccount) -> ManifestGovernanceProof {
    ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: account.manifest.clone(),
        governance_operations: GovernanceProofOperations::new(vec![account.authorization.clone()])
            .unwrap(),
        checkpoint: None,
    }
}

fn proof_bytes(account: &LocalAccount) -> ManifestProofBytes {
    ManifestProofBytes::new(encode_canonical_body(&proof(account)).unwrap()).unwrap()
}

fn card(account: &LocalAccount) -> hub_core::hub_card::HubCard {
    let entry = account.manifest.id_body.active_devices.as_slice()[0].clone();
    account
        .device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: account.root.account_id(),
            rotation_epoch: 1,
            signer_device_id: account.device.device_id(),
            signer_device_generation: account.device.generation(),
            signer_public_key: account.device.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: None,
            manifest_id: account.manifest.manifest_id,
            manifest_generation: account.manifest.id_body.generation,
            inline_manifest_proof: Some(proof_bytes(account)),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
            mailbox_service_direct_addresses: hub_core::manifest::DirectAddresses::new(Vec::new())
                .unwrap(),
            mailbox_service_relay_urls: hub_core::manifest::RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: account.manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
        })
        .unwrap()
}

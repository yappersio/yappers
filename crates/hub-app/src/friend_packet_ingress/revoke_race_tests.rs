//! A revoke committed after the ingress captured its sender's authority, before the store
//! receives the packet: the store's account-evidence check refuses it with no effect.

use std::sync::{Arc, Barrier};

use hub_core::{
    codec::encode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{DeliveryId, IrohEndpointId},
    manifest::ManifestProofBytes,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        ArtifactAuthorityPageSequence, ArtifactSubject, CurrentCarriageProofUnsigned,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority,
    },
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, PacketMetadata, encrypt_packet};

use super::*;
use crate::friend_private_decision::lifecycle_tests::{
    AcceptedFixture, AccountFixture, PatternEntropy,
};

fn finalized_authority(
    carrier: &ArtifactAuthorityCarrier,
    plan: &ArtifactAuthorityPagePlan,
) -> FinalizedArtifactAuthorityEvidence {
    let mut sequence = ArtifactAuthorityPageSequence::new(carrier).unwrap();
    plan.for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}

/// A generic packet `sender`'s first device writes to `recipient`, with its authority.
fn packet_from(
    sender: &AccountFixture,
    recipient: &AccountFixture,
    created_at_ms: u64,
) -> (FriendPacketBody, FinalizedArtifactAuthorityEvidence) {
    let sender_manifest = sender.proof.manifest.decode().unwrap();
    let packet = encrypt_packet(
        &sender.device(0),
        &sender_manifest,
        &recipient.proof.manifest.decode().unwrap(),
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([0xa7; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        b"authority race",
        &mut PatternEntropy(203),
    )
    .unwrap();
    let source = ArtifactAuthorityEvidenceSource::new(
        sender_manifest,
        Arc::from(sender.proof.governance_operations.as_slice().to_vec()),
        Some(ManifestProofBytes::new(encode_canonical_body(&sender.proof).unwrap()).unwrap()),
    )
    .unwrap();
    let device = sender.device(0);
    let current = device
        .sign_current_carriage_proof(CurrentCarriageProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ArtifactSubject::packet(packet.packet_id),
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            current_authority: source.commitment().clone(),
        })
        .unwrap();
    let (carrier, plan) =
        prepare_packet_authority(&packet, source.clone(), Some((current, source)))
            .unwrap()
            .into_parts();
    let authority = finalized_authority(&carrier, &plan);
    let body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: carrier,
        packet,
    };
    (body, authority)
}

/// `account`'s governance after a replacement device is authorized and its first device is
/// revoked.
fn governance_after_revoke(account: &AccountFixture) -> Vec<GovernanceEnvelope> {
    let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(210)).unwrap();
    let initial = account.proof.governance_operations.as_slice()[0].clone();
    let authorize = account
        .root
        .authorize_device(
            &replacement,
            IrohEndpointId::from_bytes([211; 32]),
            GovernanceRefs::new(vec![initial.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let device = account.device(0);
    let revoke = account
        .root
        .revoke_device(
            device.device_id(),
            device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut governance = vec![initial, authorize, revoke];
    governance.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    governance
}

#[test]
fn a_revoke_committed_after_the_authority_capture_refuses_the_packet_with_no_effect() {
    let fixture = AcceptedFixture::new();
    let app = Arc::clone(&fixture.app);
    let local = fixture.local.account_id();
    let sender = fixture.peer.account_id();
    let sender_device = fixture.peer.device(0);
    let now_ms = unix_time_ms();
    let (body, authority) = packet_from(&fixture.peer, &fixture.local, now_ms - 1_000);
    let packet_id = body.packet.packet_id;
    let replay_before = app
        .store()
        .inbox()
        .replay_snapshot(
            sender,
            sender_device.device_id(),
            sender_device.generation(),
        )
        .unwrap();
    let activity_before = app
        .store()
        .packet_activity()
        .page(local, None, 100)
        .unwrap();
    let proof =
        ManifestProofBytes::new(encode_canonical_body(&fixture.local.proof).unwrap()).unwrap();
    let ingress =
        FriendPacketIngress::new(Arc::clone(&app), fixture.local.device(0), proof).unwrap();
    let captured = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    crate::friend_test_hooks::set_before_store_receive_hook(&app, {
        let captured = Arc::clone(&captured);
        let resume = Arc::clone(&resume);
        move || {
            captured.wait();
            resume.wait();
        }
    });
    let receive = std::thread::spawn(move || {
        ingress.receive_from_mailbox_with_finalized_authority(body, &authority)
    });

    captured.wait();
    app.store()
        .peer_governance()
        .merge_verified_closure(local, sender, &governance_after_revoke(&fixture.peer))
        .unwrap();
    resume.wait();
    let result = receive.join().unwrap();
    assert!(
        matches!(
            &result,
            Err(FriendPacketIngressError::Inbox(
                hub_store::InboxStoreError::PreparedAcceptedArtifact(error)
            )) if matches!(
                error.as_ref(),
                hub_store::PreparedAcceptedArtifactIngressError::AccountEvidenceCasChanged
            )
        ),
        "{result:?}"
    );
    let inbox = app.store().inbox();
    assert_eq!(inbox.lookup_packet(packet_id).unwrap(), None);
    assert_eq!(inbox.lookup_receipt(packet_id).unwrap(), None);
    assert_eq!(
        inbox
            .replay_snapshot(
                sender,
                sender_device.device_id(),
                sender_device.generation()
            )
            .unwrap(),
        replay_before
    );
    assert_eq!(
        app.store()
            .packet_activity()
            .page(local, None, 100)
            .unwrap(),
        activity_before
    );
}

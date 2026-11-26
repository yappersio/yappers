//! Prepared receive witnesses reject concurrent authority changes without downloading graphs.
use super::*;
use crate::mailbox::test_support::{authorize, certificate};

#[test]
fn changed_peer_or_local_authority_invalidates_prepared_receive_before_effects() {
    for own in [false, true] {
        let f = Fixture::new();
        let case = PacketCase::new(
            &f,
            46,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &hub_core::direct_message::DirectMessage::encode_text(
                "authority compare and set",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
        );
        let prepared = f
            .store
            .mailbox()
            .prepare_receive(
                case.input(&f, ReceiveContent::DirectMessage),
                &f.local.device,
                &mut Entropy(129),
            )
            .unwrap();
        let account = if own { &f.local } else { &f.peer };
        let next = DeviceKeyBundle::generate(1, &mut Entropy(130)).unwrap();
        let operation = authorize(
            &account.root,
            &next,
            hub_crypto::IrohEndpointSecret::from_bytes([131; 32]).endpoint_id(),
            account.authority.governance_heads().to_vec(),
            if own { 2 } else { 1 },
        );
        let mut operations = account.authority.operations().to_vec();
        operations.push(operation);
        let authority =
            hub_viewbase::ValidatedMailboxAuthority::validate(account.account(), operations)
                .unwrap();
        let update = f
            .store
            .mailbox()
            .prepare_control_authority(f.local.account(), authority)
            .unwrap();
        f.store.mailbox().install_control_authority(update).unwrap();
        assert!(matches!(
            f.store.mailbox().commit_receive(prepared),
            Err(MailboxError::StateChanged)
        ));
        assert!(
            f.store
                .message_archive()
                .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
                .unwrap()
                .messages
                .is_empty()
        );
        assert!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), Fixture::stores()[0], 64)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn a_new_peer_device_with_valid_carried_authority_reaches_visible_history_offline() {
    let f = Fixture::new();
    let new_device = DeviceKeyBundle::generate(1, &mut Entropy(132)).unwrap();
    let operation = authorize(
        &f.peer.root,
        &new_device,
        hub_crypto::IrohEndpointSecret::from_bytes([133; 32]).endpoint_id(),
        f.peer.authority.governance_heads().to_vec(),
        1,
    );
    let certificate = certificate(
        &f.peer.root,
        &new_device,
        operation.unsigned.governance_op_id.into_bytes(),
    );
    let mut operations = f.peer.authority.operations().to_vec();
    operations.push(operation);
    let authority =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.peer.account(), operations).unwrap();
    let manifest = authority.manifest().unwrap();
    let packet = hub_crypto::encrypt_mailbox_packet(
        &new_device,
        manifest,
        f.local.manifest(),
        bound_metadata(
            f.peer.account(),
            47,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        ),
        &hub_core::direct_message::DirectMessage::encode_text(
            "new offline device",
            None,
            crate::dm_id_fixtures::fixture_salt(47),
        )
        .unwrap(),
        &mut Entropy(134),
    )
    .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let proof = evidence(
        f.peer.account(),
        &new_device,
        &certificate,
        manifest,
        &artifact,
    );
    let case = PacketCase::with_evidence(packet, artifact, proof);
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(135),
        )
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .commit_receive(prepared)
            .unwrap()
            .new_delivery
    );
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
}

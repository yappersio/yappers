//! Actual session/house framing over MemoryNetwork verifies writer proof binding.
#![allow(clippy::unwrap_used, clippy::panic)]
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::CanonicalBody,
    ids::IrohEndpointId,
    mailbox::{
        copy::{CopyHeader, SizeClass, Wake},
        ids::GrantId,
        ops::MailboxFrame,
        replies::{PutState, StatusState},
    },
};
use hub_crypto::mailbox::{PersistentDomain, verify_command};
use hub_net::{
    MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    protocols::mailbox::{ReceiveBudget, SessionBinding, framing},
};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

async fn pair() -> (MailboxSession, Arc<dyn ScopedLink>) {
    let network = MemoryNetwork::with_stream_window(8192);
    let local = hub_net::IrohSecretKey::from_bytes(&[20; 32]).public();
    let remote = hub_net::IrohSecretKey::from_bytes(&[21; 32]).public();
    let listener = network.listen(
        IrohEndpointId::from_bytes(*remote.as_bytes()),
        hub_core::ALPN_MAILBOX,
    );
    let link = network
        .dialer(IrohEndpointId::from_bytes(*local.as_bytes()))
        .dial(
            hub_net::IrohEndpointAddr::new(remote),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    let server = listener.accept().await.unwrap();
    (
        MailboxSession::from_link(*local.as_bytes(), link, ReceiveBudget::default()).unwrap(),
        server,
    )
}
fn ticket() -> StoreTicket {
    StoreTicket {
        store_id: StoreId::from_bytes([1; 16]),
        grant_id: GrantId::from_bytes([2; 16]),
        grant_revision: 1,
        write_seed: [8; 32],
        outer_key: [9; 32],
        epoch: 1,
        copy_key: [10; 32],
        retention_seconds: 3600,
        ext: Default::default(),
    }
}
fn intro(session: &MailboxSession) -> (StoreIntroduction, Ed25519PublicKey) {
    let signer = MailboxSigningKey::from_seed([11; 32].into());
    let mut value = StoreIntroduction {
        store_id: ticket().store_id,
        endpoint: *session.binding().remote_endpoint(),
        service_key: signer.public_key().into_bytes(),
        relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
        expires_at: 100000,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    value.signature = signer
        .sign_persistent(
            PersistentDomain::StoreIntroduction,
            &[],
            &value.unsigned_bytes().unwrap(),
        )
        .unwrap();
    (value, signer.public_key())
}
fn copy(grant: GrantId, epoch: u32) -> CanonicalBytes<Copy, 278762> {
    CanonicalBytes::from_value(&Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([3; 32]),
            grant_id: grant,
            epoch,
            not_after: 100000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_1,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [4; 32],
        ciphertext: BoundedBytes::new(vec![5; 1024]).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}
async fn reply<T: CanonicalBody>(
    send: &mut hub_net::ScopedSendStream,
    kind: FrameKind,
    id: [u8; 16],
    body: &T,
) {
    framing::write_frame(
        send,
        &MailboxFrame {
            kind,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap(),
            ext: Default::default(),
        },
    )
    .await
    .unwrap();
    send.shutdown().await.unwrap();
}

#[tokio::test]
async fn ordinary_put_and_status_use_exact_bytes_and_separate_exporter_bound_proofs() {
    let (session, server) = pair().await;
    let binding =
        SessionBinding::for_server(*session.binding().remote_endpoint(), server.as_ref()).unwrap();
    let (introduction, pin) = intro(&session);
    let sender = ContactSendTransport::new(session, ticket(), &introduction, pin, 1000).unwrap();
    let original = copy(ticket().grant_id, 1);
    let expected = original.clone();
    let task = tokio::spawn(async move {
        let key = MailboxSigningKey::from_seed(ticket().write_seed.into()).public_key();
        for expected_kind in [FrameKind::PUT, FrameKind::STATUS] {
            let (mut send, mut recv) = server.accept_bi().await.unwrap();
            let incoming = framing::read_frame(&mut recv, &ReceiveBudget::default())
                .await
                .unwrap();
            framing::require_end(&mut recv).await.unwrap();
            let frame = &incoming.decoded().frame;
            assert_eq!(frame.kind, expected_kind);
            if frame.kind == FrameKind::PUT {
                let request: Put = decode_canonical_body(frame.payload.as_slice()).unwrap();
                assert!(request.copy == expected);
                verify_command(
                    key,
                    binding.exporter(),
                    &frame.request_id,
                    frame.kind.code(),
                    &request.unsigned_bytes().unwrap(),
                    request.signature,
                )
                .unwrap();
                assert!(
                    verify_command(
                        key,
                        binding.exporter(),
                        &frame.request_id,
                        FrameKind::STATUS.code(),
                        &request.unsigned_bytes().unwrap(),
                        request.signature
                    )
                    .is_err()
                );
                reply(
                    &mut send,
                    FrameKind::PUT_REPLY,
                    frame.request_id,
                    &PutReply {
                        state: PutState::COMMITTED,
                        ext: Default::default(),
                    },
                )
                .await;
            } else {
                let request: Status = decode_canonical_body(frame.payload.as_slice()).unwrap();
                assert_eq!(request.grant_id, ticket().grant_id);
                verify_command(
                    key,
                    binding.exporter(),
                    &frame.request_id,
                    frame.kind.code(),
                    &request.unsigned_bytes().unwrap(),
                    request.signature,
                )
                .unwrap();
                reply(
                    &mut send,
                    FrameKind::STATUS_REPLY,
                    frame.request_id,
                    &StatusReply {
                        states: BoundedVec::new(vec![StatusState::COMMITTED]).unwrap(),
                        ext: Default::default(),
                    },
                )
                .await;
            }
        }
    });
    assert_eq!(
        sender.put([12; 16], original).await.unwrap().state,
        PutState::COMMITTED
    );
    let status = sender
        .status([13; 16], &[CopyId::from_bytes([3; 32])])
        .await
        .unwrap();
    assert_eq!(status.states.as_slice(), &[StatusState::COMMITTED]);
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn another_grant_or_epoch_is_refused_before_a_stream_is_opened() {
    let (session, server) = pair().await;
    let (introduction, pin) = intro(&session);
    let sender = ContactSendTransport::new(session, ticket(), &introduction, pin, 1000).unwrap();
    assert!(matches!(
        sender
            .put([14; 16], copy(GrantId::from_bytes([99; 16]), 1))
            .await,
        Err(ClientError::Authentication)
    ));
    assert!(matches!(
        sender.put([15; 16], copy(ticket().grant_id, 2)).await,
        Err(ClientError::Authentication)
    ));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(1), server.accept_bi())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_carried_introduction_never_changes_the_pin_store_or_connected_endpoint() {
    for attack in 0..4 {
        let (session, _) = pair().await;
        let (mut introduction, mut pin) = intro(&session);
        let mut capability = ticket();
        match attack {
            0 => capability.store_id = StoreId::from_bytes([99; 16]),
            1 => introduction.endpoint = [99; 32],
            2 => pin = MailboxSigningKey::from_seed([99; 32].into()).public_key(),
            _ => introduction.expires_at = 999,
        }
        assert!(ContactSendTransport::new(session, capability, &introduction, pin, 1000).is_err());
    }
}

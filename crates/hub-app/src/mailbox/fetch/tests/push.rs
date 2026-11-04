//! R5 commands share the original authenticated opportunity and complete-wire budget.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, IrohEndpointId},
    mailbox::{
        copy::Wake,
        ids::{AllocationId, SlotId},
        ops::{FrameKind, MailboxFrame},
        provisioning::Plan,
        replies::{AuthReply, AuthState, PushState, PushWakeReply},
        requests::{Auth, AuthRole, PushSet, SiblingWake},
    },
    wire::Ed25519Signature,
};
use hub_net::{
    IrohEndpointAddr, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    protocols::mailbox::{AuthenticatedReader, MailboxSession, ReceiveBudget, framing},
};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

async fn incoming(link: &dyn ScopedLink) -> (hub_net::ScopedSendStream, MailboxFrame) {
    let (send, mut recv) = link.accept_bi().await.unwrap();
    let received = framing::read_frame(&mut recv, &ReceiveBudget::default())
        .await
        .unwrap();
    framing::require_end(&mut recv).await.unwrap();
    (send, received.decoded().frame.clone())
}
async fn reply<T: CanonicalBody>(
    mut send: hub_net::ScopedSendStream,
    request: &MailboxFrame,
    kind: FrameKind,
    body: &T,
) {
    framing::write_frame(
        &mut send,
        &MailboxFrame {
            kind,
            request_id: request.request_id,
            payload: BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap(),
            ext: Default::default(),
        },
    )
    .await
    .unwrap();
    send.shutdown().await.unwrap();
}
async fn reader(op: &mut FetchOpportunity) -> (AuthenticatedReader, Arc<dyn ScopedLink>) {
    let network = MemoryNetwork::with_stream_window(8192);
    let local = hub_net::IrohSecretKey::from_bytes(&[81; 32]).public();
    let remote = hub_net::IrohSecretKey::from_bytes(&[82; 32]).public();
    let listener = network.listen(
        IrohEndpointId::from_bytes(*remote.as_bytes()),
        hub_core::ALPN_MAILBOX,
    );
    let link = network
        .dialer(IrohEndpointId::from_bytes(*local.as_bytes()))
        .dial(IrohEndpointAddr::new(remote), hub_core::ALPN_MAILBOX)
        .await
        .unwrap();
    let server = listener.accept().await.unwrap();
    let auth_server = Arc::clone(&server);
    let task = tokio::spawn(async move {
        let (send, request) = incoming(auth_server.as_ref()).await;
        assert_eq!(request.kind, FrameKind::AUTH);
        reply(
            send,
            &request,
            FrameKind::AUTH_REPLY,
            &AuthReply {
                incarnation: [9; 16],
                grant_digest: [0; 32],
                roster_hash: [1; 32],
                control_revision: 1,
                plan: CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap(),
                state: AuthState::READY,
                server_time_ms: Some(1000),
                ext: Default::default(),
            },
        )
        .await;
    });
    let session =
        MailboxSession::from_link(*local.as_bytes(), link, ReceiveBudget::default()).unwrap();
    let result = op
        .authenticate(
            &session,
            [1; 16],
            &Auth {
                role: AuthRole::SLOT,
                allocation: AllocationId::from_bytes([1; 32]),
                slot: SlotId::from_bytes([2; 16]),
                activation: None,
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .await
        .unwrap();
    task.await.unwrap();
    (result, server)
}
fn push() -> PushSet {
    use hub_core::push::{
        PushGatewayKeyId, SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES, SealedPushRegistration,
    };
    let sealed = SealedPushRegistration {
        version: hub_core::wire::WireVersion::new(),
        gateway_key_id: PushGatewayKeyId([7; 8]),
        hpke_enc: [8; 32],
        ciphertext: BoundedBytes::new(vec![9; SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES]).unwrap(),
        ext: Default::default(),
    };
    PushSet {
        decision_version: 1,
        registration: Some(BoundedBytes::new(encode_canonical_body(&sealed).unwrap()).unwrap()),
        ext: Default::default(),
    }
}

#[tokio::test(start_paused = true)]
async fn push_and_sibling_hint_use_exact_current_frames_and_one_original_budget() {
    let owner = FetchCoordinator::new(AccountId::from_bytes([1; 32]));
    let mut op = owner.begin().unwrap();
    let (reader, server) = reader(&mut op).await;
    let before = op.charged_bytes();
    let task = tokio::spawn(async move {
        let (send, request) = incoming(server.as_ref()).await;
        assert_eq!(request.kind, FrameKind::PUSH_SET);
        assert_eq!(
            decode_canonical_body::<PushSet>(request.payload.as_slice())
                .unwrap()
                .registration,
            push().registration
        );
        reply(
            send,
            &request,
            FrameKind::PUSH_SET_REPLY,
            &PushWakeReply {
                state: PushState::ACCEPTED,
                ext: Default::default(),
            },
        )
        .await;
        let (send, request) = incoming(server.as_ref()).await;
        assert_eq!(request.kind, FrameKind::SIBLING_WAKE);
        let wake: SiblingWake = decode_canonical_body(request.payload.as_slice()).unwrap();
        assert_eq!(wake.slots.as_slice(), &[SlotId::from_bytes([3; 16])]);
        assert_eq!(wake.wake, Wake::MESSAGE);
        reply(
            send,
            &request,
            FrameKind::SIBLING_WAKE_REPLY,
            &PushWakeReply {
                state: PushState::RATE_LIMITED,
                ext: Default::default(),
            },
        )
        .await;
    });
    assert_eq!(
        op.set_push(&reader, [2; 16], &push()).await.unwrap().state,
        PushState::ACCEPTED
    );
    assert!(op.charged_bytes() > before + encode_canonical_body(&push()).unwrap().len());
    assert_eq!(
        op.wake_siblings(
            &reader,
            [3; 16],
            &SiblingWake {
                slots: BoundedVec::new(vec![SlotId::from_bytes([3; 16])]).unwrap(),
                wake: Wake::MESSAGE,
                ext: Default::default(),
            }
        )
        .await
        .unwrap()
        .state,
        PushState::RATE_LIMITED
    );
    task.await.unwrap();
    assert!(matches!(owner.begin(), Err(FetchError::Busy)));
}

#[tokio::test(start_paused = true)]
async fn push_timeout_uses_only_the_time_remaining_after_authentication() {
    let owner = coordinator();
    let mut op = owner.begin().unwrap();
    let (reader, server) = reader(&mut op).await;
    let began = tokio::time::Instant::now();
    tokio::time::advance(std::time::Duration::from_secs(7)).await;
    let before = op.charged_bytes();
    assert!(matches!(
        op.set_push(&reader, [4; 16], &push()).await,
        Err(FetchError::Deadline)
    ));
    assert_eq!(tokio::time::Instant::now() - began, MAX_FETCH_TIME);
    assert!(op.charged_bytes() > before);
    let charged = op.charged_bytes();
    assert!(matches!(
        op.set_push(&reader, [5; 16], &push()).await,
        Err(FetchError::Deadline)
    ));
    assert_eq!(op.charged_bytes(), charged);
    drop(server);
}

//! Real handler-issued guards exercise worker completion and cancellation ownership.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::mailbox::protocol::{self, Outcome};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    ids::IrohEndpointId,
    mailbox::{
        copy::{Copy, CopyHeader, SizeClass, Wake},
        ids::{CopyId, GrantId},
        inbox::Get,
        ops::MailboxFrame,
        replies::{GetReply, GetState},
    },
};
use hub_net::{
    MemoryNetwork, ScopedDialer, ScopedListener,
    protocols::mailbox::{
        MailboxHandler, MailboxService, MailboxSession, ReceiveBudget, ServiceRequest,
        SessionBinding,
    },
};

struct Capture(mpsc::Sender<ServiceRequest>);
impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Capture")
    }
}
impl MailboxService for Capture {
    type Session = ();
    fn session(&self, _: SessionBinding) -> Self::Session {}
    async fn handle(
        &self,
        _: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        self.0
            .try_send(request)
            .map_err(|_| ServiceError::Shutdown)?;
        Err(ServiceError::Shutdown)
    }
}

pub(super) async fn capture(kind: FrameKind, ids: &[u8], payload: Vec<u8>) -> Vec<ServiceRequest> {
    let network = MemoryNetwork::with_stream_window(8192);
    let local = *iroh::SecretKey::from_bytes(&[211; 32]).public().as_bytes();
    let endpoint = *iroh::SecretKey::from_bytes(&[212; 32]).public().as_bytes();
    let listener = network.listen(IrohEndpointId::from_bytes(endpoint), hub_core::ALPN_MAILBOX);
    let (sender, mut requests) = mpsc::channel(ids.len());
    let server = tokio::spawn(async move {
        let handler = MailboxHandler::new(Capture(sender));
        handler
            .accept_link(endpoint, listener.accept().await.unwrap())
            .await
            .unwrap();
    });
    let link = network
        .dialer(IrohEndpointId::from_bytes(local))
        .dial(
            hub_net::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(&endpoint).unwrap()),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    let session =
        MailboxSession::from_link(local, Arc::clone(&link), ReceiveBudget::default()).unwrap();
    let mut captured = Vec::new();
    for id in ids {
        session
            .exchange(
                MailboxFrame {
                    kind,
                    request_id: [*id; 16],
                    payload: BoundedBytes::new(payload.clone()).unwrap(),
                    ext: Default::default(),
                },
                1,
            )
            .await
            .unwrap();
        captured.push(requests.recv().await.unwrap());
    }
    link.close(0, b"captured");
    server.await.unwrap();
    captured
}

fn outcome(id: u8) -> Outcome {
    let frames = (1..=3)
        .map(|copy_id| {
            let copy = Copy {
                header: CanonicalBytes::from_value(&CopyHeader {
                    copy_id: CopyId::from_bytes([copy_id; 32]),
                    grant_id: GrantId::from_bytes([1; 16]),
                    epoch: 1,
                    not_after: 100_000,
                    wake: Wake::NONE,
                    size_class: SizeClass::KIB_256,
                    ext: Default::default(),
                })
                .unwrap(),
                enc: [2; 32],
                ciphertext: BoundedBytes::new(vec![3; 256 * 1024]).unwrap(),
                ext: Default::default(),
            };
            protocol::reply(
                FrameKind::GET,
                [id; 16],
                &GetReply {
                    index: copy_id - 1,
                    last: copy_id == 3,
                    state: GetState::BODY,
                    id: CopyId::from_bytes([copy_id; 32]),
                    copy: Some(CanonicalBytes::from_value(&copy).unwrap()),
                    ext: Default::default(),
                },
            )
            .unwrap()
        })
        .collect();
    Outcome {
        frames,
        actor: None,
        delivered: Vec::new(),
    }
}

#[tokio::test]
async fn unpolled_completed_outcomes_are_charged_before_leases_are_released() {
    let request = Get {
        ids: BoundedVec::new((1..=3).map(|id| CopyId::from_bytes([id; 32])).collect()).unwrap(),
        byte_budget: 1024 * 1024,
        ext: Default::default(),
    };
    let requests = capture(
        FrameKind::GET,
        &[81, 82, 83],
        encode_canonical_body(&request).unwrap(),
    )
    .await;
    let admission = Admission::default();
    let mut held = Vec::new();
    for (index, request) in requests.into_iter().enumerate() {
        let (frame, _, resources) = request.into_parts();
        let id = frame.request_id;
        drop(frame);
        let (receive, context) = resources.into_parts();
        let lease = admission
            .acquire(Source::Relayed, admission::Class::Ordinary, false)
            .unwrap();
        let reply = completion::complete(
            FrameKind::GET,
            id,
            receive,
            context,
            lease,
            Ok(outcome(u8::try_from(81 + index).unwrap())),
        );
        if index == 2 {
            assert!(
                matches!(reply, Err(ServiceError::Capacity)),
                "unqueued byte accounting let a third large result bypass two MiB"
            );
        } else {
            let ready = reply.unwrap();
            assert!(ready.response.encoded_bytes() > 768 * 1024);
            let (send, receive) = oneshot::channel();
            assert!(send.send(ready).is_ok());
            held.push(receive);
        }
        // No response consumer has been polled, but execution capacity is free.
        let mut executing = Vec::new();
        for _ in 0..4 {
            executing.push(
                admission
                    .acquire(Source::Relayed, admission::Class::Ordinary, false)
                    .unwrap(),
            );
        }
    }
    drop(held);
}

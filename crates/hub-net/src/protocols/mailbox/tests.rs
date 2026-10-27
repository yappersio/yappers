//! Socket-free transport vectors use the same session, handler and house framing.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::IrohEndpointId,
    mailbox_next::{
        copy::{Copy, CopyHeader, SizeClass, Wake},
        ids::{AllocationId, CopyId, GrantId, SlotId},
        inbox::{Get, Pending},
        ops::{FrameKind, MailboxFrame},
        provisioning::Plan,
        replies::{AuthReply, AuthState, GetReply, GetState, PendingReply},
        requests::{Auth, AuthRole},
    },
    wire::Ed25519Signature,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::AsyncWriteExt;

mod auth_budget;
mod auth_refresh;
mod framing_client;
mod handler;
mod ownership;
mod reader;
mod receive_attacks;
mod record_exact;
mod stream_refusal;

fn endpoint(seed: u8) -> [u8; 32] {
    *iroh::SecretKey::from_bytes(&[seed; 32]).public().as_bytes()
}
async fn pair(window: usize) -> (MailboxSession, Arc<dyn ScopedLink>, ReceiveBudget) {
    let network = MemoryNetwork::with_stream_window(window);
    pair_on(&network).await
}
async fn pair_on(network: &MemoryNetwork) -> (MailboxSession, Arc<dyn ScopedLink>, ReceiveBudget) {
    let local = endpoint(22);
    let remote = endpoint(23);
    let listener = network.listen(IrohEndpointId::from_bytes(remote), hub_core::ALPN_MAILBOX);
    let client = network
        .dialer(IrohEndpointId::from_bytes(local))
        .dial(
            crate::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(&remote).unwrap()),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    let server = listener.accept().await.unwrap();
    let budget = ReceiveBudget::default();
    (
        MailboxSession::from_link(local, client, budget.clone()).unwrap(),
        server,
        budget,
    )
}
fn frame<T: CanonicalBody>(kind: FrameKind, id: [u8; 16], body: &T) -> MailboxFrame {
    raw_frame(kind, id, encode_canonical_body(body).unwrap())
}
pub(super) fn raw_frame(kind: FrameKind, id: [u8; 16], payload: Vec<u8>) -> MailboxFrame {
    MailboxFrame {
        kind,
        request_id: id,
        payload: BoundedBytes::new(payload).unwrap(),
        ext: Default::default(),
    }
}
fn pending() -> Pending {
    Pending {
        after_seq: 0,
        limit: 64,
        ext: Default::default(),
    }
}
fn pending_reply() -> PendingReply {
    PendingReply {
        items: BoundedVec::new(Vec::new()).unwrap(),
        next_after: 0,
        more: false,
        ext: Default::default(),
    }
}
fn auth_reply() -> AuthReply {
    AuthReply {
        incarnation: [9; 16],
        grant_digest: [0; 32],
        roster_hash: [1; 32],
        control_revision: 1,
        plan: CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap(),
        state: AuthState::READY,
        server_time_ms: Some(1000),
        ext: Default::default(),
    }
}
fn auth() -> Auth {
    Auth {
        role: AuthRole::SLOT,
        allocation: AllocationId::from_bytes([1; 32]),
        slot: SlotId::from_bytes([2; 16]),
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    }
}
fn get(ids: &[u8]) -> Get {
    Get {
        ids: BoundedVec::new(ids.iter().map(|id| CopyId::from_bytes([*id; 32])).collect()).unwrap(),
        byte_budget: 1_048_576,
        ext: Default::default(),
    }
}
fn gone(id: u8, index: u8, last: bool) -> GetReply {
    GetReply {
        index,
        last,
        state: GetState::GONE,
        id: CopyId::from_bytes([id; 32]),
        copy: None,
        ext: Default::default(),
    }
}
fn copy(id: CopyId) -> Copy {
    Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: id,
            grant_id: GrantId::from_bytes([3; 16]),
            epoch: 1,
            not_after: 100000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_4,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [4; 32],
        ciphertext: BoundedBytes::new(vec![5; 4096]).unwrap(),
        ext: Default::default(),
    }
}
async fn incoming(link: &dyn ScopedLink) -> (crate::ScopedSendStream, MailboxFrame) {
    let (send, mut recv) = link.accept_bi().await.unwrap();
    let incoming = framing::read_frame(&mut recv, &ReceiveBudget::default())
        .await
        .unwrap();
    framing::require_end(&mut recv).await.unwrap();
    (send, incoming.decoded().frame.clone())
}
async fn send(send: &mut crate::ScopedSendStream, frames: &[MailboxFrame]) {
    for frame in frames {
        framing::write_frame(send, frame).await.unwrap();
    }
    send.shutdown().await.unwrap();
}

#[derive(Clone, Debug, Default)]
struct Echo {
    calls: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
    large: bool,
}
struct ResponseGuard(Arc<AtomicUsize>);
impl Drop for ResponseGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
impl MailboxService for Echo {
    type Session = SessionBinding;
    fn session(&self, binding: SessionBinding) -> Self::Session {
        binding
    }
    async fn handle(
        &self,
        _session: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        let (request, _, resources) = request.into_parts();
        let (receive, response) = resources.into_parts();
        self.calls.fetch_add(1, Ordering::SeqCst);
        let id = request.request_id;
        let frames = match request.kind {
            FrameKind::AUTH => vec![frame(FrameKind::AUTH_REPLY, id, &auth_reply())],
            FrameKind::PENDING => vec![frame(FrameKind::PENDING_REPLY, id, &pending_reply())],
            FrameKind::GET => {
                let request: Get = decode_canonical_body(request.payload.as_slice())
                    .map_err(|_| ServiceError::InvalidResponse)?;
                request
                    .ids
                    .as_slice()
                    .iter()
                    .enumerate()
                    .map(|(index, copy_id)| {
                        frame(
                            FrameKind::GET_REPLY,
                            id,
                            &GetReply {
                                index: u8::try_from(index).unwrap(),
                                last: index + 1 == request.ids.len(),
                                state: if self.large {
                                    GetState::BODY
                                } else {
                                    GetState::GONE
                                },
                                id: *copy_id,
                                copy: self
                                    .large
                                    .then(|| CanonicalBytes::from_value(&copy(*copy_id)).unwrap()),
                                ext: Default::default(),
                            },
                        )
                    })
                    .collect()
            }
            _ => return Err(ServiceError::InvalidResponse),
        };
        let _completed_work = ResponseGuard(Arc::clone(&self.drops));
        drop(request);
        drop(receive);
        response.prepare(frames)
    }
}

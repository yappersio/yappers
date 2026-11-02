//! Actual connection helper performs at most one signed enrollment and one new Auth.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::fetch::FetchCoordinator;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    mailbox::{
        error::ErrorReply,
        ops::MailboxFrame,
        provisioning::Plan,
        replies::{AuthReply, AuthState, ControlReply},
        requests::ControlMutation,
    },
};
use hub_net::{
    MemoryNetwork, ScopedDialer, ScopedListener,
    protocols::mailbox::{
        MailboxHandler, MailboxService, ReceiveBudget, ServiceError, ServiceRequest,
        ServiceResponse, SessionBinding,
    },
};
use hub_store::mailbox::test_support::{Entropy, Fixture, owner_image, owner_service};
use std::sync::Mutex;

#[derive(Debug)]
struct Service {
    calls: Mutex<Vec<FrameKind>>,
    refusal: ErrorCode,
    fenced: bool,
    refuse_again: bool,
}
fn frame<T: CanonicalBody>(kind: FrameKind, id: [u8; 16], body: &T) -> MailboxFrame {
    MailboxFrame {
        kind,
        request_id: id,
        payload: BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap(),
        ext: Default::default(),
    }
}
impl MailboxService for Service {
    type Session = SessionBinding;
    fn session(&self, binding: SessionBinding) -> Self::Session {
        binding
    }
    async fn handle(
        &self,
        binding: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        let (request, _, resources) = request.into_parts();
        let (receive, response) = resources.into_parts();
        let mut calls = self.calls.lock().unwrap();
        calls.push(request.kind);
        let reply = if request.kind == FrameKind::ALLOCATE {
            let body: ControlMutation = decode_canonical_body(request.payload.as_slice()).unwrap();
            let roster = body.roster.decode().unwrap();
            hub_crypto::mailbox::verify_roster(
                &roster,
                owner_service().public_key(),
                roster.store_id,
                roster.allocation,
            )
            .unwrap();
            let actor = roster
                .slots
                .as_slice()
                .iter()
                .map(|slot| slot.decode().unwrap())
                .find(|slot| slot.slot == body.actor_slot)
                .unwrap();
            hub_crypto::mailbox::verify_command(
                hub_core::wire::Ed25519PublicKey::from_bytes(actor.slot_key),
                binding.exporter(),
                &request.request_id,
                request.kind.code(),
                &body.unsigned_bytes().unwrap(),
                body.signature,
            )
            .unwrap();
            frame(
                FrameKind::ALLOCATE_REPLY,
                request.request_id,
                &ControlReply {
                    control_revision: roster.revision,
                    incarnation: [9; 16],
                    state: if self.fenced {
                        ControlState::FENCED
                    } else {
                        ControlState::APPLIED
                    },
                    ext: Default::default(),
                },
            )
        } else if calls.len() == 1 || self.refuse_again {
            assert_eq!(request.kind, FrameKind::AUTH);
            frame(
                FrameKind::ERROR,
                request.request_id,
                &ErrorReply {
                    code: self.refusal,
                    retry_after_ms: 0,
                    current_revision: 0,
                    unsupported_kind: FrameKind::NONE,
                    ext: Default::default(),
                },
            )
        } else {
            assert_eq!(request.kind, FrameKind::AUTH);
            frame(
                FrameKind::AUTH_REPLY,
                request.request_id,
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
        };
        drop(calls);
        drop(request);
        drop(receive);
        response.prepare(vec![reply])
    }
}

async fn run(
    refusal: ErrorCode,
    fenced: bool,
    refuse_again: bool,
) -> (
    Result<AuthenticatedReader, FetchError>,
    Vec<FrameKind>,
    usize,
) {
    let f = Fixture::new();
    let mut state = owner_image(&f, 1, 1, 1);
    state.rosters = hub_core::bounded::BoundedVec::new(
        state
            .rosters
            .as_slice()
            .iter()
            .map(|exact| {
                let mut roster = exact.decode().unwrap();
                let key = f
                    .local
                    .device
                    .derive_mailbox_slot(roster.store_id, roster.allocation)
                    .unwrap();
                roster.slots = hub_core::bounded::BoundedVec::new(vec![
                    CanonicalBytes::from_value(&hub_core::mailbox::provisioning::RosterSlot {
                        slot: hub_crypto::mailbox::slot_id(key.public_key(), roster.store_id)
                            .unwrap(),
                        slot_key: key.public_key().into_bytes(),
                        pending: false,
                        activation_rule: None,
                        ext: Default::default(),
                    })
                    .unwrap(),
                ])
                .unwrap();
                let root = f
                    .local
                    .mnemonic
                    .derive_mailbox_root(roster.store_id)
                    .unwrap();
                CanonicalBytes::from_value(
                    &root
                        .recovery_signing()
                        .sign_root_slot_roster(owner_service().public_key(), roster)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    let target = state
        .rosters
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap()
        .store_id;
    let image = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    let delta = f
        .store
        .governance()
        .prepare_full_closure(
            f.local.authority.operations(),
            f.local.authority.governance_heads(),
        )
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    let prepared = Arc::new(
        f.store
            .mailbox()
            .prepare_slot(
                f.local.account(),
                &f.local.device,
                target,
                owner_service().public_key(),
                None,
            )
            .unwrap(),
    );
    let account = f.local.account();
    let local = f.local.endpoint.endpoint_id();
    let remote = f.peer.endpoint.endpoint_id();
    let connections = AccountMailboxConnections::new(
        account,
        Arc::new(f.store),
        Arc::new(f.local.device),
        Arc::new(MailboxCatalog::default()),
        MailboxClient::new(),
    );
    let network = MemoryNetwork::with_stream_window(8192);
    let listener = network.listen(remote, hub_core::ALPN_MAILBOX);
    let client = network
        .dialer(local)
        .dial(
            hub_net::IrohEndpointAddr::new(
                hub_net::IrohEndpointId::from_bytes(remote.as_bytes()).unwrap(),
            ),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    let server = listener.accept().await.unwrap();
    let service = Arc::new(Service {
        calls: Mutex::new(Vec::new()),
        refusal,
        fenced,
        refuse_again,
    });
    let handler = MailboxHandler::new(Arc::clone(&service));
    let serving = tokio::spawn(async move {
        handler
            .accept_link(remote.into_bytes(), server)
            .await
            .unwrap();
    });
    let session = MailboxSession::from_link(
        local.into_bytes(),
        Arc::clone(&client),
        ReceiveBudget::default(),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let mut opportunity = coordinator.begin().unwrap();
    let result = connections
        .authenticate_or_enroll(&mut opportunity, &session, &prepared, &mut Entropy(180))
        .await;
    client.close(0, b"test complete");
    serving.await.unwrap();
    let calls = service.calls.lock().unwrap().clone();
    (result, calls, opportunity.charged_bytes())
}

#[tokio::test]
async fn missing_slot_gets_one_exact_signed_allocate_then_fresh_auth() {
    let (result, calls, charged) = run(ErrorCode::AUTH_FAILED, false, false).await;
    assert!(result.is_ok());
    assert_eq!(
        calls,
        vec![FrameKind::AUTH, FrameKind::ALLOCATE, FrameKind::AUTH]
    );
    assert!(charged > 2 * hub_net::protocols::mailbox::AUTH_REPLY_WIRE_BYTES);
}

#[tokio::test]
async fn fenced_control_never_authenticates_or_retries() {
    let (result, calls, _) = run(ErrorCode::AUTH_FAILED, true, false).await;
    assert!(matches!(result, Err(FetchError::ControlFenced)));
    assert_eq!(calls, vec![FrameKind::AUTH, FrameKind::ALLOCATE]);
}

#[tokio::test]
async fn other_refusals_do_not_publish_control_and_repeated_auth_ends_the_attempt() {
    let (result, calls, _) = run(ErrorCode::RETRY_LATER, false, false).await;
    assert!(matches!(
        result,
        Err(FetchError::Client(ClientError::Refused {
            code: ErrorCode::RETRY_LATER,
            ..
        }))
    ));
    assert_eq!(calls, vec![FrameKind::AUTH]);
    let (result, calls, _) = run(ErrorCode::AUTH_FAILED, false, true).await;
    assert!(matches!(
        result,
        Err(FetchError::Client(ClientError::Refused {
            code: ErrorCode::AUTH_FAILED,
            ..
        }))
    ));
    assert_eq!(
        calls,
        vec![FrameKind::AUTH, FrameKind::ALLOCATE, FrameKind::AUTH]
    );
}

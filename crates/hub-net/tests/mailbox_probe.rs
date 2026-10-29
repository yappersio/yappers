//! Current signed service negotiation on isolated loopback routes; no signup or owner Auth.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        ids::StoreId,
        ops::{FrameKind, MailboxFrame},
        provisioning::Plan,
        replies::DescribeReply,
        service::Descriptor,
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::mailbox::{DESCRIPTOR_LIFETIME_MS, MailboxSigningKey};
use hub_net::{
    EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, MailboxProbeError, ProbeRequest,
    RelayChoice,
    mailbox::{
        MailboxHandler, MailboxService, ServiceError, ServiceRequest, ServiceResponse,
        SessionBinding,
    },
    mailbox_probe::{DescriptionError, StorePin},
    probe_mailbox,
};
use iroh::{EndpointAddr, SecretKey};
use std::{net::SocketAddr, time::Duration};

const NOW: u64 = 1_000_000;

struct Description(DescribeReply);
impl std::fmt::Debug for Description {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Description")
    }
}
impl MailboxService for Description {
    type Session = ();
    fn session(&self, _: SessionBinding) {}
    async fn handle(
        &self,
        _: &(),
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        let (frame, _, resources) = request.into_parts();
        let (receive, response) = resources.into_parts();
        if frame.kind != FrameKind::DESCRIBE {
            return Err(ServiceError::InvalidResponse);
        }
        let reply = MailboxFrame {
            kind: FrameKind::DESCRIBE_REPLY,
            request_id: frame.request_id,
            payload: BoundedBytes::new(
                encode_canonical_body(&self.0).map_err(|_| ServiceError::InvalidResponse)?,
            )
            .map_err(|_| ServiceError::InvalidResponse)?,
            ext: Default::default(),
        };
        drop(frame);
        let result = response.prepare(vec![reply]);
        drop(receive);
        result
    }
}

async fn server() -> (hub_net::HubRouter, StoreId, Ed25519PublicKey) {
    let endpoint = EndpointConfig::new(SecretKey::from_bytes(&[0x71; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let key = MailboxSigningKey::from_seed([77; 32].into());
    let store = StoreId::from_bytes([78; 16]);
    let (descriptor, introduction) = key
        .sign_service_description(
            Descriptor {
                store_id: store,
                endpoint: *endpoint.id().as_bytes(),
                service_key: key.public_key().into_bytes(),
                region: BoundedBytes::new(Vec::new()).unwrap(),
                relays: BoundedVec::new(Vec::new()).unwrap(),
                issued_at: NOW - 1000,
                expires_at: NOW - 1000 + DESCRIPTOR_LIFETIME_MS,
                optional_flags: 0,
                plan: CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
            BoundedBytes::new(Vec::new()).unwrap(),
        )
        .unwrap();
    let service = Description(DescribeReply {
        descriptor: CanonicalBytes::from_value(&descriptor).unwrap(),
        introduction: CanonicalBytes::from_value(&introduction).unwrap(),
        server_time_ms: Some(NOW),
        certificate: None,
        ext: Default::default(),
    });
    let router = HubRouterBuilder::new(endpoint)
        .accept_handler(HubProtocol::Mailbox, MailboxHandler::new(service))
        .unwrap()
        .spawn()
        .unwrap();
    (router, store, key.public_key())
}

#[tokio::test]
async fn a_mailbox_that_answers_is_reachable() {
    let (router, store, pin) = server().await;
    let took = probe_mailbox(
        ProbeRequest {
            trusted_relays: Default::default(),
            destination: router.endpoint().addr(),
            pin: StorePin::configured(store, pin),
            request_id: [1; 16],
            corrected_now_ms: NOW,
            timeout: Duration::from_secs(10),
        },
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
    )
    .await
    .expect("the pinned mailbox answers the probe");
    assert!(took.elapsed() < Duration::from_secs(10));
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_route_nothing_listens_on_is_unreachable() {
    let silent = EndpointAddr::new(SecretKey::from_bytes(&[0x72; 32]).public())
        .with_ip_addr(SocketAddr::from(([127, 0, 0, 1], 9)));
    let error = probe_mailbox(
        ProbeRequest {
            trusted_relays: Default::default(),
            destination: silent,
            pin: StorePin::configured(
                StoreId::from_bytes([78; 16]),
                MailboxSigningKey::from_seed([77; 32].into()).public_key(),
            ),
            request_id: [3; 16],
            corrected_now_ms: NOW,
            timeout: Duration::from_secs(2),
        },
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
    )
    .await
    .err()
    .expect("nothing answers on the route");
    assert!(
        matches!(
            error,
            MailboxProbeError::Timeout
                | MailboxProbeError::Exchange(hub_net::mailbox::ClientError::Connect(_))
        ),
        "{error}"
    );
}

#[tokio::test]
async fn a_valid_description_from_an_unpinned_service_is_refused() {
    let (router, store, _) = server().await;
    let wrong_pin = MailboxSigningKey::from_seed([99; 32].into()).public_key();
    let result = probe_mailbox(
        ProbeRequest {
            trusted_relays: Default::default(),
            destination: router.endpoint().addr(),
            pin: StorePin::configured(store, wrong_pin),
            request_id: [2; 16],
            corrected_now_ms: NOW,
            timeout: Duration::from_secs(10),
        },
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
    )
    .await;
    assert!(matches!(
        result,
        Err(MailboxProbeError::Description(DescriptionError::Signature(
            _
        )))
    ));
    router.shutdown().await.unwrap();
}

/// Coordinator-only public route exercise. Every identity/pin comes from explicit
/// deployment inputs; no retired operator route or contact-provided pin is used.
#[tokio::test]
#[ignore = "requires an explicitly configured current public mailbox"]
async fn the_operator_mailbox_answers_the_probe() {
    let id = std::env::var("HUB_TEST_MAILBOX_ID")
        .unwrap()
        .parse()
        .unwrap();
    let direct: SocketAddr = std::env::var("HUB_TEST_MAILBOX_ADDR")
        .unwrap()
        .parse()
        .unwrap();
    let store: [u8; 16] = data_encoding::HEXLOWER
        .decode(
            std::env::var("HUB_TEST_MAILBOX_STORE_ID")
                .unwrap()
                .as_bytes(),
        )
        .unwrap()
        .try_into()
        .unwrap();
    let pin: [u8; 32] = data_encoding::HEXLOWER
        .decode(
            std::env::var("HUB_TEST_MAILBOX_SERVICE_KEY")
                .unwrap()
                .as_bytes(),
        )
        .unwrap()
        .try_into()
        .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    probe_mailbox(
        ProbeRequest {
            trusted_relays: Default::default(),
            destination: EndpointAddr::new(id).with_ip_addr(direct),
            pin: StorePin::configured(
                StoreId::from_bytes(store),
                Ed25519PublicKey::from_bytes(pin),
            ),
            request_id: [4; 16],
            corrected_now_ms: now,
            timeout: Duration::from_secs(20),
        },
        EndpointMode::Public,
        &RelayChoice::Default,
    )
    .await
    .expect("the configured current mailbox answers the probe");
}

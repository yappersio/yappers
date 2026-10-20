//! The mailbox probe (test round 1, T39): a route that answers as a Hub
//! mailbox is reachable, one nothing listens on is not.

use std::{net::SocketAddr, time::Duration};

use hub_core::{
    mailbox::MailboxResolveResponse,
    wire::{MailboxOutcome, WireVersion},
};
use hub_net::{
    EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, MailboxPeer, MailboxProbeError,
    MailboxProtocolHandler, MailboxProtocolRequest, MailboxProtocolResponse,
    MailboxProtocolService, MailboxProtocolServiceError, RelayChoice, probe_mailbox,
};
use iroh::{EndpointAddr, SecretKey};

/// A mailbox that finds no account for any friend secret.
#[derive(Debug)]
struct ResolveNotFound;

impl MailboxProtocolService for ResolveNotFound {
    async fn handle(
        &self,
        _peer: MailboxPeer,
        request: MailboxProtocolRequest,
    ) -> Result<MailboxProtocolResponse, MailboxProtocolServiceError> {
        let MailboxProtocolRequest::Resolve { request_id, .. } = request else {
            return Err(MailboxProtocolServiceError::Rejected("wrong request"));
        };
        Ok(MailboxProtocolResponse::Resolve {
            request_id,
            response: MailboxResolveResponse {
                ext: Default::default(),
                version: WireVersion::new(),
                outcome: MailboxOutcome::NOT_FOUND,
                manifest_proof: None,
            },
            card: None,
            route: None,
        })
    }
}

#[tokio::test]
async fn a_mailbox_that_answers_is_reachable() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[0x71; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::Mailbox,
            MailboxProtocolHandler::new(ResolveNotFound),
        )
        .unwrap()
        .spawn()
        .unwrap();

    let took = probe_mailbox(
        router.endpoint().addr(),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        Duration::from_secs(10),
    )
    .await
    .expect("the mailbox answers the probe");
    assert!(took < Duration::from_secs(10));

    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_route_nothing_listens_on_is_unreachable() {
    let silent = EndpointAddr::new(SecretKey::from_bytes(&[0x72; 32]).public())
        .with_ip_addr(SocketAddr::from(([127, 0, 0, 1], 9)));

    let error = probe_mailbox(
        silent,
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        Duration::from_secs(2),
    )
    .await
    .expect_err("nothing answers on the route");
    assert!(matches!(error, MailboxProbeError::Unreachable), "{error}");
}

/// The project's own mailbox on its VPS, over the public internet and the
/// default relays. `HUB_TEST_MAILBOX_ID` and `HUB_TEST_MAILBOX_ADDR` point it
/// at another mailbox; the defaults are the bundled route file's
/// (`apps/desktop/src-tauri/operator/operator-mailbox.json`).
#[tokio::test]
#[ignore = "requires the project's public mailbox"]
async fn the_operator_mailbox_answers_the_probe() {
    let id: iroh::PublicKey = std::env::var("HUB_TEST_MAILBOX_ID")
        .unwrap_or_else(|_| {
            "abd141685abefc435267567209e68cda473515dc23c0445d4c25ceb7b81ce332".to_owned()
        })
        .parse()
        .unwrap();
    let direct: SocketAddr = std::env::var("HUB_TEST_MAILBOX_ADDR")
        .unwrap_or_else(|_| "203.0.113.10:7843".to_owned())
        .parse()
        .unwrap();
    let relay: iroh::RelayUrl = "https://eu-1.relay.yappers.io/".parse().unwrap();

    let took = probe_mailbox(
        EndpointAddr::new(id)
            .with_ip_addr(direct)
            .with_relay_url(relay),
        EndpointMode::Public,
        &RelayChoice::Default,
        Duration::from_secs(20),
    )
    .await
    .expect("the operator's mailbox answers the probe");
    println!("the operator's mailbox answered the probe in {took:?}");
}

#![cfg(windows)]
//! Swarm run 2026-12-06 (busy, seed 14, `--path-mode relay`): the relay path mode binds a
//! public account endpoint relay-only, with no socket, while the account network kept
//! reasoning as public. Its transport readiness then found no bound socket, and every pairing
//! approval failed as `NetworkNotReady(Unbound)` before it dialled anything. Its own binary:
//! the path mode is process-wide.

use std::{sync::Arc, time::Duration};

use hub_app::{
    AccountNetworkSupervisor, AccountNetworkTransportReadinessError, HubApp, InitialVaultProtector,
};
use hub_net::{
    CustomRelays, EndpointConfig, EndpointMode, RelayChoice,
    swarm_hooks::{PathMode, set_path_mode},
};

#[tokio::test]
async fn a_public_network_bound_relay_only_waits_for_its_relay_instead_of_refusing_as_unbound() {
    set_path_mode(PathMode::Relay);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    // A loopback relay nothing serves: the endpoint has a relay to wait for, never a socket.
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let relays =
        RelayChoice::Custom(CustomRelays::parse(&[format!("http://127.0.0.1:{port}/")]).unwrap());
    EndpointConfig::with_local_test_network(Some(relays), async {
        let network = tokio::time::timeout(
            Duration::from_secs(30),
            AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::Public),
        )
        .await
        .expect("the account network starts")
        .expect("the account network starts");
        let readiness = network
            .wait_transport_ready(Duration::from_millis(300))
            .await;
        assert!(
            matches!(
                readiness,
                Err(AccountNetworkTransportReadinessError::Timeout)
            ),
            "a relay-only endpoint waits for its relay: {readiness:?}"
        );
        network.shutdown().await.unwrap();
    })
    .await;
}

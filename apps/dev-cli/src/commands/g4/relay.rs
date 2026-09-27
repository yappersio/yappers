//! The kit's own relay for the controllable G4 cases (forced relay through
//! our relay, relay outage and restart) and the loopback forwarder that
//! reaches it from another machine of the same LAN.
//!
//! The relay serves plain HTTP. The product accepts a plain HTTP relay only
//! on a loopback address (`hub_net::CustomRelays::parse`), and that rule
//! stays: the machine running the relay names it at `127.0.0.1`, and every
//! other machine runs a [`Forwarder`] on the same loopback port to the
//! relay's LAN address, so both sides name, advertise and dial the same
//! `http://127.0.0.1:<port>` URL. No trust setting changes anywhere.

use std::{net::SocketAddr, time::Duration};

use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use tokio::{
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};

use super::{G4Error, scenario::forwarded_relay_url};

/// Bound on one forwarded connection's dial to the relay.
const FORWARD_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Pause after a failed accept, so a persistent failure never spins.
const ACCEPT_RETRY_PAUSE: Duration = Duration::from_millis(200);

/// Runs a plain HTTP relay on `bind` until Ctrl+C or `duration` passes.
pub async fn run_relay(bind: SocketAddr, duration: Duration) -> Result<(), G4Error> {
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new(bind));
    let server = Server::spawn(config)
        .await
        .map_err(|error| format!("cannot start the relay on {bind}: {error}"))?;
    let address = server
        .http_addr()
        .ok_or("the relay did not report its HTTP address")?;
    println!("relay_bind={address}");
    println!(
        "relay_url_on_this_machine={}",
        forwarded_relay_url(address.port())
    );
    println!(
        "other machines: g4 host|join --relay-via <this machine's LAN address>:{}",
        address.port()
    );
    println!("relay_running_for_s={}", duration.as_secs());
    tokio::select! {
        result = tokio::signal::ctrl_c() => result?,
        () = tokio::time::sleep(duration) => {}
    }
    server
        .shutdown()
        .await
        .map_err(|error| format!("the relay did not stop cleanly: {error}"))?;
    println!("relay_stopped");
    Ok(())
}

/// A loopback listener on the relay's port that forwards every connection
/// to the relay on another machine. Dropping it stops the listener and
/// every forwarded connection.
pub struct Forwarder {
    task: JoinHandle<()>,
}

impl Forwarder {
    pub async fn start(target: SocketAddr) -> Result<Self, G4Error> {
        let listener = TcpListener::bind(("127.0.0.1", target.port()))
            .await
            .map_err(|error| {
                format!(
                    "cannot listen on 127.0.0.1:{} for the relay forwarder: {error}",
                    target.port()
                )
            })?;
        let task = tokio::spawn(forward_connections(listener, target));
        Ok(Self { task })
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Accepts until aborted; the connections live in a set the abort drops.
async fn forward_connections(listener: TcpListener, target: SocketAddr) {
    let mut connections = JoinSet::new();
    loop {
        match listener.accept().await {
            Ok((inbound, _)) => {
                connections.spawn(forward_one(inbound, target));
            }
            Err(_) => tokio::time::sleep(ACCEPT_RETRY_PAUSE).await,
        }
        while connections.try_join_next().is_some() {}
    }
}

async fn forward_one(mut inbound: TcpStream, target: SocketAddr) {
    let Ok(Ok(mut outbound)) =
        tokio::time::timeout(FORWARD_CONNECT_TIMEOUT, TcpStream::connect(target)).await
    else {
        return;
    };
    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
}

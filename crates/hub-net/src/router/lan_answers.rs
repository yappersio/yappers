//! Whether this device's answers reach the local network.
//!
//! A dialer sends its first packets over every path it knows, so on one LAN the direct copy
//! arrives before the relayed one, and the handshake is answered where that copy came from.
//! macOS drops every packet to the LAN of an app without the Local Network permission, while
//! it still lets the dialer's packets in; a firewall may do the same. The answer is then lost,
//! the relayed copy only joins the handshake already stuck, and the dialer waits in vain: a
//! call from a friend on the same network did not ring (0.0.5).
//!
//! Once a handshake from the LAN stayed unanswered, a new one is therefore left to its relayed
//! copy: the direct one is ignored, and iroh moves the connection onto the LAN afterwards
//! where that works. A dialer without a relay is not shut out: when no relayed attempt follows,
//! the direct one it repeats is taken.

use std::{
    collections::HashMap,
    future::Future,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use iroh::endpoint::{Connection, IncomingAddr};
use tokio::time::timeout;

/// How long a handshake from the LAN, a matter of milliseconds, may take before this device's
/// answers count as lost.
const UNANSWERED_AFTER: Duration = Duration::from_secs(1);
/// How long the relayed copy of an ignored attempt may take. Below QUIC's first repeat of an
/// unanswered packet (about a second), which is then taken if none came.
const RELAYED_COPY_GRACE: Duration = Duration::from_millis(700);
/// How long an ignored attempt is remembered for its repeat.
const DEFERRED_TTL: Duration = Duration::from_secs(10);
const MAX_DEFERRED: usize = 256;
/// When a connection accepted over the relay is looked at again: by then it moved onto the LAN
/// if this device's packets get there.
const RECHECK_AFTER: Duration = Duration::from_secs(5);

/// One router's knowledge of whether its answers reach the LAN; clones share it.
#[derive(Clone, Debug, Default)]
pub(super) struct LanAnswers {
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    lost: bool,
    /// The first ignored attempt of each address.
    deferred: HashMap<IpAddr, Instant>,
    last_relayed: Option<Instant>,
    /// Tests: loopback stands in for the LAN.
    loopback_is_lan: bool,
}

impl State {
    fn is_lan(&self, ip: IpAddr) -> bool {
        crate::is_private_lan_address(ip) || (self.loopback_is_lan && ip.is_loopback())
    }

    fn leaves_to_relay(&mut self, now: Instant, ip: IpAddr) -> bool {
        if !self.lost || !self.is_lan(ip) {
            return false;
        }
        if let Some(first) = self.deferred.get(&ip).copied() {
            let age = now.saturating_duration_since(first);
            if age < RELAYED_COPY_GRACE {
                return true;
            }
            let relayed = self.last_relayed.is_some_and(|at| at >= first);
            if !relayed && age < DEFERRED_TTL {
                self.deferred.remove(&ip);
                return false;
            }
        }
        if self.deferred.len() >= MAX_DEFERRED {
            self.deferred
                .retain(|_, first| now.saturating_duration_since(*first) < DEFERRED_TTL);
            if self.deferred.len() >= MAX_DEFERRED {
                return false;
            }
        }
        self.deferred.insert(ip, now);
        true
    }
}

impl LanAnswers {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    #[cfg(test)]
    pub(super) fn count_loopback_as_lan(&self) {
        self.state().loopback_is_lan = true;
    }

    #[cfg(test)]
    pub(super) fn are_lost(&self) -> bool {
        self.state().lost
    }

    /// Whether the attempt from `remote` is to be ignored, for its relayed copy to be answered.
    pub(super) fn leaves_to_relay(&self, now: Instant, remote: &IncomingAddr) -> bool {
        let mut state = self.state();
        match remote {
            IncomingAddr::Ip(address) => state.leaves_to_relay(now, address.ip()),
            IncomingAddr::Relay { .. } => {
                state.last_relayed = Some(now);
                false
            }
            _ => false,
        }
    }

    /// Runs the rest of an inbound `handshake` from `remote` and learns from it.
    pub(super) async fn learn_from<E>(
        &self,
        remote: IncomingAddr,
        handshake: impl Future<Output = Result<Connection, E>>,
    ) -> Result<Connection, E> {
        let from_lan =
            matches!(&remote, IncomingAddr::Ip(address) if self.state().is_lan(address.ip()));
        if !from_lan {
            let connection = handshake.await?;
            self.recheck(&connection);
            return Ok(connection);
        }
        tokio::pin!(handshake);
        if let Ok(finished) = timeout(UNANSWERED_AFTER, &mut handshake).await {
            if finished.is_ok() {
                self.note(false);
            }
            return finished;
        }
        self.note(true);
        handshake.await
    }

    fn note(&self, lost: bool) {
        let mut state = self.state();
        if state.lost != lost {
            state.lost = lost;
            state.deferred.clear();
            tracing::info!(
                lost,
                "hub router: whether answers to the local network are lost changed"
            );
        }
    }

    /// While answers count as lost: a relayed connection that moved onto the LAN shows they
    /// arrive again (the permission was given).
    fn recheck(&self, connection: &Connection) {
        if !self.state().lost {
            return;
        }
        let answers = self.clone();
        let connection = connection.weak_handle();
        tokio::spawn(async move {
            tokio::time::sleep(RECHECK_AFTER).await;
            let direct_ip = connection
                .upgrade()
                .and_then(|connection| crate::resources::selected_transport(&connection).direct_ip);
            if direct_ip.is_some_and(|ip| answers.state().is_lan(ip)) {
                answers.note(false);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use iroh::{
        Endpoint, EndpointAddr, RelayMode, SecretKey, TransportAddr, endpoint::presets,
        test_utils::run_relay_server, tls::CaTlsConfig,
    };
    use tokio::net::UdpSocket;

    use super::*;
    use crate::{HubConnection, HubProtocol, HubProtocolHandler, HubRouterBuilder};

    const LAN: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 1, 7));

    #[test]
    fn a_lan_attempt_waits_for_its_relayed_copy_only_while_answers_are_lost() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut state = State::default();
        assert!(!state.leaves_to_relay(at(0), LAN), "answers arrive");
        state.lost = true;
        assert!(state.leaves_to_relay(at(0), LAN));
        assert!(state.leaves_to_relay(at(1), LAN), "its second packet");
        state.last_relayed = Some(at(40));
        assert!(
            state.leaves_to_relay(at(3_000), LAN),
            "a later dial waits for its own relayed copy"
        );
        assert!(
            !state.leaves_to_relay(at(4_000), LAN),
            "no relayed copy came: the repeated direct one is taken"
        );
        let public = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 7));
        assert!(!state.leaves_to_relay(at(5_000), public));
    }

    #[test]
    fn the_ignored_attempts_are_bounded() {
        let now = Instant::now();
        let mut state = State {
            lost: true,
            ..State::default()
        };
        for index in 0..MAX_DEFERRED {
            let [high, low] = u16::try_from(index).unwrap().to_be_bytes();
            assert!(state.leaves_to_relay(now, IpAddr::from([10, 0, high, low])));
        }
        assert!(!state.leaves_to_relay(now, LAN));
        assert_eq!(state.deferred.len(), MAX_DEFERRED);
        assert!(state.leaves_to_relay(now + DEFERRED_TTL, LAN));
    }

    #[derive(Debug)]
    struct Hold;

    impl HubProtocolHandler for Hold {
        async fn accept(
            &self,
            connection: HubConnection,
        ) -> Result<(), iroh::protocol::AcceptError> {
            while !connection.is_closed() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Ok(())
        }
    }

    async fn endpoint(key: u8, map: &iroh::RelayMap) -> Endpoint {
        Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&[key; 32]))
            .relay_mode(RelayMode::Custom(map.clone()))
            .ca_tls_config(CaTlsConfig::insecure_skip_verify())
            .bind()
            .await
            .unwrap()
    }

    /// Passes what reaches it on to `listener` and swallows the answers, as macOS does to an
    /// app without the Local Network permission.
    async fn one_way_lan(listener: std::net::SocketAddr) -> std::net::SocketAddr {
        let inbound = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let outbound = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = inbound.local_addr().unwrap();
        tokio::spawn(async move {
            let mut packet = vec![0; 65_536];
            while let Ok((length, _)) = inbound.recv_from(&mut packet).await {
                let _ = outbound.send_to(&packet[..length], listener).await;
            }
        });
        address
    }

    /// 0.0.5: a friend's call on the same network did not ring on a Mac without the Local
    /// Network permission. The first handshake shows the answers are lost; the next dials
    /// complete over the relay at once.
    #[tokio::test]
    async fn a_peer_on_the_lan_is_answered_over_the_relay_once_answers_are_lost() {
        let (map, relay, relay_server) = run_relay_server().await.expect("start a test relay");
        let listener = endpoint(0xa1, &map).await;
        timeout(Duration::from_secs(20), listener.online())
            .await
            .expect("the listener reaches its relay");
        let port = listener
            .bound_sockets()
            .into_iter()
            .find(std::net::SocketAddr::is_ipv4)
            .unwrap()
            .port();
        let lan = one_way_lan(([127, 0, 0, 1], port).into()).await;
        let builder = HubRouterBuilder::new(listener.clone());
        let answers = builder.lan_answers.clone();
        answers.count_loopback_as_lan();
        let router = builder
            .accept_handler(HubProtocol::FriendPacket, Hold)
            .unwrap()
            .spawn()
            .unwrap();
        let address = EndpointAddr::from_parts(
            listener.id(),
            [TransportAddr::Relay(relay), TransportAddr::Ip(lan)],
        );

        // Each dial is a device's first: no path is known to work yet.
        let mut took = Vec::new();
        for key in 0xb1..0xb5 {
            let dialer = endpoint(key, &map).await;
            timeout(Duration::from_secs(20), dialer.online())
                .await
                .expect("the dialer reaches its relay");
            let start = Instant::now();
            let connected = timeout(
                Duration::from_secs(3),
                dialer.connect(address.clone(), HubProtocol::FriendPacket.alpn()),
            )
            .await;
            took.push((
                matches!(connected, Ok(Ok(_))).then(|| start.elapsed()),
                answers.are_lost(),
            ));
            drop(connected);
            dialer.close().await;
        }
        assert!(took[0].1, "the first handshake shows the loss: {took:?}");
        for (connected, _) in &took[1..] {
            assert!(
                connected.is_some_and(|elapsed| elapsed < Duration::from_secs(1)),
                "answered over the relay at once: {took:?}"
            );
        }
        router.shutdown().await.unwrap();
        relay_server.shutdown().await.expect("stop the test relay");
    }

    /// Without a relay there is no copy to wait for: a LAN peer still connects, and its answered
    /// handshake shows the answers arrive again.
    #[tokio::test]
    async fn a_lan_peer_without_a_relay_still_connects() {
        let bind = || Endpoint::bind(presets::Minimal);
        let listener = bind().await.unwrap();
        let builder = HubRouterBuilder::new(listener.clone());
        let answers = builder.lan_answers.clone();
        answers.count_loopback_as_lan();
        answers.note(true);
        let router = builder
            .accept_handler(HubProtocol::FriendPacket, Hold)
            .unwrap()
            .spawn()
            .unwrap();
        let port = listener
            .bound_sockets()
            .into_iter()
            .find(std::net::SocketAddr::is_ipv4)
            .unwrap()
            .port();
        let address = EndpointAddr::from_parts(
            listener.id(),
            [TransportAddr::Ip(([127, 0, 0, 1], port).into())],
        );
        let dialer = bind().await.unwrap();
        let connection = timeout(
            Duration::from_secs(5),
            dialer.connect(address, HubProtocol::FriendPacket.alpn()),
        )
        .await
        .expect("the repeated direct attempt is taken")
        .unwrap();
        timeout(Duration::from_secs(5), async {
            while answers.are_lost() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("an answered LAN handshake clears the loss");
        drop(connection);
        dialer.close().await;
        router.shutdown().await.unwrap();
    }
}

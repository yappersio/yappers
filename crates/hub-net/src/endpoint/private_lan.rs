//! Privacy mode's direct paths on the local network (owner decision 2026-11-13: "a peer
//! learns at most a private address").
//!
//! A [`super::EndpointMode::RelayOnly`] endpoint binds a UDP socket on each private
//! interface address alone ([`lan_bindings`]): RFC 1918 and 169.254.0.0/16 for IPv4,
//! fc00::/7 and fe80::/10 (on its interface's scope) for IPv6. None of them is a default
//! route, so iroh drops whatever it would send to an address outside their networks: no
//! relay's QUIC address discovery reaches out, no public reflexive address is ever learned,
//! and port mapping is off ([`super::portmapper_for`]). The direct addresses iroh hands
//! every peer over the relay are therefore the private ones only, and two devices on one
//! LAN find their direct path from them; a peer anywhere else only ever reaches this device
//! through the relay. Published address records stay relay-only, as in every mode.
//!
//! The sockets are fixed at bind. [`PrivateLanWatch`] follows the interfaces and reports
//! when the private addresses change, so the owner of a privacy endpoint binds it again.

use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

use iroh::Watcher as _;
use netwatch::{
    interfaces::IpNet,
    netmon::{Monitor, State},
};

/// One private interface address a privacy-mode endpoint binds, with its network's prefix
/// length and, for an IPv6 link-local address, its interface's scope id (0 otherwise).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LanBinding {
    pub address: IpAddr,
    pub prefix_len: u8,
    pub scope_id: u32,
}

/// Whether `address` is one privacy mode may hand a peer: private (RFC 1918, fc00::/7) or
/// link-local (169.254.0.0/16, fe80::/10). Never public, loopback or anything special.
#[must_use]
pub fn is_private_lan_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => private_v4(address),
        IpAddr::V6(address) => match address.to_ipv4_mapped() {
            Some(mapped) => private_v4(mapped),
            None => unique_local_v6(address) || address.is_unicast_link_local(),
        },
    }
}

fn private_v4(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local()
}

fn unique_local_v6(address: Ipv6Addr) -> bool {
    (address.segments()[0] & 0xfe00) == 0xfc00
}

/// Whether an IPv4 interface prefix stays inside the private block its address belongs to:
/// `10/8`, `172.16/12`, `192.168/16` or `169.254/16`. A shorter prefix such as `/0` would
/// contain public destinations and let a privacy-mode socket route beyond the LAN.
fn private_v4_prefix_holds_only_private(address: Ipv4Addr, prefix_len: u8) -> bool {
    let minimum = if address.is_link_local() {
        16
    } else if address.octets()[0] == 10 {
        8
    } else if address.octets()[0] == 172 && (16..=31).contains(&address.octets()[1]) {
        12
    } else if address.octets()[0] == 192 && address.octets()[1] == 168 {
        16
    } else {
        return false;
    };
    prefix_len >= minimum && prefix_len <= 32
}

/// Whether an IPv6 interface prefix stays inside `fc00::/7` or `fe80::/10`.
fn private_v6_prefix_holds_only_private(address: Ipv6Addr, prefix_len: u8) -> bool {
    let minimum = if unique_local_v6(address) {
        7
    } else if address.is_unicast_link_local() {
        10
    } else {
        return false;
    };
    prefix_len >= minimum && prefix_len <= 128
}

/// Whether an IPv6 address's interface id is a modified EUI-64 (`ff:fe` in its middle), which
/// carries the interface's hardware (MAC) address.
fn eui64_interface_id(address: Ipv6Addr) -> bool {
    let octets = address.octets();
    octets[11] == 0xff && octets[12] == 0xfe
}

/// Of `addresses`, interface addresses with their prefix lengths and scope ids, the ones
/// privacy mode binds: private and link-local, an IPv6 link-local one only on its scope.
///
/// 0.0.3 review P3: every peer, strangers included, learns the bound addresses. An IPv6
/// address whose interface id is an EUI-64 names the device's hardware, and a unique local
/// address carries a site id that stays the same across networks, so neither is bound: an
/// EUI-64 one never, a unique local one only where no private IPv4 address serves the LAN.
pub(crate) fn lan_bindings(
    addresses: impl IntoIterator<Item = (IpAddr, u8, u32)>,
) -> BTreeSet<LanBinding> {
    let candidates: Vec<(IpAddr, u8, u32)> = addresses
        .into_iter()
        .filter(|(address, prefix_len, scope_id)| {
            let bindable = match address {
                IpAddr::V4(v4) => private_v4_prefix_holds_only_private(*v4, *prefix_len),
                IpAddr::V6(v6) => {
                    private_v6_prefix_holds_only_private(*v6, *prefix_len)
                        && (!v6.is_unicast_link_local() || *scope_id != 0)
                        && !eui64_interface_id(*v6)
                }
            };
            bindable && is_private_lan_address(*address)
        })
        .collect();
    let has_private_v4 = candidates.iter().any(|(address, _, _)| address.is_ipv4());
    candidates
        .into_iter()
        .filter(|(address, _, _)| match address {
            IpAddr::V6(v6) => !(has_private_v4 && unique_local_v6(*v6)),
            IpAddr::V4(_) => true,
        })
        .map(|(address, prefix_len, scope_id)| LanBinding {
            address,
            prefix_len,
            scope_id: if address.is_ipv6() { scope_id } else { 0 },
        })
        .collect()
}

/// The private addresses of `state`'s interfaces that are up.
fn bindings_of(state: &State) -> BTreeSet<LanBinding> {
    lan_bindings(
        state
            .interfaces
            .values()
            .filter(|interface| interface.is_up())
            .flat_map(|interface| interface.addrs())
            .map(|network| match network {
                IpNet::V4(net) => (IpAddr::V4(net.addr()), net.prefix_len(), 0),
                IpNet::V6 { net, scope_id, .. } => {
                    (IpAddr::V6(net.addr()), net.prefix_len(), scope_id)
                }
            }),
    )
}

/// This device's private interface addresses now.
pub(crate) async fn current_lan_bindings() -> BTreeSet<LanBinding> {
    bindings_of(&State::new().await)
}

/// Follows the device's interfaces (`netwatch`'s monitor) and reports each change of its
/// private addresses, the ones a privacy-mode endpoint binds.
pub struct PrivateLanWatch {
    monitor: Monitor,
    current: BTreeSet<LanBinding>,
}

impl PrivateLanWatch {
    /// Starts following the interfaces; `None` when the system offers no monitor.
    pub async fn start() -> Option<Self> {
        let monitor = match Monitor::new().await {
            Ok(monitor) => monitor,
            Err(error) => {
                tracing::warn!(%error, "the network monitor did not start; privacy mode will not follow LAN changes");
                return None;
            }
        };
        let current = bindings_of(&monitor.interface_state().get());
        Some(Self { monitor, current })
    }

    /// Waits until the private addresses differ from the last ones seen and returns the new
    /// ones; `None` once the monitor stopped.
    pub async fn changed(&mut self) -> Option<BTreeSet<LanBinding>> {
        let mut states = self.monitor.interface_state();
        let mut state = states.get();
        loop {
            let next = bindings_of(&state);
            if next != self.current {
                self.current.clone_from(&next);
                return Some(next);
            }
            state = states.updated().await.ok()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn privacy_mode_shares_private_and_link_local_addresses_only() {
        for private in [
            "10.1.2.3",
            "172.16.0.9",
            "172.31.255.1",
            "192.168.1.20",
            "169.254.7.7",
            "fd12:3456::1",
            "fc00::5",
            "fe80::1",
            "::ffff:192.168.0.4",
        ] {
            assert!(is_private_lan_address(ip(private)), "{private} is private");
        }
        for not_private in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "2001:4860::8888",
            "::1",
            "::",
            "ff02::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(
                !is_private_lan_address(ip(not_private)),
                "{not_private} is not private"
            );
        }
    }

    #[test]
    fn privacy_mode_binds_private_interface_addresses_alone() {
        let bound = lan_bindings([
            (ip("192.168.1.20"), 24, 0),
            (ip("10.0.0.5"), 8, 0),
            (ip("169.254.3.3"), 16, 0),
            (ip("fd00::20"), 64, 0),
            (ip("fe80::20"), 64, 7),
            (ip("fe80::21"), 64, 0),
            (ip("2001:db8:1::20"), 64, 0),
            (ip("2a00:1450::20"), 64, 0),
            (ip("203.0.113.9"), 24, 0),
            (ip("127.0.0.1"), 8, 0),
            (ip("192.168.2.1"), 33, 0),
            (ip("10.0.0.2"), 0, 0),
            (ip("192.168.2.1"), 1, 0),
            (ip("fd00::20"), 0, 0),
            (ip("fe80::20"), 1, 7),
        ]);
        let addresses: Vec<IpAddr> = bound.iter().map(|binding| binding.address).collect();
        assert_eq!(
            addresses,
            vec![
                ip("10.0.0.5"),
                ip("169.254.3.3"),
                ip("192.168.1.20"),
                // P3: no unique local address beside a private IPv4 one.
                ip("fe80::20"),
            ]
        );
        assert!(
            bound
                .iter()
                .any(|binding| binding.address == ip("fe80::20") && binding.scope_id == 7),
            "a link-local address binds on its interface's scope"
        );
        assert!(
            bound
                .iter()
                .any(|binding| binding.address == ip("192.168.1.20") && binding.prefix_len == 24)
        );
    }

    /// 0.0.3 review P3: an EUI-64 interface id carries the MAC address and a unique local
    /// address a stable site id; strangers learn every bound address.
    #[test]
    fn privacy_mode_never_binds_a_hardware_derived_or_site_stable_ipv6_beside_ipv4() {
        let bound: Vec<IpAddr> = lan_bindings([
            (ip("192.168.1.20"), 24, 0),
            (ip("fd12:3456::1"), 64, 0),
            (ip("fe80::21a:2bff:fe3c:4d5e"), 64, 7),
            (ip("fe80::9c41:7e2a:1b3d:5f60"), 64, 7),
        ])
        .iter()
        .map(|binding| binding.address)
        .collect();
        assert_eq!(
            bound,
            vec![ip("192.168.1.20"), ip("fe80::9c41:7e2a:1b3d:5f60")],
            "a privacy (random) link-local id binds; EUI-64 and the ULA beside IPv4 do not"
        );
        let v6_only: Vec<IpAddr> = lan_bindings([
            (ip("fd12:3456::1"), 64, 0),
            (ip("fd12:3456::21a:2bff:fe3c:4d5e"), 64, 0),
        ])
        .iter()
        .map(|binding| binding.address)
        .collect();
        assert_eq!(
            v6_only,
            vec![ip("fd12:3456::1")],
            "with no private IPv4 a ULA still serves the LAN, but never an EUI-64 one"
        );
    }
}

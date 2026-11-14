//! Which addresses a device dials, or fetches from, without the user asking.
//!
//! [`is_public_address`] is the one check of an IP address every such path makes: the desktop's
//! link image fetch (test round 1, T16) and an invite card's automatic join preview (M-06). It
//! refuses every address that reaches this device's own machine or network, or nowhere: a
//! message from a stranger must not make the device probe its LAN, nor show the stranger it
//! tried.
//!
//! M-06: an invite card in a message previews its Space by dialing the device its link names, at
//! the addresses the link carries, which the link's author chose. With nobody asking
//! ([`may_dial_unasked`]), the device dials only when every direct address is public and every
//! relay is one its user chose ([`crate::relays::is_chosen_relay`]); otherwise the card waits for
//! a click. A dial the user asked for still never goes to an address that is not public
//! ([`without_private_addresses`]).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use iroh::{EndpointAddr, RelayUrl, TransportAddr};

/// Whether `address` is one a device may reach on a stranger's word: none that is
/// unspecified, loopback, private, link-local, shared (100.64.0.0/10), documentation,
/// benchmarking, multicast, broadcast or reserved. IPv6 must be global unicast outside the
/// transition and documentation prefixes (section 6.4), and IPv4 inside IPv6 (mapped, or
/// 64:ff9b::/96) is judged as IPv4.
#[must_use]
pub fn is_public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_ipv4(address),
        IpAddr::V6(address) => match address.to_ipv4_mapped() {
            Some(mapped) => is_public_ipv4(mapped),
            None => is_public_ipv6(address),
        },
    }
}

fn is_public_ipv4(address: Ipv4Addr) -> bool {
    let [first, second, third, _] = address.octets();
    let special = address.is_unspecified()
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_broadcast()
        || address.is_documentation()
        || address.is_multicast()
        || first == 0
        || (first == 100 && (64..128).contains(&second))
        || (first == 192 && second == 0 && third == 0)
        || (first == 198 && (second == 18 || second == 19))
        || first >= 240;
    !special
}

fn is_public_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    // 64:ff9b::/96 translates to the IPv4 address in its last 32 bits.
    if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [.., high, low] = segments;
        return is_public_ipv4(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)));
    }
    // Only global unicast (2000::/3) is public. That leaves out unspecified,
    // loopback, IPv4-compatible, discard (100::/64), local-use NAT64
    // (64:ff9b:1::/48), SRv6 (5f00::/16), unique-local, link-local, site-local
    // and multicast. Inside 2000::/3, the IETF protocol block (2001::/23, with
    // Teredo 2001::/32 and benchmarking), 6to4 (2002::/16, which wraps any IPv4
    // address) and documentation (2001:db8::/32, 3fff::/20) are not public.
    let [first, second, ..] = segments;
    let special = (first & 0xe000) != 0x2000
        || (first == 0x2001 && second < 0x0200)
        || (first == 0x2001 && second == 0x0db8)
        || first == 0x2002
        || (first == 0x3fff && second < 0x1000);
    !special
}

/// Whether `address` is one a privacy-mode device may offer or accept on a direct path
/// (owner decision 2026-11-13): IPv4 10/8, 172.16/12, 192.168/16 and 169.254/16; IPv6
/// fc00::/7 and fe80::/10. Loopback and every other address stay off a privacy-mode direct
/// path. An IPv4-mapped IPv6 address is judged as its IPv4 address.
#[must_use]
pub fn is_private_network_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => address.is_private() || address.is_link_local(),
        IpAddr::V6(address) => match address.to_ipv4_mapped() {
            Some(mapped) => is_private_network_address(IpAddr::V4(mapped)),
            None => {
                let first = address.segments()[0];
                (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
            }
        },
    }
}

/// `remote` as a privacy-mode device may use it: its relays stay, and only direct addresses
/// in [`is_private_network_address`]'s ranges do.
#[must_use]
pub fn for_private_network(mut remote: EndpointAddr) -> EndpointAddr {
    remote.addrs.retain(|address| match address {
        TransportAddr::Ip(socket) => is_private_network_address(socket.ip()),
        TransportAddr::Relay(_) => true,
        _ => false,
    });
    remote
}

/// M-06: whether `remote`, as a stranger named it, may be dialed with nobody asking: it names
/// some address, every direct address is public ([`is_public_address`]) and every relay passes
/// `relay_allowed`. A custom transport address never does.
#[must_use]
pub fn may_dial_unasked(remote: &EndpointAddr, relay_allowed: impl Fn(&RelayUrl) -> bool) -> bool {
    !remote.addrs.is_empty()
        && remote.addrs.iter().all(|address| match address {
            TransportAddr::Ip(socket) => is_public_address(socket.ip()),
            TransportAddr::Relay(relay) => relay_allowed(relay),
            _ => false,
        })
}

/// M-06: `remote` without the direct addresses that are not public, nor custom transport
/// addresses: what a dial the user asked for may use. Its relays stay.
#[must_use]
pub fn without_private_addresses(mut remote: EndpointAddr) -> EndpointAddr {
    remote.addrs.retain(|address| match address {
        TransportAddr::Ip(socket) => is_public_address(socket.ip()),
        TransportAddr::Relay(_) => true,
        _ => false,
    });
    remote
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, SocketAddr};

    use iroh::SecretKey;

    use super::*;

    fn remote() -> EndpointAddr {
        EndpointAddr::new(SecretKey::from_bytes(&[0x51; 32]).public())
    }

    fn socket(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    fn relay(text: &str) -> RelayUrl {
        text.parse().unwrap()
    }

    #[test]
    fn public_addresses_are_told_from_private_ones() {
        for public in [
            "93.184.216.34",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "2a00:1450:4001::1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
        ] {
            let address: IpAddr = public.parse().unwrap();
            assert!(is_public_address(address), "{public}");
        }
        for private in [
            "0.0.0.0",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.0.1",
            "169.254.1.1",
            "100.64.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            // Transition and other non-global IPv6 prefixes (section 6.4).
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
            "2001::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2001:2::1",
            "2001:1ff::1",
            "64:ff9b:1::a00:1",
            "64:ff9b:1::808:808",
            "100::1",
            "3fff::1",
            "3fff:fff::1",
            "5f00::1",
            "4000::1",
        ] {
            let address: IpAddr = private.parse().unwrap();
            assert!(!is_public_address(address), "{private}");
        }
    }

    #[test]
    fn an_unasked_dial_takes_public_addresses_and_allowed_relays_alone() {
        let ours = relay("https://ours.example.org");
        let allowed = |candidate: &RelayUrl| *candidate == ours;
        let public = remote()
            .with_ip_addr(socket("1.1.1.1:4433"))
            .with_ip_addr(socket("[2606:4700::1111]:4433"))
            .with_relay_url(ours.clone());
        assert!(may_dial_unasked(&public, allowed));
        assert!(!may_dial_unasked(&remote(), allowed), "no address at all");
        for private in [
            "127.0.0.1:4433",
            "10.0.0.2:4433",
            "192.168.1.20:4433",
            "169.254.1.1:4433",
            "100.64.0.1:4433",
            "[::1]:4433",
            "[fd00::1]:4433",
            "[fe80::1]:4433",
            "[::ffff:192.168.1.1]:4433",
        ] {
            let named = public.clone().with_ip_addr(socket(private));
            assert!(!may_dial_unasked(&named, allowed), "{private}");
        }
        let stranger = public
            .clone()
            .with_relay_url(relay("https://theirs.example.org"));
        assert!(!may_dial_unasked(&stranger, allowed));
    }

    #[test]
    fn privacy_mode_keeps_private_range_candidates_and_drops_public_ones() {
        for private in [
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "169.254.1.1",
            "[fc00::1]",
            "[fd12:3456::1]",
            "[fe80::1]",
        ] {
            let address: IpAddr = private.trim_matches(['[', ']']).parse().unwrap();
            assert!(is_private_network_address(address), "{private}");
        }
        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "100.64.0.1",
            "127.0.0.1",
            "::1",
            "[2001:4860:4860::8888]",
        ] {
            let address: IpAddr = public.trim_matches(['[', ']']).parse().unwrap();
            assert!(!is_private_network_address(address), "{public}");
        }

        let relay = relay("https://ours.example.org");
        let private = socket("192.168.1.20:4433");
        let public = socket("1.1.1.1:4433");
        let named = remote()
            .with_ip_addr(private)
            .with_ip_addr(public)
            .with_relay_url(relay.clone());
        assert_eq!(
            for_private_network(named),
            remote().with_ip_addr(private).with_relay_url(relay)
        );
    }

    #[test]
    fn an_asked_dial_keeps_public_addresses_and_relays() {
        let theirs = relay("https://theirs.example.org");
        let named = remote()
            .with_ip_addr(socket("1.1.1.1:4433"))
            .with_ip_addr(socket("192.168.1.20:4433"))
            .with_ip_addr(socket("[fd00::1]:4433"))
            .with_relay_url(theirs.clone());
        assert_eq!(
            without_private_addresses(named),
            remote()
                .with_ip_addr(socket("1.1.1.1:4433"))
                .with_relay_url(theirs)
        );
    }
}

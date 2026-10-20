//! What one G4 run measures and how its transport is set up, checked
//! before anything starts: the scenario, the endpoint mode, the relays and
//! which kind of result the run can produce (see
//! `docs/operations/g4-real-network-kit.md`).

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use clap::ValueEnum;
use hub_net::{CustomRelays, CustomRelaysError, EndpointMode, RelayChoice};

/// Shortest measurement a run accepts: long enough for a handful of pings
/// and one scripted action.
pub const MIN_DURATION_SECS: u64 = 30;
/// Longest measurement a run accepts.
pub const MAX_DURATION_SECS: u64 = 3_600;

/// One G4 criterion a run exercises.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Scenario {
    /// Both machines on their normal networks; a direct path is expected.
    Direct,
    /// Relay-only transport: every packet goes through a relay.
    ForcedRelay,
    /// The run script blocks UDP on one machine from the start, so only a
    /// relay connects, and lifts the block mid-run.
    UdpBlocked,
    /// The owner moves one machine to another network mid-run.
    NetworkChange,
    /// The run script stops and restarts the local relay mid-run.
    RelayOutage,
    /// The run script blocks the discovery hosts mid-run.
    DnsOutage,
    /// The run script stops and restarts the hub-mailbox service mid-run.
    MailboxRestart,
    /// Both join the voice channel with a synthetic input.
    Voice,
}

impl Scenario {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::ForcedRelay => "forced-relay",
            Self::UdpBlocked => "udp-blocked",
            Self::NetworkChange => "network-change",
            Self::RelayOutage => "relay-outage",
            Self::DnsOutage => "dns-outage",
            Self::MailboxRestart => "mailbox-restart",
            Self::Voice => "voice",
        }
    }

    /// Whether the scenario disturbs connectivity on purpose, so an outage
    /// and its recovery are what it measures.
    #[must_use]
    pub const fn disturbs_connectivity(self) -> bool {
        matches!(
            self,
            Self::NetworkChange | Self::RelayOutage | Self::DnsOutage | Self::MailboxRestart
        )
    }

    #[must_use]
    pub const fn runs_voice(self) -> bool {
        matches!(self, Self::Voice)
    }
}

/// The transport the node binds. `local-only` exists only to be refused
/// with a clear reason: a loopback run never says anything about a real
/// network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum NetworkArg {
    Public,
    RelayOnly,
    LocalOnly,
}

impl NetworkArg {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::RelayOnly => "relay-only",
            Self::LocalOnly => "local-only",
        }
    }
}

/// Whether the two machines sit on the same network, as the person
/// running the kit declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum NetworksArg {
    Same,
    Different,
}

/// Which kind of evidence a run is. Only [`Self::DifferentNetworks`]
/// counts as a public-network pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    /// Two machines behind different networks (two NATs), public relays.
    DifferentNetworks,
    /// Both machines on one network: a LAN result.
    SameNetwork,
    /// The kit's own relay on this LAN: a controlled result for the relay
    /// outage and forced-relay mechanics, never a public pass.
    ControlledLocalRelay,
}

impl ResultKind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::DifferentNetworks => "public-different-networks",
            Self::SameNetwork => "same-network",
            Self::ControlledLocalRelay => "controlled-local-relay",
        }
    }

    #[must_use]
    pub const fn counts_as_public_pass(self) -> bool {
        matches!(self, Self::DifferentNetworks)
    }
}

/// A checked run setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPlan {
    pub scenario: Scenario,
    pub network: NetworkArg,
    pub mode: EndpointMode,
    pub relays: RelayChoice,
    /// The `g4 relay` on another machine of this LAN that a loopback
    /// forwarder reaches.
    pub relay_via: Option<SocketAddr>,
    pub duration: Duration,
    pub declared_networks: NetworksArg,
    pub kind: ResultKind,
}

impl RunPlan {
    /// Builds the plan from the command line, refusing every combination
    /// that could not produce the evidence its scenario names.
    pub fn new(
        scenario: Scenario,
        network: NetworkArg,
        relays: &str,
        relay_via: Option<SocketAddr>,
        declared_networks: NetworksArg,
        duration_secs: u64,
    ) -> Result<Self, G4ArgsError> {
        let mode = match network {
            NetworkArg::Public => EndpointMode::Public,
            NetworkArg::RelayOnly => EndpointMode::RelayOnly,
            NetworkArg::LocalOnly => return Err(G4ArgsError::LocalOnlyRefused),
        };
        if !(MIN_DURATION_SECS..=MAX_DURATION_SECS).contains(&duration_secs) {
            return Err(G4ArgsError::Duration);
        }
        if scenario == Scenario::ForcedRelay && network != NetworkArg::RelayOnly {
            return Err(G4ArgsError::ForcedRelayNeedsRelayOnly);
        }
        let entries = relay_entries(relays)?;
        let (relays, local_relay) = match (relay_via, entries) {
            (Some(_), Some(_)) => return Err(G4ArgsError::RelayViaWithRelays),
            (Some(target), None) => {
                let url = forwarded_relay_url(target.port());
                (RelayChoice::Custom(CustomRelays::parse(&[url])?), true)
            }
            (None, Some(entries)) => {
                let custom = CustomRelays::parse(&entries)?;
                let local = custom
                    .urls()
                    .iter()
                    .any(|url| url.host_str().is_some_and(is_loopback_host));
                (RelayChoice::Custom(custom), local)
            }
            (None, None) => (RelayChoice::Default, false),
        };
        if scenario == Scenario::RelayOutage && !local_relay {
            return Err(G4ArgsError::RelayOutageNeedsLocalRelay);
        }
        let kind = if local_relay {
            ResultKind::ControlledLocalRelay
        } else {
            match declared_networks {
                NetworksArg::Same => ResultKind::SameNetwork,
                NetworksArg::Different => ResultKind::DifferentNetworks,
            }
        };
        Ok(Self {
            scenario,
            network,
            mode,
            relays,
            relay_via,
            duration: Duration::from_secs(duration_secs),
            declared_networks,
            kind,
        })
    }

    #[must_use]
    pub fn relay_count(&self) -> usize {
        match &self.relays {
            RelayChoice::Default => 0,
            RelayChoice::Custom(custom) => custom.urls().len(),
            RelayChoice::Space { .. } => self.relays.preferred_urls().len(),
        }
    }
}

/// `None` for `default`, else the comma-separated relay URLs.
fn relay_entries(text: &str) -> Result<Option<Vec<String>>, G4ArgsError> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("default") {
        return Ok(None);
    }
    let entries: Vec<String> = text
        .split(',')
        .map(|entry| entry.trim().to_owned())
        .collect();
    if entries.iter().any(String::is_empty) {
        return Err(G4ArgsError::EmptyRelayEntry);
    }
    Ok(Some(entries))
}

/// The relay URL both machines name when one reaches the other's `g4
/// relay` through a loopback forwarder on the same port: the product
/// accepts plain HTTP for loopback relays only, and a peer dials the home
/// relay URL the other side advertises, which the same loopback port
/// resolves on both machines.
#[must_use]
pub fn forwarded_relay_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// What the endpoint addresses of the two machines say about their
/// networks: only a shared public address is evidence, since two homes
/// often use the same private subnet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressCheck {
    /// Both report the same public IPv4 address or the same global IPv6
    /// /64: one network behind one NAT.
    SamePublicAddress,
    /// Both report public addresses and none match.
    DifferentPublicAddresses,
    /// One side reports no public address (relay-only, or no address
    /// discovery yet).
    Unknown,
}

impl AddressCheck {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SamePublicAddress => "same-public-address",
            Self::DifferentPublicAddresses => "different-public-addresses",
            Self::Unknown => "unknown",
        }
    }
}

#[must_use]
pub fn check_addresses(local: &[SocketAddr], peer: &[SocketAddr]) -> AddressCheck {
    let local: Vec<IpAddr> = local.iter().map(SocketAddr::ip).filter(is_public).collect();
    let peer: Vec<IpAddr> = peer.iter().map(SocketAddr::ip).filter(is_public).collect();
    if local.is_empty() || peer.is_empty() {
        return AddressCheck::Unknown;
    }
    let shared = local.iter().any(|mine| {
        peer.iter().any(|theirs| match (mine, theirs) {
            (IpAddr::V4(mine), IpAddr::V4(theirs)) => mine == theirs,
            (IpAddr::V6(mine), IpAddr::V6(theirs)) => {
                mine.segments()[..4] == theirs.segments()[..4]
            }
            _ => false,
        })
    });
    if shared {
        AddressCheck::SamePublicAddress
    } else {
        AddressCheck::DifferentPublicAddresses
    }
}

fn is_public(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            let shared_nat = octets[0] == 100 && (64..128).contains(&octets[1]);
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || shared_nat)
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            // Global unicast is 2000::/3.
            (first & 0xe000) == 0x2000
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum G4ArgsError {
    #[error(
        "--network local-only is refused: a loopback run never counts as real-network evidence"
    )]
    LocalOnlyRefused,
    #[error("--duration must be between {MIN_DURATION_SECS} and {MAX_DURATION_SECS} seconds")]
    Duration,
    #[error("the forced-relay scenario needs --network relay-only")]
    ForcedRelayNeedsRelayOnly,
    #[error("the relay-outage scenario needs the kit's own relay (--relay-via or a loopback URL)")]
    RelayOutageNeedsLocalRelay,
    #[error("--relay-via names the relay itself; leave --relays at default")]
    RelayViaWithRelays,
    #[error("--relays has an empty entry")]
    EmptyRelayEntry,
    #[error(transparent)]
    Relays(#[from] CustomRelaysError),
    #[error("--label must be 1 to 32 letters, digits, '-' or '_'")]
    Label,
    #[error("give exactly one of --invite and --invite-file")]
    Invite,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(
        scenario: Scenario,
        network: NetworkArg,
        relays: &str,
        relay_via: Option<&str>,
    ) -> Result<RunPlan, G4ArgsError> {
        RunPlan::new(
            scenario,
            network,
            relays,
            relay_via.map(|value| value.parse().unwrap()),
            NetworksArg::Different,
            120,
        )
    }

    #[test]
    fn g4_plan_refuses_local_only() {
        assert!(matches!(
            plan(Scenario::Direct, NetworkArg::LocalOnly, "default", None),
            Err(G4ArgsError::LocalOnlyRefused)
        ));
    }

    #[test]
    fn g4_plan_public_default_relays_is_a_public_result() {
        let plan = plan(Scenario::Direct, NetworkArg::Public, "default", None).unwrap();
        assert_eq!(plan.mode, EndpointMode::Public);
        assert_eq!(plan.relays, RelayChoice::Default);
        assert_eq!(plan.kind, ResultKind::DifferentNetworks);
        assert!(plan.kind.counts_as_public_pass());
    }

    #[test]
    fn g4_plan_same_network_never_counts_as_public() {
        let plan = RunPlan::new(
            Scenario::Direct,
            NetworkArg::Public,
            "default",
            None,
            NetworksArg::Same,
            60,
        )
        .unwrap();
        assert_eq!(plan.kind, ResultKind::SameNetwork);
        assert!(!plan.kind.counts_as_public_pass());
    }

    #[test]
    fn g4_plan_forced_relay_needs_relay_only() {
        assert!(matches!(
            plan(Scenario::ForcedRelay, NetworkArg::Public, "default", None),
            Err(G4ArgsError::ForcedRelayNeedsRelayOnly)
        ));
        let plan = plan(
            Scenario::ForcedRelay,
            NetworkArg::RelayOnly,
            "default",
            None,
        )
        .unwrap();
        assert_eq!(plan.mode, EndpointMode::RelayOnly);
    }

    #[test]
    fn g4_plan_relay_via_uses_a_loopback_forwarded_url_and_is_controlled() {
        let plan = plan(
            Scenario::RelayOutage,
            NetworkArg::RelayOnly,
            "default",
            Some("192.168.1.20:3340"),
        )
        .unwrap();
        assert_eq!(plan.kind, ResultKind::ControlledLocalRelay);
        let RelayChoice::Custom(custom) = &plan.relays else {
            panic!("relay-via must choose a custom relay");
        };
        assert_eq!(custom.urls()[0].as_str(), "http://127.0.0.1:3340/");
        assert_eq!(plan.relay_count(), 1);
    }

    #[test]
    fn g4_plan_relay_outage_needs_the_local_relay() {
        assert!(matches!(
            plan(
                Scenario::RelayOutage,
                NetworkArg::RelayOnly,
                "default",
                None
            ),
            Err(G4ArgsError::RelayOutageNeedsLocalRelay)
        ));
        let local = plan(
            Scenario::RelayOutage,
            NetworkArg::RelayOnly,
            "http://127.0.0.1:3340",
            None,
        )
        .unwrap();
        assert_eq!(local.kind, ResultKind::ControlledLocalRelay);
    }

    #[test]
    fn g4_plan_refuses_relay_via_with_relays_and_bad_entries() {
        assert!(matches!(
            plan(
                Scenario::Direct,
                NetworkArg::Public,
                "https://relay.example.com",
                Some("192.168.1.20:3340"),
            ),
            Err(G4ArgsError::RelayViaWithRelays)
        ));
        assert!(matches!(
            plan(
                Scenario::Direct,
                NetworkArg::Public,
                "https://a.example.com,",
                None
            ),
            Err(G4ArgsError::EmptyRelayEntry)
        ));
        assert!(matches!(
            plan(
                Scenario::Direct,
                NetworkArg::Public,
                "http://192.168.1.20:3340",
                None
            ),
            Err(G4ArgsError::Relays(CustomRelaysError::Scheme { index: 0 }))
        ));
    }

    #[test]
    fn g4_plan_bounds_the_duration() {
        for secs in [0, MIN_DURATION_SECS - 1, MAX_DURATION_SECS + 1] {
            assert!(matches!(
                RunPlan::new(
                    Scenario::Direct,
                    NetworkArg::Public,
                    "default",
                    None,
                    NetworksArg::Different,
                    secs,
                ),
                Err(G4ArgsError::Duration)
            ));
        }
    }

    #[test]
    fn g4_scenarios_name_their_disturbance_and_voice() {
        assert!(!Scenario::Direct.disturbs_connectivity());
        assert!(!Scenario::UdpBlocked.disturbs_connectivity());
        assert!(Scenario::NetworkChange.disturbs_connectivity());
        assert!(Scenario::MailboxRestart.disturbs_connectivity());
        assert!(Scenario::Voice.runs_voice());
        assert!(!Scenario::ForcedRelay.runs_voice());
        assert_eq!(Scenario::DnsOutage.name(), "dns-outage");
    }

    #[test]
    fn g4_address_check_needs_a_shared_public_address() {
        let addr = |text: &str| text.parse::<SocketAddr>().unwrap();
        // Two homes on the same private subnet prove nothing.
        assert_eq!(
            check_addresses(&[addr("192.168.1.5:1000")], &[addr("192.168.1.9:1000")]),
            AddressCheck::Unknown
        );
        assert_eq!(
            check_addresses(
                &[addr("192.168.1.5:1000"), addr("203.0.113.7:4000")],
                &[addr("198.51.100.9:5000")],
            ),
            // Documentation ranges are not public.
            AddressCheck::Unknown
        );
        assert_eq!(
            check_addresses(&[addr("81.2.3.4:1000")], &[addr("81.2.3.4:2000")]),
            AddressCheck::SamePublicAddress
        );
        assert_eq!(
            check_addresses(&[addr("81.2.3.4:1000")], &[addr("88.7.6.5:2000")]),
            AddressCheck::DifferentPublicAddresses
        );
        assert_eq!(
            check_addresses(
                &[addr("[2a01:4f8:1:2::10]:1000")],
                &[addr("[2a01:4f8:1:2::99]:2000")],
            ),
            AddressCheck::SamePublicAddress
        );
        assert_eq!(
            check_addresses(&[addr("100.64.1.2:1000")], &[addr("81.2.3.4:2000")]),
            AddressCheck::Unknown
        );
    }
}

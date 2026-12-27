//! Read-only current device connections. No network operation/mutex or vault prompt.
use super::{DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms};
use hub_app::{DeviceAuthorityStatus, HubApp, ScopedConnectedPeerIdentity};
use hub_core::ids::{AccountId, IrohEndpointId, RoomId};
use hub_core::limits::MAX_JS_SAFE_INTEGER;
use hub_net::{
    BUNDLED_RELAY_URLS, ConnectedEndpointObservation, ConnectionPurpose, ConnectionPurposeKind,
    DirectPathClass, EndpointConnectionSnapshot, EndpointHomeRelay, HubTransportPath,
    endpoint_connection_snapshot, endpoint_home_relays, relay_host_label,
};
use hub_store::ChatLockTarget;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedPeersResponse {
    account_id: String,
    local_device_id: String,
    local_device_generation: u32,
    captured_at_ms: u64,
    available: bool,
    partial: bool,
    settling: bool,
    /// This endpoint's current home relay host, without a scheme or port.
    home_relay_host: Option<String>,
    /// The account's persisted privacy-mode choice.
    private_mode: bool,
    peers: Vec<ConnectedPeerDto>,
    device_connections: Vec<DeviceConnectionDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceConnectionDto {
    device_id: String,
    device_generation: u32,
    online: Option<bool>,
    last_seen_ms: Option<u64>,
}

/// What a current connection is, from data this app already holds. Never
/// inferred from latency or the route it happens to take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ConnectedPeerKind {
    Person,
    OwnDevice,
    Mailbox,
    PushGateway,
    Mirror,
    Unknown,
}

fn purpose_kind(purpose: Option<&ConnectionPurpose>) -> &'static str {
    match purpose.map(|purpose| purpose.kind) {
        Some(ConnectionPurposeKind::Friend) => "friend",
        Some(ConnectionPurposeKind::SpaceMember) => "space_member",
        Some(ConnectionPurposeKind::Mailbox) => "mailbox",
        Some(ConnectionPurposeKind::PushGateway) => "push_gateway",
        Some(ConnectionPurposeKind::Mirror) => "mirror",
        Some(ConnectionPurposeKind::Bot) => "bot",
        Some(ConnectionPurposeKind::Pairing) => "pairing",
        Some(ConnectionPurposeKind::FriendRequest) => "friend_request",
        Some(ConnectionPurposeKind::JoinRequest) => "join_request",
        None => "unknown",
    }
}

/// Configured infrastructure endpoints, keyed by the exact endpoint id bytes.
#[derive(Debug, Default)]
struct KnownServerEndpoints {
    mailbox: BTreeSet<[u8; 32]>,
    push_gateway: BTreeSet<[u8; 32]>,
}

impl KnownServerEndpoints {
    /// Reads the configured mailbox catalog and the account's active store
    /// routes. The push gateway is a keyed HTTP service reached through a
    /// mailbox registration, so it contributes no Iroh endpoint today.
    fn current(app: &HubApp) -> Self {
        let mut known = Self::default();
        let Ok(catalog) = app.mailbox_catalog() else {
            return known;
        };
        for store in catalog.stores() {
            known.mailbox.extend(
                store
                    .endpoints()
                    .iter()
                    .map(|endpoint| *endpoint.as_bytes()),
            );
        }
        if let Ok(providers) = app.mailbox_providers() {
            for store in providers {
                let Some(route) = catalog.route(store) else {
                    continue;
                };
                known.mailbox.extend(
                    route
                        .endpoints()
                        .iter()
                        .map(|endpoint| *endpoint.as_bytes()),
                );
            }
        }
        known
    }
}

/// Classify one endpoint in order of the strongest held fact: its own-device
/// binding, a configured infrastructure endpoint, a current mirror standing,
/// a live account identity, else an unnamed endpoint.
fn classify_peer(
    endpoint: &[u8; 32],
    identity: Option<&ScopedConnectedPeerIdentity>,
    local_account: hub_core::ids::AccountId,
    known: &KnownServerEndpoints,
    mailbox_connection: bool,
    purpose: Option<&ConnectionPurpose>,
) -> ConnectedPeerKind {
    if identity.is_some_and(|identity| identity.account_id == local_account)
        || purpose.is_some_and(|purpose| purpose.account_id == Some(local_account))
    {
        return ConnectedPeerKind::OwnDevice;
    }
    if mailbox_connection
        || known.mailbox.contains(endpoint)
        || purpose.is_some_and(|purpose| purpose.kind == ConnectionPurposeKind::Mailbox)
    {
        return ConnectedPeerKind::Mailbox;
    }
    if known.push_gateway.contains(endpoint)
        || purpose.is_some_and(|purpose| purpose.kind == ConnectionPurposeKind::PushGateway)
    {
        return ConnectedPeerKind::PushGateway;
    }
    if purpose.is_some_and(|purpose| purpose.kind == ConnectionPurposeKind::Mirror)
        || identity.is_some_and(|identity| {
            identity
                .mirror_space_name
                .as_deref()
                .is_some_and(|name| !name.is_empty())
        })
    {
        return ConnectedPeerKind::Mirror;
    }
    if identity.is_some()
        || purpose.is_some_and(|purpose| {
            matches!(
                purpose.kind,
                ConnectionPurposeKind::Friend
                    | ConnectionPurposeKind::SpaceMember
                    | ConnectionPurposeKind::Bot
            )
        })
    {
        return ConnectedPeerKind::Person;
    }
    ConnectedPeerKind::Unknown
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConnectedPeerDto {
    endpoint_id: String,
    account_id: Option<String>,
    device_id: Option<String>,
    device_generation: Option<u32>,
    is_sibling: bool,
    kind: ConnectedPeerKind,
    mirror_space_name: Option<String>,
    display_name: Option<String>,
    paths: Vec<&'static str>,
    /// Relay hosts selected by this endpoint's links, never a scheme or port.
    relay_hosts: Vec<String>,
    /// Selected direct paths, classed only.
    direct_paths: Vec<&'static str>,
    connected_since_ms: Option<u64>,
    purpose: &'static str,
    purpose_account_id: Option<String>,
    purpose_device_id: Option<String>,
    purpose_device_generation: Option<u32>,
    purpose_space_id: Option<String>,
    purpose_space_name: Option<String>,
    purpose_display_name: Option<String>,
    connection_count: u16,
    rtt_ms: Option<u32>,
}

impl ConnectedPeersResponse {
    /// The observed endpoint id of `account_id`, when a live connection
    /// carries that account's label.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) fn endpoint_of_account(&self, account_id: &str) -> Option<IrohEndpointId> {
        let endpoint_id = self
            .peers
            .iter()
            .find(|peer| peer.account_id.as_deref() == Some(account_id))?
            .endpoint_id
            .as_str();
        let bytes = endpoint_id.as_bytes();
        if bytes.len() != 64 {
            return None;
        }
        let mut id = [0_u8; 32];
        for (index, slot) in id.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&endpoint_id[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(IrohEndpointId::from_bytes(id))
    }
}

fn peer_dto(
    peer: ConnectedEndpointObservation,
    identity: Option<&ScopedConnectedPeerIdentity>,
    local_account: AccountId,
    known: &KnownServerEndpoints,
    purpose_space_name: Option<String>,
    purpose_display_name: Option<String>,
) -> ConnectedPeerDto {
    let kind = classify_peer(
        peer.endpoint_id.as_bytes(),
        identity,
        local_account,
        known,
        peer.mailbox,
        peer.purpose.as_ref(),
    );
    let mirror_space_name = (kind == ConnectedPeerKind::Mirror)
        .then(|| {
            purpose_space_name
                .clone()
                .or_else(|| identity.and_then(|identity| identity.mirror_space_name.clone()))
        })
        .flatten()
        .filter(|name| !name.is_empty());
    let purpose = peer.purpose.as_ref();
    ConnectedPeerDto {
        endpoint_id: encode_id(peer.endpoint_id.as_bytes()),
        account_id: identity
            .map(|identity| encode_id(identity.account_id.as_bytes()))
            .or_else(|| {
                purpose.and_then(|purpose| purpose.account_id.map(|id| encode_id(id.as_bytes())))
            }),
        device_id: identity
            .map(|identity| encode_id(identity.device_id.as_bytes()))
            .or_else(|| {
                purpose.and_then(|purpose| purpose.device_id.map(|id| encode_id(id.as_bytes())))
            }),
        device_generation: identity
            .map(|identity| identity.device_generation)
            .or_else(|| purpose.and_then(|purpose| purpose.device_generation)),
        is_sibling: identity.is_some_and(|identity| identity.account_id == local_account)
            || purpose.is_some_and(|purpose| purpose.account_id == Some(local_account)),
        kind,
        mirror_space_name,
        display_name: identity
            .and_then(|identity| identity.display_name.clone())
            .map(|name| name.chars().take(128).collect()),
        paths: peer
            .paths
            .iter()
            .map(|path| match path {
                HubTransportPath::Direct => "direct",
                HubTransportPath::Relay => "relayed",
                HubTransportPath::Unknown => "unknown",
            })
            .collect(),
        relay_hosts: peer
            .relay_hosts
            .into_iter()
            .map(|host| host.chars().take(253).collect())
            .collect(),
        direct_paths: peer
            .direct_paths
            .into_iter()
            .map(|class| match class {
                DirectPathClass::Lan => "direct_lan",
                DirectPathClass::Internet => "direct_internet",
            })
            .collect(),
        connected_since_ms: peer
            .connected_since_ms
            .filter(|at| *at > 0 && *at <= MAX_JS_SAFE_INTEGER),
        purpose: purpose_kind(purpose),
        purpose_account_id: purpose
            .and_then(|purpose| purpose.account_id)
            .map(|id| encode_id(id.as_bytes())),
        purpose_device_id: purpose
            .and_then(|purpose| purpose.device_id)
            .map(|id| encode_id(id.as_bytes())),
        purpose_device_generation: purpose.and_then(|purpose| purpose.device_generation),
        purpose_space_id: purpose
            .and_then(|purpose| purpose.room_id)
            .map(|id| encode_id(id.as_bytes())),
        purpose_space_name: purpose_space_name.map(|name| name.chars().take(128).collect()),
        purpose_display_name: purpose_display_name.map(|name| name.chars().take(128).collect()),
        connection_count: peer.connection_count,
        rtt_ms: peer.rtt_ms,
    }
}

fn current_home_relay_host(relays: &[EndpointHomeRelay]) -> Option<String> {
    relays
        .iter()
        .find(|relay| relay.connected)
        .or_else(|| relays.first())
        .and_then(|relay| relay_host_label(&relay.url))
}

/// The relay hosts this device itself names: its endpoint's relays and the
/// build's own. A peer's link through any other relay names a host the peer
/// chose, which may carry an address; it is never shown (H14).
fn known_relay_hosts(home_relays: &[EndpointHomeRelay]) -> BTreeSet<String> {
    home_relays
        .iter()
        .filter_map(|relay| relay_host_label(&relay.url))
        .chain(BUNDLED_RELAY_URLS.iter().filter_map(|url| {
            url::Url::parse(url)
                .ok()?
                .host_str()
                .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
        }))
        .collect()
}

/// H16: whether this peer is known only through a chat the closed Locked
/// chats session hides: a locked DM's friend, or a locked Space's member or
/// mirror. Such a peer is listed as an unnamed endpoint.
fn names_a_locked_chat(
    identity: Option<&ScopedConnectedPeerIdentity>,
    purpose: Option<&ConnectionPurpose>,
    local_account: AccountId,
    blocked: &BTreeSet<ChatLockTarget>,
) -> bool {
    if blocked.is_empty() {
        return false;
    }
    let account_locked = |account: AccountId| {
        account != local_account && blocked.contains(&ChatLockTarget::dm(account))
    };
    let room_locked = |room: RoomId| blocked.contains(&ChatLockTarget::room(room));
    identity.is_some_and(|identity| {
        account_locked(identity.account_id) || identity.room_ids.iter().copied().any(room_locked)
    }) || purpose.is_some_and(|purpose| {
        purpose.account_id.is_some_and(account_locked) || purpose.room_id.is_some_and(room_locked)
    })
}

/// The identity a locked-chat peer keeps: only this account's own device,
/// without any Space it was met in.
fn unlocked_identity(
    identity: Option<&ScopedConnectedPeerIdentity>,
    local_account: AccountId,
) -> Option<ScopedConnectedPeerIdentity> {
    identity
        .filter(|identity| identity.account_id == local_account)
        .map(|identity| ScopedConnectedPeerIdentity {
            display_name: None,
            mirror_space_name: None,
            room_ids: Vec::new(),
            ..identity.clone()
        })
}

fn own_endpoint_labels(
    devices: &[hub_app::AccountDevice],
    account: hub_core::ids::AccountId,
) -> (
    BTreeMap<IrohEndpointId, ScopedConnectedPeerIdentity>,
    BTreeSet<IrohEndpointId>,
) {
    let mut labels: BTreeMap<IrohEndpointId, ScopedConnectedPeerIdentity> = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    let mut retired = BTreeSet::new();
    let mut active = BTreeSet::new();
    for device in devices {
        let Some(endpoint) = device.iroh_endpoint_id else {
            continue;
        };
        if device.status == DeviceAuthorityStatus::Revoked {
            retired.insert(endpoint);
        }
        if device.status != DeviceAuthorityStatus::Active {
            continue;
        }
        active.insert(endpoint);
        let identity = ScopedConnectedPeerIdentity {
            account_id: account,
            device_id: device.device_id,
            device_generation: device.device_generation,
            display_name: None,
            mirror_space_name: None,
            room_ids: Vec::new(),
        };
        if labels.get(&endpoint).is_some_and(|old| {
            old.device_id != identity.device_id
                || old.device_generation != identity.device_generation
        }) {
            ambiguous.insert(endpoint);
        } else {
            labels.insert(endpoint, identity);
        }
    }
    for endpoint in ambiguous {
        labels.remove(&endpoint);
    }
    retired.retain(|endpoint| !active.contains(endpoint));
    (labels, retired)
}

const SETTLE_TIME: std::time::Duration = std::time::Duration::from_secs(45);

fn device_online(live: bool, complete: bool, settling: bool) -> Option<bool> {
    if live {
        Some(true)
    } else {
        (complete && !settling).then_some(false)
    }
}

#[cfg(test)]
#[test]
fn live_links_count_even_while_checking() {
    assert_eq!(device_online(false, true, true), None);
    assert_eq!(device_online(false, true, false), Some(false));
    assert_eq!(device_online(false, false, false), None);
    for settling in [true, false] {
        assert_eq!(device_online(true, false, settling), Some(true));
    }
}

impl DesktopState {
    pub async fn connected_peers(&self) -> Result<ConnectedPeersResponse, DesktopStateError> {
        let started = std::time::Instant::now();
        let _operation = self.operations.write().await;
        let locked = std::time::Instant::now();
        if self
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        };
        let context = super::NetworkOperationContext {
            session_id: self.session_id,
            network_generation: self
                .network_generation_value
                .load(std::sync::atomic::Ordering::Acquire),
            identity,
        };
        let devices = self
            .app
            .devices()
            .list()
            .map_err(|_| DesktopStateError::DeviceProjection)?;
        if devices.account_id != identity.account_id()
            || !devices.devices.iter().any(|device| {
                device.is_local
                    && device.status == DeviceAuthorityStatus::Active
                    && device.device_id == identity.device_id()
                    && device.device_generation == identity.device_generation()
            })
        {
            return Err(DesktopStateError::DeviceProjection);
        }
        let endpoint = hub_net::IrohEndpointId::from_bytes(identity.iroh_endpoint_id().as_bytes())
            .map_err(|_| DesktopStateError::DeviceProjection)?;
        let observed = endpoint_connection_snapshot(endpoint);
        let available = observed.is_some();
        let snapshot = observed.unwrap_or_else(|| EndpointConnectionSnapshot {
            bound_for: std::time::Duration::MAX,
            peers: Vec::new(),
            partial: false,
        });
        let wanted: BTreeSet<IrohEndpointId> = snapshot
            .peers
            .iter()
            .map(|peer| IrohEndpointId::from_bytes(*peer.endpoint_id.as_bytes()))
            .collect();
        let mut labels = if wanted.is_empty() {
            Default::default()
        } else {
            self.app
                .scoped_rooms()
                .connected_peer_identities(&wanted)
                .map_err(|_| DesktopStateError::DeviceProjection)?
        };
        let known_servers = KnownServerEndpoints::current(self.app.as_ref());
        let purpose_rooms: BTreeSet<RoomId> = snapshot
            .peers
            .iter()
            .filter_map(|peer| peer.purpose.as_ref()?.room_id)
            .collect();
        let purpose_pairs: BTreeSet<(RoomId, AccountId)> = snapshot
            .peers
            .iter()
            .filter_map(|peer| {
                let purpose = peer.purpose.as_ref()?;
                Some((purpose.room_id?, purpose.account_id?))
            })
            .collect();
        let mut purpose_space_names = BTreeMap::<RoomId, String>::new();
        for room_id in purpose_rooms {
            if let Some(name) = self.app.scoped_rooms().space_name(room_id) {
                purpose_space_names.insert(room_id, name);
            }
        }
        let mut purpose_member_names = BTreeMap::<(RoomId, AccountId), String>::new();
        for (room_id, account_id) in purpose_pairs {
            if let Some(name) = self
                .app
                .scoped_rooms()
                .member_display_name(room_id, account_id)
            {
                purpose_member_names.insert((room_id, account_id), name);
            }
        }
        let home_relays = self
            .network
            .try_lock()
            .ok()
            .and_then(|network| network.mailbox_endpoint())
            .map(|endpoint| endpoint_home_relays(&endpoint))
            .unwrap_or_default();
        let home_relay_host = current_home_relay_host(&home_relays);
        let known_relays = known_relay_hosts(&home_relays);
        let blocked = self.chat_lock_blocked_targets();
        let private_mode = self.connection_privacy.is_private();
        let (own_labels, own_retired) =
            own_endpoint_labels(&devices.devices, identity.account_id());
        let identifiable_siblings: BTreeSet<_> = own_labels
            .values()
            .map(|label| (label.device_id, label.device_generation))
            .collect();
        for (endpoint, label) in own_labels {
            labels.identities.entry(endpoint).or_insert(label);
        }
        let peers: Vec<ConnectedPeerDto> = snapshot
            .peers
            .into_iter()
            .filter_map(|mut peer| {
                let endpoint = IrohEndpointId::from_bytes(*peer.endpoint_id.as_bytes());
                let mut label = labels.identities.get(&endpoint).cloned();
                if labels.revoked_endpoints.contains(&endpoint)
                    || (own_retired.contains(&endpoint) && label.is_none())
                {
                    return None;
                }
                peer.relay_hosts.retain(|host| known_relays.contains(host));
                if names_a_locked_chat(
                    label.as_ref(),
                    peer.purpose.as_ref(),
                    identity.account_id(),
                    &blocked,
                ) {
                    label = unlocked_identity(label.as_ref(), identity.account_id());
                    peer.purpose = None;
                }
                let purpose_space = peer.purpose.as_ref().and_then(|purpose| purpose.room_id);
                let purpose_account = peer.purpose.as_ref().and_then(|purpose| purpose.account_id);
                let purpose_space_name =
                    purpose_space.and_then(|room_id| purpose_space_names.get(&room_id).cloned());
                let purpose_display_name = purpose_space
                    .zip(purpose_account)
                    .and_then(|key| purpose_member_names.get(&key).cloned());
                Some(peer_dto(
                    peer,
                    label.as_ref(),
                    identity.account_id(),
                    &known_servers,
                    purpose_space_name,
                    purpose_display_name,
                ))
            })
            .collect();
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let captured_at_ms = now_ms().min(MAX_JS_SAFE_INTEGER);
        let live_siblings: Vec<_> = peers
            .iter()
            .filter(|peer| peer.is_sibling && peer.connection_count > 0)
            .filter_map(|peer| {
                devices
                    .devices
                    .iter()
                    .find(|device| {
                        let subject = (device.device_id, device.device_generation);
                        device.status == DeviceAuthorityStatus::Active
                            && identifiable_siblings.contains(&subject)
                            && peer.account_id.as_deref()
                                == Some(encode_id(identity.account_id().as_bytes()).as_str())
                            && peer.device_id.as_deref()
                                == Some(encode_id(device.device_id.as_bytes()).as_str())
                            && peer.device_generation == Some(device.device_generation)
                            && device.iroh_endpoint_id.is_some_and(|endpoint| {
                                encode_id(endpoint.as_bytes()) == peer.endpoint_id
                            })
                    })
                    .map(|device| (device.device_id, device.device_generation))
            })
            .collect();
        self.app.observe_current_sibling_connections(
            identity.account_id(),
            identity.device_id(),
            identity.device_generation(),
            &live_siblings,
            captured_at_ms,
        );
        let age = self
            .last_foreground
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .map_or(snapshot.bound_for, |at| {
                at.elapsed().min(snapshot.bound_for)
            });
        let settling = age < SETTLE_TIME;
        let device_connections = devices
            .devices
            .iter()
            .take(256)
            .map(|device| {
                let subject = (device.device_id, device.device_generation);
                let live = live_siblings.contains(&subject);
                // Use the raw complete sample for absence. A peer filtered because its
                // identity is revoked or conflicting is still physically present, so it
                // can make the result unknown but can never prove Offline.
                let endpoint_observed = device
                    .iroh_endpoint_id
                    .is_some_and(|endpoint| wanted.contains(&endpoint));
                let online = if device.status != DeviceAuthorityStatus::Active {
                    None
                } else if device.is_local {
                    available.then_some(true)
                } else {
                    let complete = available
                        && !snapshot.partial
                        && identifiable_siblings.contains(&subject)
                        && !endpoint_observed;
                    device_online(live, complete, settling)
                };
                let last_seen_ms = if device.is_local {
                    online.filter(|online| *online).map(|_| captured_at_ms)
                } else {
                    self.app.last_successful_device_contact_at(
                        identity.account_id(),
                        identity.device_id(),
                        identity.device_generation(),
                        device.device_id,
                        device.device_generation,
                    )
                };
                DeviceConnectionDto {
                    device_id: encode_id(device.device_id.as_bytes()),
                    device_generation: device.device_generation,
                    online,
                    last_seen_ms,
                }
            })
            .collect();
        tracing::debug!(
            lock_ms = locked.duration_since(started).as_millis() as u64,
            snapshot_ms = locked.elapsed().as_millis() as u64,
            "device map snapshot"
        );
        Ok(ConnectedPeersResponse {
            account_id: encode_id(identity.account_id().as_bytes()),
            local_device_id: encode_id(identity.device_id().as_bytes()),
            local_device_generation: identity.device_generation(),
            captured_at_ms,
            available,
            partial: snapshot.partial,
            settling,
            home_relay_host,
            private_mode,
            peers,
            device_connections,
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{sync::atomic::Ordering, time::Duration};

    #[tokio::test]
    async fn connected_peers_refuses_without_current_ready_device() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert!(state.connected_peers().await.is_err());
    }

    #[tokio::test]
    async fn connected_peers_refuses_a_reader_identity_that_does_not_match_the_current_store() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let other_directory = tempfile::tempdir().unwrap();
        let other = DesktopState::open(Some(other_directory.path())).unwrap();
        other.create_account().await.unwrap();
        let StartupAccount::Ready(identity) = other.ready_account().unwrap() else {
            panic!("other ready");
        };
        *state.account.lock().unwrap() = StartupAccount::Ready(identity);
        assert!(matches!(
            state.connected_peers().await,
            Err(DesktopStateError::DeviceProjection)
        ));
    }

    #[tokio::test]
    async fn connected_peers_is_bound_and_read_only_without_network_lock_or_vault_prompt() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let StartupAccount::Ready(identity) = state.ready_account().unwrap() else {
            panic!("ready");
        };
        let revision = state.revision.load(Ordering::Acquire);
        let frontier = state
            .app
            .store()
            .governance()
            .frontier(identity.account_id())
            .unwrap();
        let _held_network = state.network.lock().await;
        for _ in 0..2 {
            let response = tokio::time::timeout(Duration::from_secs(2), state.connected_peers())
                .await
                .expect("connection query never waits for transport or keychain")
                .unwrap();
            assert_eq!(
                response.account_id,
                encode_id(identity.account_id().as_bytes())
            );
            assert_eq!(
                response.local_device_id,
                encode_id(identity.device_id().as_bytes())
            );
            assert_eq!(
                response.local_device_generation,
                identity.device_generation()
            );
            assert!(response.peers.is_empty());
            assert!(!response.partial);
        }
        assert_eq!(state.revision.load(Ordering::Acquire), revision);
        assert_eq!(
            state
                .app
                .store()
                .governance()
                .frontier(identity.account_id())
                .unwrap(),
            frontier
        );
    }

    #[tokio::test]
    async fn current_device_query_observes_actual_raw_transport_then_removes_closed_peer() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let node = state
            .app
            .unlock_local_device_windows()
            .unwrap()
            .bind(hub_net::EndpointMode::LocalOnly)
            .await
            .unwrap();
        let remote = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x9a; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        remote.set_alpns(vec![b"desktop/diagnostic-test".to_vec()]);
        let accept = async { remote.accept().await.unwrap().await.unwrap() };
        let dial = node
            .endpoint()
            .connect(remote.addr(), b"desktop/diagnostic-test");
        let (incoming, outgoing) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(accept, dial) })
                .await
                .unwrap();
        let outgoing = outgoing.unwrap();
        let response = state.connected_peers().await.unwrap();
        assert!(response.available);
        assert_eq!(response.peers.len(), 1);
        assert_eq!(
            response.peers[0].endpoint_id,
            encode_id(remote.id().as_bytes())
        );
        assert_eq!(response.peers[0].paths, vec!["direct"]);
        assert_eq!(
            response.peers[0].account_id, None,
            "TLS endpoint alone does not invent a foreign account identity"
        );
        outgoing.close(0_u32.into(), b"test closed");
        tokio::time::timeout(Duration::from_secs(5), incoming.closed())
            .await
            .unwrap();
        assert!(state.connected_peers().await.unwrap().peers.is_empty());
        drop((outgoing, incoming));
        node.endpoint().close().await;
        remote.close().await;
    }

    /// L3 + H16: a Space mirror's link names its Space (a mirror purpose has
    /// no account), and names nothing once that Space is chat-locked and the
    /// Locked chats session is closed.
    #[tokio::test]
    async fn a_mirror_link_names_its_space_until_the_space_is_chat_locked() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_account_with_password(Some("gate-pass".to_owned()))
            .await
            .unwrap();
        let created = serde_json::to_value(
            state
                .scoped_create_space("Hidden club".to_owned())
                .await
                .unwrap(),
        )
        .unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let room = super::super::scoped_spaces::parse_scoped_room_id(&space_id).unwrap();
        let node = state
            .app
            .unlock_local_device_windows()
            .unwrap()
            .bind(hub_net::EndpointMode::LocalOnly)
            .await
            .unwrap();
        let remote = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x9c; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        remote.set_alpns(vec![b"desktop/mirror-test".to_vec()]);
        let accept = async { remote.accept().await.unwrap().await.unwrap() };
        let dial = node
            .endpoint()
            .connect(remote.addr(), b"desktop/mirror-test");
        let (incoming, outgoing) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(accept, dial) })
                .await
                .unwrap();
        let outgoing = outgoing.unwrap();
        hub_net::tag_endpoint_purpose(remote.id(), ConnectionPurpose::mirror(room));

        let response = state.connected_peers().await.unwrap();
        let peer = &response.peers[0];
        assert_eq!(peer.purpose, "mirror");
        assert_eq!(peer.kind, ConnectedPeerKind::Mirror);
        assert_eq!(peer.purpose_space_name.as_deref(), Some("Hidden club"));
        assert_eq!(peer.mirror_space_name.as_deref(), Some("Hidden club"));

        let key = crate::state::chat_lock::chat_key(ChatLockTarget::room(room));
        state
            .chat_lock_set(
                &key,
                true,
                crate::state::ChatLockGate {
                    password: Some("gate-pass".to_owned()),
                    use_password: true,
                    reason: "mirrorlock".to_owned(),
                },
            )
            .await
            .unwrap();
        state.chat_lock_set_session_for_test(false);
        let response = state.connected_peers().await.unwrap();
        let peer = &response.peers[0];
        assert_eq!(peer.purpose, "unknown");
        assert_eq!(peer.kind, ConnectedPeerKind::Unknown);
        assert_eq!(peer.purpose_space_id, None);
        assert_eq!(peer.purpose_space_name, None);
        assert_eq!(peer.mirror_space_name, None);
        let json = serde_json::to_string(&response).unwrap();
        assert!(!json.contains("Hidden club"));
        assert!(!json.contains(&space_id));

        state.chat_lock_set_session_for_test(true);
        let response = state.connected_peers().await.unwrap();
        assert_eq!(
            response.peers[0].purpose_space_name.as_deref(),
            Some("Hidden club")
        );

        outgoing.close(0_u32.into(), b"test closed");
        tokio::time::timeout(Duration::from_secs(5), incoming.closed())
            .await
            .unwrap();
        hub_net::clear_endpoint_purpose(remote.id());
        drop((outgoing, incoming));
        node.endpoint().close().await;
        remote.close().await;
    }

    #[cfg(feature = "swarm-hooks")]
    #[test]
    fn an_account_label_resolves_to_its_observed_endpoint() {
        let endpoint = hub_net::IrohSecretKey::from_bytes(&[0x9a; 32]).public();
        let account = "ab".repeat(32);
        let response = ConnectedPeersResponse {
            account_id: "aa".repeat(32),
            local_device_id: "bb".repeat(32),
            local_device_generation: 1,
            captured_at_ms: 1,
            available: true,
            partial: false,
            settling: false,
            home_relay_host: Some("eu-1.relay.yappers.io".to_owned()),
            private_mode: false,
            peers: vec![ConnectedPeerDto {
                endpoint_id: encode_id(endpoint.as_bytes()),
                account_id: Some(account.clone()),
                device_id: None,
                device_generation: None,
                is_sibling: false,
                kind: ConnectedPeerKind::Person,
                mirror_space_name: None,
                display_name: None,
                paths: vec!["relayed"],
                relay_hosts: Vec::new(),
                direct_paths: Vec::new(),
                connected_since_ms: Some(1),
                purpose: "friend",
                purpose_account_id: Some(account.clone()),
                purpose_device_id: None,
                purpose_device_generation: None,
                purpose_space_id: None,
                purpose_space_name: None,
                purpose_display_name: None,
                connection_count: 1,
                rtt_ms: None,
            }],
            device_connections: Vec::new(),
        };
        assert_eq!(
            response.endpoint_of_account(&account),
            Some(IrohEndpointId::from_bytes(*endpoint.as_bytes()))
        );
        assert_eq!(response.endpoint_of_account(&"cd".repeat(32)), None);
        let json = serde_json::to_string(&response).unwrap();
        assert!(!json.contains("192.0.2.") && !json.contains("127.0.0.1"));
        assert!(!json.contains(":443") && !json.contains(":8443"));
        assert!(json.contains("\"homeRelayHost\":\"eu-1.relay.yappers.io\""));
    }

    #[test]
    fn unknown_and_changed_path_dtos_do_not_invent_identity_or_address_secrets() {
        let endpoint = hub_net::IrohSecretKey::from_bytes(&[0x95; 32]).public();
        let account = hub_core::ids::AccountId::from_bytes([0x96; 32]);
        let observation = |path, rtt| ConnectedEndpointObservation {
            endpoint_id: endpoint,
            paths: vec![path],
            connection_count: 1,
            rtt_ms: rtt,
            mailbox: false,
            relay_hosts: Vec::new(),
            direct_paths: Vec::new(),
            connected_since_ms: Some(1_000),
            purpose: None,
        };
        let known = KnownServerEndpoints::default();
        let unknown = serde_json::to_value(peer_dto(
            observation(HubTransportPath::Unknown, None),
            None,
            account,
            &known,
            None,
            None,
        ))
        .unwrap();
        assert_eq!(unknown["paths"], serde_json::json!(["unknown"]));
        assert_eq!(unknown["kind"], "unknown");
        assert_eq!(unknown["purpose"], "unknown");
        assert_eq!(unknown["mirrorSpaceName"], serde_json::Value::Null);
        assert_eq!(unknown["accountId"], serde_json::Value::Null);
        assert_eq!(unknown["deviceId"], serde_json::Value::Null);
        assert!(unknown.get("directIp").is_none());
        assert!(unknown.get("relayUrl").is_none());
        assert!(unknown.get("port").is_none());
        let direct = peer_dto(
            ConnectedEndpointObservation {
                direct_paths: vec![DirectPathClass::Internet],
                ..observation(HubTransportPath::Direct, Some(20))
            },
            None,
            account,
            &known,
            None,
            None,
        );
        let relay = peer_dto(
            ConnectedEndpointObservation {
                relay_hosts: vec!["eu-1.relay.yappers.io".to_owned()],
                ..observation(HubTransportPath::Relay, Some(50))
            },
            None,
            account,
            &known,
            None,
            None,
        );
        assert_eq!(direct.paths, vec!["direct"]);
        assert_eq!(direct.direct_paths, vec!["direct_internet"]);
        assert_eq!(relay.paths, vec!["relayed"]);
        assert_eq!(relay.relay_hosts, vec!["eu-1.relay.yappers.io"]);
        assert_eq!(relay.rtt_ms, Some(50));
        assert_eq!(relay.connected_since_ms, Some(1_000));
        let json = serde_json::to_string(&relay).unwrap();
        assert!(
            !json.contains("127.0.0.1") && !json.contains(":443") && !json.contains("\"port\"")
        );
    }

    #[test]
    fn current_connections_classify_only_from_held_identity_and_configured_servers() {
        let local = hub_core::ids::AccountId::from_bytes([0xa1; 32]);
        let peer_account = hub_core::ids::AccountId::from_bytes([0xa2; 32]);
        let mailbox = [0xa3; 32];
        let push = [0xa4; 32];
        let mirror = [0xa5; 32];
        let person = [0xa6; 32];
        let unknown = [0xa7; 32];
        let known = KnownServerEndpoints {
            mailbox: BTreeSet::from([mailbox]),
            push_gateway: BTreeSet::from([push]),
        };
        let own = ScopedConnectedPeerIdentity {
            account_id: local,
            device_id: hub_core::ids::DeviceId::from_bytes([0xa8; 32]),
            device_generation: 1,
            display_name: None,
            mirror_space_name: None,
            room_ids: Vec::new(),
        };
        let mirror_identity = ScopedConnectedPeerIdentity {
            account_id: peer_account,
            device_id: hub_core::ids::DeviceId::from_bytes([0xa9; 32]),
            device_generation: 1,
            display_name: None,
            mirror_space_name: Some("Book club".to_owned()),
            room_ids: Vec::new(),
        };
        let person_identity = ScopedConnectedPeerIdentity {
            mirror_space_name: None,
            ..mirror_identity.clone()
        };

        assert_eq!(
            classify_peer(
                own.account_id.as_bytes(),
                Some(&own),
                local,
                &known,
                false,
                None
            ),
            ConnectedPeerKind::OwnDevice
        );
        assert_eq!(
            classify_peer(&mailbox, None, local, &known, false, None),
            ConnectedPeerKind::Mailbox
        );
        assert_eq!(
            classify_peer(&mailbox, None, local, &known, true, None),
            ConnectedPeerKind::Mailbox,
            "a live mailbox ALPN names an unlisted contact mailbox"
        );
        assert_eq!(
            classify_peer(&push, None, local, &known, false, None),
            ConnectedPeerKind::PushGateway
        );
        assert_eq!(
            classify_peer(&mirror, Some(&mirror_identity), local, &known, false, None),
            ConnectedPeerKind::Mirror
        );
        assert_eq!(
            classify_peer(&person, Some(&person_identity), local, &known, false, None),
            ConnectedPeerKind::Person
        );
        assert_eq!(
            classify_peer(&unknown, None, local, &known, false, None),
            ConnectedPeerKind::Unknown
        );
        // An empty configured set never turns a live person into a server.
        assert_eq!(
            classify_peer(
                &person,
                Some(&person_identity),
                local,
                &KnownServerEndpoints::default(),
                false,
                None
            ),
            ConnectedPeerKind::Person
        );
        let purpose = ConnectionPurpose::space_member(
            RoomId::from_bytes([0xaa; 32]),
            peer_account,
            hub_core::ids::DeviceId::from_bytes([0xab; 32]),
            2,
        );
        let observation = ConnectedEndpointObservation {
            endpoint_id: hub_net::IrohSecretKey::from_bytes(&[0xac; 32]).public(),
            paths: vec![HubTransportPath::Direct],
            connection_count: 1,
            rtt_ms: Some(12),
            mailbox: false,
            relay_hosts: Vec::new(),
            direct_paths: vec![DirectPathClass::Lan],
            connected_since_ms: Some(42),
            purpose: Some(purpose.clone()),
        };
        let dto = peer_dto(
            observation,
            Some(&person_identity),
            local,
            &known,
            Some("Book club".to_owned()),
            Some("Ada".to_owned()),
        );
        assert_eq!(dto.kind, ConnectedPeerKind::Person);
        assert_eq!(dto.purpose, "space_member");
        assert_eq!(
            dto.purpose_space_id,
            Some(encode_id(purpose.room_id.unwrap().as_bytes()))
        );
        assert_eq!(dto.purpose_space_name.as_deref(), Some("Book club"));
        assert_eq!(dto.purpose_display_name.as_deref(), Some("Ada"));
        assert_eq!(dto.direct_paths, vec!["direct_lan"]);
        assert_eq!(dto.connected_since_ms, Some(42));
        let friend = ConnectionPurpose::friend(peer_account);
        assert_eq!(
            classify_peer(&person, None, local, &known, false, Some(&friend)),
            ConnectedPeerKind::Person
        );
    }

    /// H14: only relays this device names reach the map; a host a peer chose
    /// (which may spell out an address) is dropped.
    #[test]
    fn only_this_devices_own_relays_name_a_relayed_link() {
        let relay = |text: &str| EndpointHomeRelay {
            url: text.parse().unwrap(),
            connected: true,
            last_error: None,
        };
        let known = known_relay_hosts(&[relay("https://relay.example.org:8443/")]);
        assert!(known.contains("relay.example.org"));
        assert!(known.contains("eu-1.relay.yappers.io"));
        assert!(known.contains("us-1.relay.yappers.io"));
        assert!(!known.contains("203-0-113-5.sslip.io"));
        assert!(!known.contains("ec2-203-0-113-5.eu-central-1.compute.amazonaws.com"));
    }

    /// H16: a peer met only through a locked DM or Space is unnamed; this
    /// account's own device stays itself, without the Space it was met in.
    #[test]
    fn a_locked_chat_peer_keeps_no_identity_but_an_own_device_stays() {
        let local = hub_core::ids::AccountId::from_bytes([0xb1; 32]);
        let friend = hub_core::ids::AccountId::from_bytes([0xb2; 32]);
        let room = RoomId::from_bytes([0xb3; 32]);
        let blocked = BTreeSet::from([ChatLockTarget::dm(friend), ChatLockTarget::room(room)]);
        let member = ScopedConnectedPeerIdentity {
            account_id: hub_core::ids::AccountId::from_bytes([0xb4; 32]),
            device_id: hub_core::ids::DeviceId::from_bytes([0xb5; 32]),
            device_generation: 1,
            display_name: Some("Ada".to_owned()),
            mirror_space_name: None,
            room_ids: vec![room],
        };
        assert!(names_a_locked_chat(Some(&member), None, local, &blocked));
        assert!(names_a_locked_chat(
            None,
            Some(&ConnectionPurpose::friend(friend)),
            local,
            &blocked
        ));
        assert!(!names_a_locked_chat(
            Some(&member),
            None,
            local,
            &BTreeSet::new()
        ));
        assert_eq!(unlocked_identity(Some(&member), local), None);
        let own = ScopedConnectedPeerIdentity {
            account_id: local,
            ..member.clone()
        };
        let kept = unlocked_identity(Some(&own), local).unwrap();
        assert_eq!(kept.account_id, local);
        assert_eq!(kept.display_name, None);
        assert!(kept.room_ids.is_empty());
    }

    #[test]
    fn the_home_relay_prefers_a_connected_relay_and_sends_only_its_host() {
        let relay = |text: &str, connected| EndpointHomeRelay {
            url: text.parse::<hub_net::IrohRelayUrl>().unwrap(),
            connected,
            last_error: None,
        };
        assert_eq!(
            current_home_relay_host(&[
                relay("https://us-1.relay.yappers.io:8443/", false),
                relay("https://eu-1.relay.yappers.io/", true),
            ]),
            Some("eu-1.relay.yappers.io".to_owned())
        );
        assert_eq!(
            current_home_relay_host(&[relay("https://192.0.2.9:8443/", true)]),
            None,
            "an IP literal never reaches the snapshot"
        );
    }

    #[test]
    fn only_current_unique_roster_devices_label_a_connection_and_only_proved_revokes_hide_it() {
        let account = hub_core::ids::AccountId::from_bytes([0x97; 32]);
        let endpoint = IrohEndpointId::from_bytes([0x98; 32]);
        let mut device = hub_app::AccountDevice {
            device_id: hub_core::ids::DeviceId::from_bytes([0x99; 32]),
            device_generation: 1,
            status: DeviceAuthorityStatus::Active,
            is_local: false,
            iroh_endpoint_id: Some(endpoint),
        };
        assert_eq!(
            own_endpoint_labels(&[device], account).0[&endpoint].device_generation,
            1
        );
        device.status = DeviceAuthorityStatus::Revoked;
        let (labels, retired) = own_endpoint_labels(&[device], account);
        assert!(labels.is_empty());
        assert!(retired.contains(&endpoint));
        for status in [
            DeviceAuthorityStatus::Inactive,
            DeviceAuthorityStatus::Conflict,
        ] {
            device.status = status;
            assert!(own_endpoint_labels(&[device], account).0.is_empty());
            assert!(
                own_endpoint_labels(&[device], account).1.is_empty(),
                "unknown authority is not a proved revoke"
            );
        }
        device.status = DeviceAuthorityStatus::Active;
        let replacement = hub_app::AccountDevice {
            device_generation: 2,
            ..device
        };
        assert!(
            own_endpoint_labels(&[device, replacement], account)
                .0
                .is_empty(),
            "ambiguous endpoint has no invented generation"
        );
        device.status = DeviceAuthorityStatus::Revoked;
        assert_eq!(
            own_endpoint_labels(&[device, replacement], account).0[&endpoint].device_generation,
            2
        );
        assert!(
            own_endpoint_labels(&[device, replacement], account)
                .1
                .is_empty()
        );
    }
}

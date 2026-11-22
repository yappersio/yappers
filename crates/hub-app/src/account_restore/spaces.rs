//! Rank 35: a device restored from the recovery words alone gets its Spaces back.
//!
//! The account's Space list lives in its account core's Space directory, which only a backup
//! or a sibling brings to a new device. Three sources each hand a restored device the Spaces
//! the account is a member of, and each works when the others do not:
//!
//! 1. **The mailbox recovery record** (`crate::mailbox::restore::current`) carries the
//!    account's directory in its metadata's extension region, encrypted like the rest of the
//!    record. Every device republishes it once Spaces were joined or left, batched behind
//!    [`REPUBLISH_DEBOUNCE`] ([`directory_changed`]), never per event.
//! 2. **Friends** answer the restored device's root-signed SPACES ask
//!    (`crate::account_backup_buddies`, from `super::relink`) with the Spaces both accounts are
//!    members of: no project server takes part. A friend never names a Space the restored
//!    account is not a member of.
//! 3. **The mainline DHT** (`super::space_dht`) keeps the directory encrypted under keys only
//!    the account root derives.
//!
//! Whatever arrives is merged ([`merge`]) as `SPACE_DIRECTORY_JOINED` records under the
//! account's existing membership, idempotently and deduplicated across the sources: the
//! session runtime then fetches each one as a syncing Space from the members hinted, and its
//! history follows the Space's own policy. The hints' addresses -- relay-only from a device in
//! privacy mode -- are kept in memory for those dials ([`SpaceRecoveryState::address`]).
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::{AccountId, IrohEndpointId},
    limits::{SPACE_DIRECTORY_BOOTSTRAP_HINTS, SPACE_DIRECTORY_ROOMS},
    manifest::DirectRouteAddress,
    space_recovery::{
        SPACE_RECOVERY_DIRECT_ADDRESSES, SPACE_RECOVERY_RELAY_URL_BYTES, SpaceRecoveryDirectory,
        SpaceRecoveryEntry, SpaceRecoveryHint,
    },
};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpointAddr;

use crate::{HubApp, scoped_room::RecoverableSpace};

/// How long a directory change waits for more before the recovery record is republished.
pub(crate) const REPUBLISH_DEBOUNCE: Duration = Duration::from_secs(30);
/// The most hint addresses kept: every hint of a full directory.
const MAX_ADDRESSES: usize = SPACE_DIRECTORY_ROOMS * SPACE_DIRECTORY_BOOTSTRAP_HINTS;

/// Where a restored device learned Spaces from, for its log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpacesSource {
    /// Path 1: the account's mailbox recovery record.
    MailboxRecord,
    /// Path 2: a friend sharing them.
    Friend(AccountId),
    /// Path 3: the mainline DHT.
    Dht,
}

/// The app's Space recovery state.
#[derive(Default)]
pub(crate) struct SpaceRecoveryState {
    /// Addresses learned with recovered hints, by endpoint.
    addresses: Mutex<BTreeMap<IrohEndpointId, IrohEndpointAddr>>,
    /// Path 1 directories that could not be merged at once; the backup search merges them.
    pending: Mutex<Vec<SpaceRecoveryDirectory>>,
    /// A recovery republish is waiting out [`REPUBLISH_DEBOUNCE`].
    republish_pending: AtomicBool,
    /// Path 3's publisher waits on this for a directory change.
    pub(crate) dht_changed: tokio::sync::Notify,
    /// How many recovery republishes the debounce asked for.
    #[cfg(test)]
    pub(crate) republishes: std::sync::atomic::AtomicU64,
}

impl SpaceRecoveryState {
    /// The address a recovered hint gave for `endpoint`, if any.
    pub(crate) fn address(&self, endpoint: IrohEndpointId) -> Option<IrohEndpointAddr> {
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&endpoint)
            .cloned()
    }

    fn remember(&self, endpoint: IrohEndpointId, address: IrohEndpointAddr) {
        let mut addresses = self
            .addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if addresses.len() < MAX_ADDRESSES || addresses.contains_key(&endpoint) {
            addresses.insert(endpoint, address);
        }
    }

    pub(crate) fn keep_pending(&self, directory: SpaceRecoveryDirectory) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(directory);
    }

    fn take_pending(&self) -> Vec<SpaceRecoveryDirectory> {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The account's directory changed on this device: the recovery record is republished once
/// [`REPUBLISH_DEBOUNCE`] has passed, however many changes come meanwhile, and path 3's
/// publisher is told.
pub(crate) fn directory_changed(app: &Arc<HubApp>) {
    let state = &app.account_restore.spaces;
    state.dht_changed.notify_one();
    if state.republish_pending.swap(true, Ordering::AcqRel) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        state.republish_pending.store(false, Ordering::Release);
        return;
    };
    let app = Arc::downgrade(app);
    runtime.spawn(async move {
        tokio::time::sleep(REPUBLISH_DEBOUNCE).await;
        let Some(app) = app.upgrade() else { return };
        app.account_restore
            .spaces
            .republish_pending
            .store(false, Ordering::Release);
        if let Ok(Some(identity)) = app.store().local_identity() {
            #[cfg(test)]
            app.account_restore
                .spaces
                .republishes
                .fetch_add(1, Ordering::Relaxed);
            app.wake_authority_refresh(identity.account_id());
        }
    });
}

/// The hint naming `account`'s device `endpoint`, with what `address` says of where it is:
/// one relay and at most two direct addresses, relay-only when `privacy`.
pub(crate) fn hint(
    account: AccountId,
    endpoint: IrohEndpointId,
    address: Option<&IrohEndpointAddr>,
    privacy: bool,
) -> SpaceRecoveryHint {
    let relay_url = address
        .and_then(|address| address.relay_urls().next())
        .map(ToString::to_string)
        .filter(|url| url.len() <= SPACE_RECOVERY_RELAY_URL_BYTES)
        .and_then(|url| BoundedString::new(url).ok());
    let direct = if privacy {
        Vec::new()
    } else {
        address
            .map(|address| {
                address
                    .ip_addrs()
                    .map(|socket| match socket {
                        std::net::SocketAddr::V4(socket) => DirectRouteAddress::Ipv4 {
                            octets: socket.ip().octets(),
                            port: socket.port(),
                        },
                        std::net::SocketAddr::V6(socket) => DirectRouteAddress::Ipv6 {
                            octets: socket.ip().octets(),
                            port: socket.port(),
                        },
                    })
                    .filter(|direct| direct.port() != 0)
                    .take(SPACE_RECOVERY_DIRECT_ADDRESSES)
                    .collect()
            })
            .unwrap_or_default()
    };
    SpaceRecoveryHint {
        account_id: account,
        endpoint_id: endpoint,
        relay_url,
        direct_addresses: BoundedVec::new(direct).unwrap_or_default(),
    }
}

/// Where `hint` says its device is; `None` when it names no address.
fn address(hint: &SpaceRecoveryHint) -> Option<IrohEndpointAddr> {
    if hint.relay_url.is_none() && hint.direct_addresses.as_slice().is_empty() {
        return None;
    }
    let mut address = hub_net::endpoint_addr_from_device_route(hint.endpoint_id, None).ok()?;
    if let Some(relay) = hint
        .relay_url
        .as_ref()
        .and_then(|url| url.as_str().parse::<hub_net::IrohRelayUrl>().ok())
    {
        address = address.with_relay_url(relay);
    }
    for direct in hint.direct_addresses.as_slice() {
        let socket = match *direct {
            DirectRouteAddress::Ipv4 { octets, port } => std::net::SocketAddr::from((octets, port)),
            DirectRouteAddress::Ipv6 { octets, port } => std::net::SocketAddr::from((octets, port)),
        };
        address = address.with_ip_addr(socket);
    }
    Some(address)
}

/// Whether this device's endpoint runs in privacy mode, so the hints it shares are relay-only.
fn privacy(app: &HubApp) -> bool {
    app.store()
        .local_identity()
        .ok()
        .flatten()
        .and_then(|identity| {
            hub_net::IrohEndpointId::from_bytes(identity.iroh_endpoint_id().as_bytes()).ok()
        })
        .is_some_and(hub_net::runs_in_privacy_mode)
}

/// Where this device last knew `account`'s device `endpoint` to be: its current card's route.
fn known_address(
    app: &HubApp,
    account: AccountId,
    endpoint: IrohEndpointId,
) -> Option<IrohEndpointAddr> {
    let current = app.store().hub_cards().current(account).ok()??;
    current
        .cards()
        .iter()
        .find(|card| card.unsigned.iroh_endpoint_id == endpoint)
        .and_then(|card| {
            hub_net::endpoint_addr_from_device_route(endpoint, card.unsigned.route.as_ref()).ok()
        })
}

/// `spaces` as recovery entries, the hints with the addresses this device knows, relay-only in
/// privacy mode, at most `hints` of each.
pub(crate) fn entries(
    app: &HubApp,
    spaces: &[RecoverableSpace],
    hints: usize,
) -> Vec<SpaceRecoveryEntry> {
    let privacy = privacy(app);
    spaces
        .iter()
        .map(|space| SpaceRecoveryEntry {
            room_id: space.room_id,
            membership_operation_id: space.membership_operation_id,
            kind: space.kind,
            hints: BoundedVec::new(
                space
                    .hints
                    .iter()
                    .take(hints.min(SPACE_DIRECTORY_BOOTSTRAP_HINTS))
                    .map(|(account, endpoint)| {
                        let known = known_address(app, *account, *endpoint);
                        hint(*account, *endpoint, known.as_ref(), privacy)
                    })
                    .collect(),
            )
            .unwrap_or_default(),
        })
        .collect()
}

/// Path 1: the account's live directory for its recovery record; `None` when it cannot be
/// read. Never larger than the record's bound: the directory itself keeps at most
/// [`SPACE_DIRECTORY_ROOMS`] live Spaces, its oldest left out (and logged) past that.
pub(crate) fn own_directory(app: &HubApp) -> Option<SpaceRecoveryDirectory> {
    let spaces = crate::scoped_room::recoverable_spaces(app)
        .map_err(|error| tracing::debug!(?error, "spaces: the directory was not read for recovery"))
        .ok()?;
    SpaceRecoveryDirectory::from_entries(entries(app, &spaces, SPACE_DIRECTORY_BOOTSTRAP_HINTS))
}

/// Path 2, a friend's side: the Spaces this account shares with `peer`. Each names this
/// device first; the asker knows its address already.
pub(crate) fn shared_directory(
    app: &Arc<HubApp>,
    peer: AccountId,
) -> Option<SpaceRecoveryDirectory> {
    let spaces = app.scoped_rooms().spaces_shared_with(peer).ok()?;
    SpaceRecoveryDirectory::from_entries(
        spaces
            .iter()
            .map(|space| SpaceRecoveryEntry {
                room_id: space.room_id,
                membership_operation_id: space.membership_operation_id,
                kind: space.kind,
                hints: BoundedVec::new(
                    space
                        .hints
                        .iter()
                        .map(|(account, endpoint)| hint(*account, *endpoint, None, true))
                        .collect(),
                )
                .unwrap_or_default(),
            })
            .collect(),
    )
}

/// Merges `directory`, learned from `source`, into the account's directory as `device` (see
/// the module doc). `reached` is the address `source` answered at, given to its own hint.
/// Returns how many directory records it authored; logs one line either way.
pub(crate) fn merge(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    directory: &SpaceRecoveryDirectory,
    source: SpacesSource,
    reached: Option<&IrohEndpointAddr>,
) -> Result<usize, ()> {
    let state = &app.account_restore.spaces;
    let mut records = Vec::with_capacity(directory.entries.len());
    let (mut spaces, mut groups) = (0_usize, 0_usize);
    for entry in directory.entries.as_slice() {
        if entry.kind == hub_core::room_scoped_control::SpaceKind::GROUP {
            groups += 1;
        } else {
            spaces += 1;
        }
        let mut hints = Vec::with_capacity(entry.hints.len());
        for hint in entry.hints.as_slice() {
            let address = match (source, reached) {
                (SpacesSource::Friend(friend), Some(reached)) if friend == hint.account_id => {
                    Some(reached.clone())
                }
                _ => address(hint),
            };
            if let Some(address) = address {
                state.remember(hint.endpoint_id, address);
            }
            hints.push((hint.account_id, hint.endpoint_id));
        }
        records.push((entry.room_id, entry.membership_operation_id, hints));
    }
    let now_ms = hub_core::time::unix_now_ms_saturating();
    match app
        .scoped_rooms()
        .record_recovered_spaces(device, &records, now_ms)
    {
        Ok(authored) => {
            tracing::info!(
                ?source,
                spaces,
                groups,
                authored,
                "restore: Spaces learned for a words-only restore were merged"
            );
            Ok(authored)
        }
        Err(error) => {
            tracing::info!(
                ?source,
                spaces,
                groups,
                ?error,
                "restore: Spaces learned for a words-only restore were not merged yet"
            );
            Err(())
        }
    }
}

/// Merges the path-1 directories an earlier attempt could not; failures stay kept.
pub(crate) fn merge_pending(app: &Arc<HubApp>, device: &DeviceKeyBundle) {
    for directory in app.account_restore.spaces.take_pending() {
        if merge(app, device, &directory, SpacesSource::MailboxRecord, None).is_err() {
            app.account_restore.spaces.keep_pending(directory);
        }
    }
}

#[cfg(test)]
#[path = "spaces_tests.rs"]
mod tests;

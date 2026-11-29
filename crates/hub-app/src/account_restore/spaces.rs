//! Rank 35: a device restored from the recovery words alone gets its Spaces back.
//!
//! The account's Space list lives in its account core's Space directory, which only a backup
//! or a sibling brings to a new device; a live sibling, found through the sibling locator
//! (`super::sibling_locator`), hands it over with the ordinary sibling sync. Two more sources
//! each hand a restored device the Spaces the account is a member of, and each works when the
//! other does not:
//!
//! 1. **The mailbox recovery record** (`crate::mailbox::restore::current`) carries the
//!    account's directory in its metadata's extension region, encrypted like the rest of the
//!    record. Every device republishes it once Spaces were joined or left, batched behind
//!    [`REPUBLISH_DEBOUNCE`] ([`directory_changed`]), never per event. Only the records the
//!    restore's history selection used are read.
//! 2. **Friends** answer the restored device's root-signed SPACES ask
//!    (`crate::account_backup_buddies`, from `super::relink`) with the Spaces both accounts are
//!    members of: no project server takes part. A friend never names a Space the restored
//!    account is not a member of, and names itself first.
//!
//! # Candidates, not records
//!
//! Nothing a source says is signed into the account's directory: a friend, or a stale or
//! forged copy, could otherwise push the account's real Spaces out of it on every device.
//! What arrives is kept as a local, bounded **candidate** ([`merge`]): the session runtime
//! fetches a candidate Space from its hinted members as it fetches a directory Space it holds
//! nothing of (it shows as syncing), and a member's history must carry the candidate's
//! incarnation to be taken. Only once the fetched governance shows the account a member does
//! the directory's own upkeep record it (`SPACE_DIRECTORY_JOINED`, at the source's join time
//! when it named one), and the candidate goes ([`settle`]). A candidate that never verifies
//! expires after [`CANDIDATE_LIFETIME`].
//!
//! Quotas keep every source to its share: the account's own record holds up to
//! [`SPACE_DIRECTORY_ROOMS`] candidates, each friend up to [`FRIEND_CANDIDATES`] and all
//! friends together up to [`SPACE_DIRECTORY_ROOMS`]; the hint addresses likewise
//! ([`SpaceRecoveryState::address`]). A friend's entries must name the friend first, carry no
//! direct address, and never replace an address the account's own sources gave. Every address
//! is filtered again at the dial ([`dialable`]).
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId},
    limits::{SPACE_DIRECTORY_BOOTSTRAP_HINTS, SPACE_DIRECTORY_ROOMS},
    manifest::DirectRouteAddress,
    space_recovery::{
        SPACE_RECOVERY_DIRECT_ADDRESSES, SPACE_RECOVERY_RELAY_URL_BYTES, SpaceRecoveryDirectory,
        SpaceRecoveryEntry, SpaceRecoveryHint,
    },
};
use hub_net::IrohEndpointAddr;
use serde::{Deserialize, Serialize};

use crate::{HubApp, scoped_room::RecoverableSpace};

/// How long a directory change waits for more before the recovery record is republished.
pub(crate) const REPUBLISH_DEBOUNCE: Duration = Duration::from_secs(30);
/// How long a candidate waits to be verified before it is dropped.
pub(crate) const CANDIDATE_LIFETIME: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// The most candidates one friend may hold.
pub(crate) const FRIEND_CANDIDATES: usize = 256;
/// The most hint addresses the account's own sources may hold, and all friends together.
const SHARE_ADDRESSES: usize = SPACE_DIRECTORY_ROOMS * SPACE_DIRECTORY_BOOTSTRAP_HINTS / 2;
/// The most hint addresses one friend may hold.
const FRIEND_ADDRESSES: usize = FRIEND_CANDIDATES * SPACE_DIRECTORY_BOOTSTRAP_HINTS;
/// The candidates file, under the app's data directory: a restart before they verify keeps them.
const CANDIDATES_FILE: &str = "restore-space-candidates.bin";

/// Where a restored device learned Spaces from, for its log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpacesSource {
    /// Path 1: the account's mailbox recovery record.
    MailboxRecord,
    /// Path 2: a friend sharing them.
    Friend(AccountId),
}

/// Whose share a candidate or an address counts against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Owner {
    /// The account's own source: its recovery record.
    Account,
    Friend(AccountId),
}

impl From<SpacesSource> for Owner {
    fn from(source: SpacesSource) -> Self {
        match source {
            SpacesSource::Friend(friend) => Self::Friend(friend),
            SpacesSource::MailboxRecord => Self::Account,
        }
    }
}

/// How a hint address was learned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Learned {
    /// The answering endpoint was the hinted endpoint: the connection proved the address.
    Replied,
    /// A source only named it.
    Named,
}

/// One Space a source named and governance has not verified yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Candidate {
    room: RoomId,
    incarnation: RoomOperationId,
    hints: Vec<(AccountId, IrohEndpointId)>,
    owner: Owner,
    /// The source's join time; 0 when it named none.
    joined_at_ms: u64,
    added_at_ms: u64,
}

impl Candidate {
    fn live(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.added_at_ms) < CANDIDATE_LIFETIME.as_millis() as u64
    }
}

/// The app's Space recovery state.
#[derive(Default)]
pub(crate) struct SpaceRecoveryState {
    /// Addresses learned with recovered hints, by endpoint, with whose share they count against
    /// and whether that endpoint itself replied with it ([`Learned::Replied`]).
    addresses: Mutex<BTreeMap<IrohEndpointId, (IrohEndpointAddr, Owner, Learned)>>,
    /// The candidates, read from disk on first use.
    candidates: Mutex<Option<Vec<Candidate>>>,
    /// Friends asked for their shared Spaces this run; each is asked once.
    asked: Mutex<BTreeSet<AccountId>>,
    /// A recovery republish is waiting out [`REPUBLISH_DEBOUNCE`].
    republish_pending: AtomicBool,
    /// How many recovery republishes the debounce asked for.
    #[cfg(test)]
    pub(crate) republishes: std::sync::atomic::AtomicU64,
}

impl SpaceRecoveryState {
    /// The address a recovered hint gave for `endpoint`, if any; filter it with [`dialable`].
    pub(crate) fn address(&self, endpoint: IrohEndpointId) -> Option<IrohEndpointAddr> {
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&endpoint)
            .map(|(address, _, _)| address.clone())
    }

    /// Keeps `address` for `endpoint` within `owner`'s share. The address must name `endpoint`
    /// itself. A friend's never replaces one the account's own sources gave, and never one
    /// another friend gave unless the endpoint replied with this one itself while the held one
    /// was only named: a friend's hint is unchecked until the Space's governance verifies, so
    /// one friend naming another's endpoint as its own must not redirect that endpoint.
    fn remember(
        &self,
        endpoint: IrohEndpointId,
        address: IrohEndpointAddr,
        owner: Owner,
        learned: Learned,
    ) {
        if address.id.as_bytes() != endpoint.as_bytes() {
            return;
        }
        let mut addresses = self
            .addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((_, held, held_learned)) = addresses.get(&endpoint) {
            if *held == Owner::Account && owner != Owner::Account {
                return;
            }
            if *held == owner || owner == Owner::Account {
                addresses.insert(endpoint, (address, owner, learned));
                return;
            }
            if !(learned == Learned::Replied && *held_learned == Learned::Named) {
                return;
            }
        }
        let count = |matches: &dyn Fn(Owner) -> bool| {
            addresses
                .values()
                .filter(|(_, held, _)| matches(*held))
                .count()
        };
        let fits = match owner {
            Owner::Account => count(&|held| held == Owner::Account) < SHARE_ADDRESSES,
            Owner::Friend(_) => {
                count(&|held| held == owner) < FRIEND_ADDRESSES
                    && count(&|held| held != Owner::Account) < SHARE_ADDRESSES
            }
        };
        if fits {
            addresses.insert(endpoint, (address, owner, learned));
        }
    }

    /// Whether `friend` was asked for its shared Spaces this run; marks it asked.
    pub(crate) fn note_asked(&self, friend: AccountId) -> bool {
        !self
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(friend)
    }

    /// Forgets that `friend` was asked: its ask failed and is tried again.
    pub(crate) fn forget_asked(&self, friend: AccountId) {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&friend);
    }

    /// Whether `friend` was asked already this run.
    pub(crate) fn was_asked(&self, friend: AccountId) -> bool {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&friend)
    }

    fn with_candidates<T>(
        &self,
        data_dir: &Path,
        work: impl FnOnce(&mut Vec<Candidate>) -> T,
    ) -> T {
        let mut held = self
            .candidates
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let candidates = held.get_or_insert_with(|| load(data_dir));
        work(candidates)
    }
}

fn load(data_dir: &Path) -> Vec<Candidate> {
    hub_store::data_key::read_document(data_dir, CANDIDATES_FILE)
        .and_then(|bytes| postcard::from_bytes::<Vec<Candidate>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .take(SPACE_DIRECTORY_ROOMS * 2)
        .collect()
}

fn save(data_dir: &Path, candidates: &[Candidate]) {
    let saved = (|| {
        if candidates.is_empty() {
            let _ = std::fs::remove_file(data_dir.join(CANDIDATES_FILE));
            return Ok(());
        }
        let bytes = postcard::to_allocvec(candidates).map_err(std::io::Error::other)?;
        hub_store::data_key::write_document(data_dir, CANDIDATES_FILE, &bytes)
    })();
    if let Err(error) = saved {
        tracing::debug!(%error, "restore: the Space candidates were not saved");
    }
}

/// The account's directory changed on this device: the recovery record is republished once
/// [`REPUBLISH_DEBOUNCE`] has passed, however many changes come meanwhile.
pub(crate) fn directory_changed(app: &Arc<HubApp>) {
    let state = &app.account_restore.spaces;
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
/// one relay and at most two direct addresses, relay-only when `relay_only`.
pub(crate) fn hint(
    account: AccountId,
    endpoint: IrohEndpointId,
    address: Option<&IrohEndpointAddr>,
    relay_only: bool,
) -> SpaceRecoveryHint {
    let relay_url = address
        .and_then(|address| address.relay_urls().next())
        .map(ToString::to_string)
        .filter(|url| url.len() <= SPACE_RECOVERY_RELAY_URL_BYTES)
        .and_then(|url| BoundedString::new(url).ok());
    let direct = if relay_only {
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

/// Where `hint` says its device is, its direct addresses left out when `relay_only`; `None`
/// when that leaves no address.
fn address(hint: &SpaceRecoveryHint, relay_only: bool) -> Option<IrohEndpointAddr> {
    let mut address = hub_net::endpoint_addr_from_device_route(hint.endpoint_id, None).ok()?;
    if let Some(relay) = hint
        .relay_url
        .as_ref()
        .and_then(|url| url.as_str().parse::<hub_net::IrohRelayUrl>().ok())
    {
        address = address.with_relay_url(relay);
    }
    if !relay_only {
        for direct in hint.direct_addresses.as_slice() {
            let socket = match *direct {
                DirectRouteAddress::Ipv4 { octets, port } => {
                    std::net::SocketAddr::from((octets, port))
                }
                DirectRouteAddress::Ipv6 { octets, port } => {
                    std::net::SocketAddr::from((octets, port))
                }
            };
            address = address.with_ip_addr(socket);
        }
    }
    (!address.is_empty()).then_some(address)
}

/// What a dial toward a recovered hint may use of `remote`, as for any address a stranger
/// named: no private or LAN address, only relays `relay_allowed` trusts, and relays alone
/// while this device runs in privacy mode (`privacy`).
pub(crate) fn dialable(
    remote: IrohEndpointAddr,
    privacy: bool,
    relay_allowed: impl Fn(&hub_net::IrohRelayUrl) -> bool,
) -> IrohEndpointAddr {
    let mut remote = hub_net::without_private_addresses(remote);
    let relays: Vec<_> = remote.relay_urls().cloned().collect();
    let ips: Vec<_> = if privacy {
        Vec::new()
    } else {
        remote.ip_addrs().copied().collect()
    };
    let mut kept = IrohEndpointAddr::new(remote.id);
    for relay in relays.into_iter().filter(|relay| relay_allowed(relay)) {
        kept = kept.with_relay_url(relay);
    }
    for ip in ips {
        kept = kept.with_ip_addr(ip);
    }
    remote = kept;
    remote
}

/// Whether this device's endpoint runs in privacy mode, so what it shares and dials of hints
/// is relay-only.
pub(crate) fn privacy(app: &HubApp) -> bool {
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
            joined_at_ms: space.joined_at_ms,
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
/// device first, with no address: the asker knows where it reached it.
pub(crate) fn shared_directory(
    app: &Arc<HubApp>,
    peer: AccountId,
) -> Option<SpaceRecoveryDirectory> {
    let spaces = app.scoped_rooms().spaces_shared_with(peer).ok()?;
    SpaceRecoveryDirectory::from_entries(
        spaces
            .iter()
            .take(FRIEND_CANDIDATES)
            .map(|space| SpaceRecoveryEntry {
                room_id: space.room_id,
                membership_operation_id: space.membership_operation_id,
                kind: space.kind,
                joined_at_ms: 0,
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

/// Keeps `directory`, learned from `source`, as candidates within the source's share (see the
/// module doc); `reached` is the address a friend answered at, given to its own hint, relay
/// only. A friend's entry that does not name the friend first is refused. The session runtime
/// is told of every candidate Space. Returns how many candidates are new; logs one line.
pub(crate) fn merge(
    app: &Arc<HubApp>,
    directory: &SpaceRecoveryDirectory,
    source: SpacesSource,
    reached: Option<&IrohEndpointAddr>,
) -> usize {
    let state = &app.account_restore.spaces;
    let owner = Owner::from(source);
    // A words-only restore merges before its identity exists: the account it restores is the
    // local one then.
    let local = app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .map(|identity| identity.account_id())
        .or_else(|| {
            app.store()
                .pending_account_restore()
                .ok()
                .flatten()
                .map(|status| status.account_id)
        });
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let mut incoming = Vec::new();
    let mut refused = 0_usize;
    for entry in directory.entries.as_slice() {
        let first = entry.hints.as_slice().first().map(|hint| hint.account_id);
        if let SpacesSource::Friend(friend) = source
            && first != Some(friend)
        {
            refused += 1;
            continue;
        }
        let mut hints = Vec::with_capacity(entry.hints.len());
        for hint in entry.hints.as_slice() {
            if Some(hint.account_id) == local {
                continue;
            }
            // Until a candidate's governance verifies, a friend's answer may
            // name only the friend itself: later hints must not make the
            // restored device dial strangers chosen by that friend.
            if let SpacesSource::Friend(friend) = source
                && hint.account_id != friend
            {
                continue;
            }
            // The address a friend's reply came over stands only for the endpoint that replied;
            // a hint naming any other endpoint gets what the hint itself says, relay-only.
            let (address, learned) = match (source, reached) {
                (SpacesSource::Friend(friend), Some(reached))
                    if friend == hint.account_id
                        && reached.id.as_bytes() == hint.endpoint_id.as_bytes() =>
                {
                    let mut relayed = IrohEndpointAddr::new(reached.id);
                    for relay in reached.relay_urls() {
                        relayed = relayed.with_relay_url(relay.clone());
                    }
                    ((!relayed.is_empty()).then_some(relayed), Learned::Replied)
                }
                (SpacesSource::Friend(_), _) => (address(hint, true), Learned::Named),
                _ => (address(hint, false), Learned::Named),
            };
            if let Some(address) = address {
                state.remember(hint.endpoint_id, address, owner, learned);
            }
            hints.push((hint.account_id, hint.endpoint_id));
        }
        incoming.push(Candidate {
            room: entry.room_id,
            incarnation: entry.membership_operation_id,
            hints,
            owner,
            joined_at_ms: entry.joined_at_ms,
            added_at_ms: now_ms,
        });
    }
    let data_dir = app.store().data_dir().to_path_buf();
    let (added, over, rooms) = state.with_candidates(&data_dir, |candidates| {
        candidates.retain(|candidate| candidate.live(now_ms));
        let (mut added, mut over) = (0_usize, 0_usize);
        let mut rooms = BTreeSet::new();
        for candidate in incoming {
            rooms.insert(candidate.room);
            if let Some(held) = candidates.iter_mut().find(|held| {
                held.room == candidate.room
                    && held.incarnation == candidate.incarnation
                    && held.owner == candidate.owner
            }) {
                held.hints = candidate.hints;
                held.joined_at_ms = held.joined_at_ms.max(candidate.joined_at_ms);
                continue;
            }
            let own = |held: &&Candidate| held.owner == candidate.owner;
            let fits = match candidate.owner {
                Owner::Account => candidates.iter().filter(own).count() < SPACE_DIRECTORY_ROOMS,
                Owner::Friend(_) => {
                    candidates.iter().filter(own).count() < FRIEND_CANDIDATES
                        && candidates
                            .iter()
                            .filter(|held| held.owner != Owner::Account)
                            .count()
                            < SPACE_DIRECTORY_ROOMS
                }
            };
            if fits {
                candidates.push(candidate);
                added += 1;
            } else {
                over += 1;
            }
        }
        save(&data_dir, candidates);
        (added, over, rooms)
    });
    for room in &rooms {
        app.scoped_room_runtime.mark_room(*room);
    }
    tracing::info!(
        ?source,
        named = directory.entries.len(),
        added,
        over_share = over,
        refused,
        "restore: Spaces learned for a words-only restore are kept until their history verifies"
    );
    added
}

/// The unexpired candidate incarnations of `room`, each with its hinted members.
pub(crate) fn candidates_for(
    app: &HubApp,
    room: RoomId,
) -> Vec<(RoomOperationId, Vec<(AccountId, IrohEndpointId)>)> {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    app.account_restore
        .spaces
        .with_candidates(app.store().data_dir(), |candidates| {
            candidates
                .iter()
                .filter(|candidate| candidate.room == room && candidate.live(now_ms))
                .map(|candidate| (candidate.incarnation, candidate.hints.clone()))
                .collect()
        })
}

/// The rooms of every unexpired candidate.
pub(crate) fn candidate_rooms(app: &HubApp) -> BTreeSet<RoomId> {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    app.account_restore
        .spaces
        .with_candidates(app.store().data_dir(), |candidates| {
            candidates
                .iter()
                .filter(|candidate| candidate.live(now_ms))
                .map(|candidate| candidate.room)
                .collect()
        })
}

/// The earliest join time a source named for `incarnation` of `room`, if any.
pub(crate) fn candidate_joined_at(
    app: &HubApp,
    room: RoomId,
    incarnation: RoomOperationId,
) -> Option<u64> {
    app.account_restore
        .spaces
        .with_candidates(app.store().data_dir(), |candidates| {
            candidates
                .iter()
                .filter(|candidate| {
                    candidate.room == room
                        && candidate.incarnation == incarnation
                        && candidate.joined_at_ms > 0
                })
                .map(|candidate| candidate.joined_at_ms)
                .min()
        })
}

/// Drops the candidates `settled` says are done -- verified and recorded, ended, or listed by
/// the directory already -- and the expired ones.
pub(crate) fn settle(app: &HubApp, settled: impl Fn(RoomId, RoomOperationId) -> bool) {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let data_dir = app.store().data_dir().to_path_buf();
    app.account_restore
        .spaces
        .with_candidates(&data_dir, |candidates| {
            let before = candidates.len();
            candidates.retain(|candidate| {
                candidate.live(now_ms) && !settled(candidate.room, candidate.incarnation)
            });
            if candidates.len() != before {
                tracing::info!(
                    settled = before - candidates.len(),
                    left = candidates.len(),
                    "restore: recovered Space candidates settled"
                );
                save(&data_dir, candidates);
            }
        });
}

/// Drops every candidate and every address learned with them: an abandoned restore installed
/// nothing, so what its sources named belongs to no account on this device.
pub(crate) fn clear(app: &HubApp) {
    let state = &app.account_restore.spaces;
    state
        .addresses
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let data_dir = app.store().data_dir().to_path_buf();
    state.with_candidates(&data_dir, |candidates| {
        candidates.clear();
        save(&data_dir, candidates);
    });
}

#[cfg(test)]
#[path = "spaces_tests.rs"]
mod tests;

//! Test-only seams for the bot swarm (`apps/yappers-swarm`): its spammer
//! bots (P-SPAM-DEFENSE-2 section 5) and its fault schedule (audit
//! assurance item AS-2), compiled only with the `swarm-hooks` feature, which
//! no shipped build enables. The network and storage faults live in
//! `hub_net::swarm_hooks` and `hub_store::swarm_hooks`; this module keeps
//! the modified-client switches below and the corrupted backup offer
//! ([`set_corrupt_backup_offers`]).
//!
//! For the bloat report it also reads out what this process measured:
//! [`cpu_paths`], the hot paths' phase timers (`scoped_room::metrics`),
//! [`catch_up`], the history pages and pull answers this device received,
//! which a newcomer's catch-up consists of, and [`presence_members`], the
//! most members a presence tick walked.
//!
//! A spammer bot stands for a modified client: it skips refusals an honest
//! client makes before it signs anything, so the swarm can check that every
//! honest receiver enforces the rule on its own. Each switch below names one
//! client-side refusal. All are off until a bot turns them on, and only the
//! swarm's spammer bots do, so a build with the feature behaves exactly as
//! one without it until then.
//!
//! - [`SKIP_PACING`]: `ScopedRoomUseCases::refuse_paced_send` (slow mode,
//!   the per-author rate limit and the new-member wait). Readers judge a
//!   paced create where it rests (`hub_room::content_moderation`).
//! - [`SKIP_NEWCOMER_CONTENT`]: newcomer probation's refusal of links, more
//!   than `NEWCOMER_MENTIONS` mentions and attachments (`probation`).
//!   Readers mark such a message `newcomer` and show it accordingly.
//! - [`SKIP_CREATION_LIMITS`]: a channel creation's signed-time rate
//!   refusal and the creation bucket an honest device opens before it fills
//!   (`scoped_room::create_channel`). Readers leave the creations past the
//!   bucket ineffective (`hub_room::governance`).
//! - [`SKIP_NEWCOMER_FRIEND_REQUEST`]: newcomer probation's refusal of a
//!   friend request to a Space member who is not a friend
//!   (`AccountShortCodeClient::member_friend_invite`). The member's device
//!   hands a member on probation no friend invite
//!   (`scoped_room::member_profiles`'s `member_invite_for`, R-FRIEND-1), and
//!   does not count one as sharing a Space (`friend_request_policy`).

use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

/// Skip the composer's pacing refusal (see the module doc).
pub const SKIP_PACING: u8 = 1 << 0;
/// Skip newcomer probation's refusal of links, mentions and attachments.
pub const SKIP_NEWCOMER_CONTENT: u8 = 1 << 1;
/// Skip newcomer probation's refusal of a friend request to a member.
pub const SKIP_NEWCOMER_FRIEND_REQUEST: u8 = 1 << 2;
/// Skip a Yapp live session's own byte bucket (`scoped_room::app_live`): a
/// hostile sender over its budget, which every receiver must drop.
pub const SKIP_REALTIME_BUCKET: u8 = 1 << 3;
/// Skip a channel creation's own limits (`ScopedRoomUseCases::create_channel`): the signed-time
/// rate refusal and the `CREATION_BUCKET_OPENED` record an honest device signs before its
/// creation bucket fills. A flood past the bucket, which every receiver must leave ineffective.
pub const SKIP_CREATION_LIMITS: u8 = 1 << 4;
/// Every switch.
pub const ALL: u8 = SKIP_PACING
    | SKIP_NEWCOMER_CONTENT
    | SKIP_NEWCOMER_FRIEND_REQUEST
    | SKIP_REALTIME_BUCKET
    | SKIP_CREATION_LIMITS;

static MODIFIED_CLIENT: AtomicU8 = AtomicU8::new(0);
/// The publisher's actual room at refusal time. A leaf may have no upload
/// budget or no picture yet, so the shape alone cannot establish capacity.
static SCREEN_REFUSALS: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());

pub(crate) fn note_screen_refusal(device: hub_core::ids::DeviceId, room: bool) {
    let mut refusals = SCREEN_REFUSALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if refusals.len() >= 1024 {
        refusals.pop_first();
    }
    refusals.insert(sync_trace_hex(device.as_bytes()), room);
}

pub fn reset_screen_refusals() {
    SCREEN_REFUSALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

#[must_use]
pub fn screen_refusals() -> BTreeMap<String, bool> {
    SCREEN_REFUSALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Signed relationship events authored by this process. Probes use it as a
/// work counter independent of wall time.
static RELATIONSHIP_EVENTS: AtomicU64 = AtomicU64::new(0);
/// Delivery id -> `(store id, copy id)` pairs.
type DeliveryCopies = BTreeMap<[u8; 16], Vec<([u8; 16], [u8; 32])>>;
/// Delivery id -> `(store id, copy id)` pairs prepared by this process.
static DELIVERY_COPIES: Mutex<DeliveryCopies> = Mutex::new(BTreeMap::new());
/// A mirror role the next harness-created join link names (see
/// `scoped_room::join_link`'s creator); none until a bot sets one.
static JOIN_LINK_MIRROR_ROLE: Mutex<Option<hub_core::ids::RoomOperationId>> = Mutex::new(None);

/// Test-only: the mirror role the next join link this process creates names.
/// A bot sets it, creates the link, then clears it; product links never name
/// one.
pub fn set_join_link_mirror_role(role: Option<hub_core::ids::RoomOperationId>) {
    *JOIN_LINK_MIRROR_ROLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = role;
}

pub(crate) fn join_link_mirror_role() -> Option<hub_core::ids::RoomOperationId> {
    *JOIN_LINK_MIRROR_ROLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Sets the client-side refusals this process skips, as a bit set of the
/// constants above (0 restores an honest client).
pub fn set_modified_client(flags: u8) {
    MODIFIED_CLIENT.store(flags & ALL, Ordering::Release);
}

/// The client-side refusals this process skips.
#[must_use]
pub fn modified_client() -> u8 {
    MODIFIED_CLIENT.load(Ordering::Acquire)
}

/// Counts one signed relationship event authored by this process.
pub(crate) fn note_relationship_event() {
    RELATIONSHIP_EVENTS.fetch_add(1, Ordering::Relaxed);
}

/// Signed relationship events authored by this process.
#[must_use]
pub fn relationship_event_count() -> u64 {
    RELATIONSHIP_EVENTS.load(Ordering::Acquire)
}

/// Records one copy prepared for a delivery, including the per-store retry
/// copies a mailbox switch creates.
pub(crate) fn note_delivery_copy(
    delivery: hub_core::ids::DeliveryId,
    store: hub_core::mailbox::ids::StoreId,
    copy: hub_core::mailbox::ids::CopyId,
) {
    let mut map = DELIVERY_COPIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let rows = map.entry(*delivery.as_bytes()).or_default();
    let row = (*store.as_bytes(), *copy.as_bytes());
    if !rows.contains(&row) {
        rows.push(row);
    }
}

fn lower_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

/// Every `(store, copy)` this process prepared for `delivery` (hex).
pub fn delivery_copies(delivery: &str) -> Result<serde_json::Value, String> {
    let decoded = data_encoding::HEXLOWER
        .decode(delivery.as_bytes())
        .map_err(|_| "delivery id is not hex".to_owned())?;
    let delivery: [u8; 16] = decoded
        .try_into()
        .map_err(|_| "delivery id length".to_owned())?;
    let map = DELIVERY_COPIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let copies: Vec<_> = map
        .get(&delivery)
        .into_iter()
        .flatten()
        .map(|(store, copy)| {
            serde_json::json!({
                "storeId": lower_hex(store),
                "copyId": lower_hex(copy),
            })
        })
        .collect();
    Ok(serde_json::json!({"copies": copies}))
}

/// The pending inbound friend-request slots this account holds, bounded by
/// the product window. A probe reads it after a stranger burst.
pub fn pending_friend_requests(app: &crate::HubApp) -> Result<u64, String> {
    let account = app
        .store()
        .local_identity()
        .map_err(|error| error.to_string())?
        .map(|identity| identity.account_id())
        .ok_or("account missing")?;
    let (view, _) = app
        .friend_view(account, crate::SettleWait::Skip)
        .map_err(|error| error.to_string())?;
    Ok(view.pending_inbound_slots() as u64)
}

/// Builds the message-clock server estimate a probe needs without waiting
/// for a real mailbox sample. `None` clears it.
pub fn set_message_clock_offset(app: &crate::HubApp, offset_ms: Option<i64>) {
    app.message_clock
        .set(offset_ms, hub_core::time::unix_now_ms_saturating());
}

/// Read-only: the relationship lane events `owner`'s device holds for `peer`, grouped by the
/// peer's author device. Two distinct events at one lane sequence are reported as a fork, which
/// is what a recovery that reused the old device identity would leave at every friend. A
/// friend request `peer` sent is kept as a request record, not a lane event, so `requests`
/// counts those: a friend that only ever took `peer`'s requests holds none of its lane events.
pub fn relationship_lane_evidence(
    app: &crate::HubApp,
    owner: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
) -> Result<serde_json::Value, String> {
    use std::collections::{BTreeMap, BTreeSet};

    use hub_core::{
        codec::decode_canonical_body, relationship::SignedRelationshipEvent,
        relationship_publication::RelationshipDocumentRecordKind,
    };
    use hub_store::RelationshipDocumentDescriptor;
    use hub_viewbase::RelationshipDocument;

    type LanePositions = BTreeMap<(u32, u32), BTreeSet<String>>;
    let mut lanes: BTreeMap<(String, u32), LanePositions> = BTreeMap::new();
    let mut events = 0_u64;
    let mut requests = 0_u64;
    for entry in app
        .store()
        .documents()
        .catalog_entries(owner)
        .map_err(|error| error.to_string())?
    {
        let Some(id_body) = entry.descriptor.relationship else {
            continue;
        };
        if id_body.owner_account != owner || id_body.peer_account != peer {
            continue;
        }
        let descriptor = RelationshipDocumentDescriptor::new(id_body.clone())
            .map_err(|error| error.to_string())?;
        let Some(snapshot) = app
            .store()
            .documents()
            .get_relationship(&descriptor)
            .map_err(|error| error.to_string())?
        else {
            continue;
        };
        let mut document = RelationshipDocument::load(id_body, &snapshot.bytes)
            .map_err(|error| error.to_string())?;
        for record in document.records().map_err(|error| error.to_string())? {
            if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
                if decode_canonical_body::<hub_core::mailbox::request::RequestPlain>(
                    record.value.as_slice(),
                )
                .is_ok_and(|request| request.sender == peer && request.recipient == owner)
                {
                    requests += 1;
                }
                continue;
            }
            if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
                continue;
            }
            let Ok(event) =
                decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
            else {
                continue;
            };
            let body = event.unsigned.id_body;
            if body.account_id != peer || body.peer_account != owner {
                continue;
            }
            events += 1;
            lanes
                .entry((
                    sync_trace_hex(body.author_device_id.as_bytes()),
                    body.author_device_generation,
                ))
                .or_default()
                .entry(body.lane_position())
                .or_default()
                .insert(sync_trace_hex(event.unsigned.event_id.as_bytes()));
        }
    }
    let mut forked = Vec::new();
    let mut devices = Vec::new();
    for ((device_id, generation), sequences) in lanes {
        let forks = sequences
            .iter()
            .filter(|(_, event_ids)| event_ids.len() > 1)
            .map(|((lane_epoch, lane_seq), event_ids)| {
                serde_json::json!({
                    "laneEpoch": lane_epoch,
                    "laneSeq": lane_seq,
                    "eventIds": event_ids.iter().collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>();
        forked.extend(forks.iter().cloned());
        devices.push(serde_json::json!({
            "deviceId": device_id,
            "deviceGeneration": generation,
            "laneCount": sequences.len(),
            "forks": forks,
        }));
    }
    Ok(serde_json::json!({
        "peer": sync_trace_hex(peer.as_bytes()),
        "events": events,
        "requests": requests,
        "devices": devices,
        "forks": forked,
    }))
}

/// Whether this process skips the refusal `flag` names.
pub(crate) fn skips(flag: u8) -> bool {
    modified_client() & flag != 0
}

/// One sample of a running attachment swarm: the GETs in flight and the
/// bytes they cover but have not received yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmSample {
    pub elapsed_ms: u64,
    pub gets: u32,
    pub window_bytes: u64,
}

struct SwarmTrace {
    last_ms: u64,
    samples: Vec<SwarmSample>,
    enabled: bool,
}

static SWARM_TRACE: Mutex<Option<SwarmTrace>> = Mutex::new(None);

/// Starts a fresh in-flight trace for the next fetch this process runs.
pub fn start_swarm_trace() {
    *SWARM_TRACE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(SwarmTrace {
        last_ms: 0,
        samples: Vec::new(),
        enabled: true,
    });
}

/// Records the swarm's state at `elapsed`; at most one sample per 25 ms.
pub(crate) fn note_swarm_state(elapsed: Duration, gets: usize, window_bytes: u64) {
    let mut trace = SWARM_TRACE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(trace) = trace.as_mut().filter(|trace| trace.enabled) else {
        return;
    };
    let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    if !trace.samples.is_empty() && elapsed_ms < trace.last_ms.saturating_add(25)
        || trace.samples.len() >= 2_000
    {
        return;
    }
    trace.last_ms = elapsed_ms;
    trace.samples.push(SwarmSample {
        elapsed_ms,
        gets: u32::try_from(gets).unwrap_or(u32::MAX),
        window_bytes,
    });
}

/// The samples of the last traced fetch, and stops tracing.
#[must_use]
pub fn swarm_trace() -> Vec<SwarmSample> {
    let mut trace = SWARM_TRACE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(trace) = trace.as_mut() else {
        return Vec::new();
    };
    trace.enabled = false;
    trace.samples.clone()
}

/// The path a DM file fetch used: direct, relayed, or both over its sources,
/// and the least round trip seen on a selected path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmTransferPath {
    pub direct: bool,
    pub relayed: bool,
    pub rtt_ms: Option<u32>,
}

static DM_TRANSFER_PATH: Mutex<Option<DmTransferPath>> = Mutex::new(None);

/// Clears the path the last DM fetch used.
pub fn reset_dm_transfer_path() {
    *DM_TRANSFER_PATH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// The path the last DM fetch used, when one finished.
#[must_use]
pub fn dm_transfer_path() -> Option<DmTransferPath> {
    *DM_TRANSFER_PATH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Notes the selected path and its round trip after a DM source delivered.
pub(crate) fn note_dm_transfer(connection: &iroh::endpoint::Connection) {
    let paths = connection.paths();
    let selected = paths.iter().find(|path| path.is_selected());
    let rtt = selected
        .as_ref()
        .and_then(|path| connection.rtt(path.id()))
        .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX));
    let mut guard = DM_TRANSFER_PATH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let stats = guard.get_or_insert_default();
    match &selected {
        Some(path) if path.is_ip() => stats.direct = true,
        Some(path) if path.is_relay() => stats.relayed = true,
        _ => {}
    }
    stats.rtt_ms = match (stats.rtt_ms, rtt) {
        (Some(known), Some(new)) => Some(known.min(new)),
        (known, new) => known.or(new),
    };
}

static CORRUPT_BACKUP_OFFERS: AtomicBool = AtomicBool::new(false);
static CORRUPTED_OFFERS: AtomicU64 = AtomicU64::new(0);

const SYNC_TRACE_LIMIT: u64 = 8192;
static SYNC_TRACE_EVENTS: AtomicU64 = AtomicU64::new(0);

/// Opt-in metadata trace for one fault investigation. Filters are full hexadecimal IDs;
/// unset filters include every actual key. Unknown-channel control frames remain observable.
pub(crate) fn sync_trace_enabled() -> bool {
    tracing::enabled!(target: "hub_sync_trace", tracing::Level::DEBUG)
        && SYNC_TRACE_EVENTS.load(Ordering::Relaxed) <= SYNC_TRACE_LIMIT
}

pub(crate) fn sync_trace_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

pub(crate) fn sync_trace_allowed(
    room: Option<hub_core::ids::RoomId>,
    channel: Option<hub_core::ids::RoomChannelId>,
) -> bool {
    use std::sync::OnceLock;
    static ROOM: OnceLock<Option<String>> = OnceLock::new();
    static CHANNEL: OnceLock<Option<String>> = OnceLock::new();
    if !sync_trace_enabled() {
        return false;
    }
    let room_filter = ROOM.get_or_init(|| std::env::var("HUB_SWARM_SYNC_TRACE_ROOM").ok());
    let channel_filter = CHANNEL.get_or_init(|| std::env::var("HUB_SWARM_SYNC_TRACE_CHANNEL").ok());
    if room
        .zip(room_filter.as_ref())
        .is_some_and(|(id, filter)| !sync_trace_hex(id.as_bytes()).eq_ignore_ascii_case(filter))
        || channel
            .zip(channel_filter.as_ref())
            .is_some_and(|(id, filter)| !sync_trace_hex(id.as_bytes()).eq_ignore_ascii_case(filter))
    {
        return false;
    }
    match SYNC_TRACE_EVENTS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
        (count <= SYNC_TRACE_LIMIT).then_some(count + 1)
    }) {
        Ok(count) if count < SYNC_TRACE_LIMIT => true,
        Ok(_) => {
            tracing::warn!(target: "hub_sync_trace", limit = SYNC_TRACE_LIMIT, "sync trace event cap reached");
            false
        }
        Err(_) => false,
    }
}

/// While on, every backup this process offers a backup buddy goes out with
/// one byte flipped: the buddy must refuse it and keep the copy it holds.
pub fn set_corrupt_backup_offers(on: bool) {
    CORRUPT_BACKUP_OFFERS.store(on, Ordering::Release);
}

/// Backup offers corrupted so far in this process.
#[must_use]
pub fn corrupted_backup_offers() -> u64 {
    CORRUPTED_OFFERS.load(Ordering::Acquire)
}

/// The file a backup offer sends: `file`, or a corrupted copy of it.
pub(crate) fn backup_offer(file: &[u8]) -> Cow<'_, [u8]> {
    if !CORRUPT_BACKUP_OFFERS.load(Ordering::Acquire) || file.is_empty() {
        return Cow::Borrowed(file);
    }
    CORRUPTED_OFFERS.fetch_add(1, Ordering::AcqRel);
    let mut corrupted = file.to_vec();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0x5a;
    Cow::Owned(corrupted)
}

/// One measured path's totals since this process started: the calls, their
/// elapsed nanoseconds in all and the slowest one's (see
/// `scoped_room::metrics` for what each path brackets and which nest).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathTotals {
    pub name: &'static str,
    pub calls: u64,
    pub total_nanos: u64,
    pub max_nanos: u64,
}

/// Every measured path's totals, in the phase timers' fixed order.
#[must_use]
pub fn cpu_paths() -> Vec<PathTotals> {
    crate::scoped_room::metrics::snapshot()
        .into_iter()
        .map(|(name, phase)| PathTotals {
            name,
            calls: phase.calls,
            total_nanos: phase.total_nanos,
            max_nanos: phase.max_nanos,
        })
        .collect()
}

/// The entries of the app's big in-memory tables by name (the Space
/// runtime's: authorities, pending buffers, keys, gossip and presence
/// state), for the memory breakdown.
#[must_use]
pub fn memory_components(app: &crate::HubApp) -> Vec<(&'static str, u64)> {
    app.scoped_room_runtime
        .swarm_memory_components()
        .into_iter()
        .map(|(name, entries)| (name, u64::try_from(entries).unwrap_or(u64::MAX)))
        .collect()
}

static PRESENCE_MEMBERS: AtomicU64 = AtomicU64::new(0);

/// The most members a presence tick walked so far (the
/// `presence_member_walk` path's size).
#[must_use]
pub fn presence_members() -> u64 {
    PRESENCE_MEMBERS.load(Ordering::Relaxed)
}

static APP_LIVE_FRAMES_SEEN: AtomicU64 = AtomicU64::new(0);

/// How many Yapp live frames this device's sessions were handed at all,
/// whether or not it joined their instance: a device that joined none must
/// see none (`--coverage app-live`).
#[must_use]
pub fn app_live_frames_seen() -> u64 {
    APP_LIVE_FRAMES_SEEN.load(Ordering::Relaxed)
}

/// Notes one Yapp live frame a session was handed.
pub(crate) fn note_app_live_frame() {
    APP_LIVE_FRAMES_SEEN.fetch_add(1, Ordering::Relaxed);
}

/// Notes the members one presence tick walked.
pub(crate) fn note_presence_members(members: usize) {
    PRESENCE_MEMBERS.fetch_max(
        u64::try_from(members).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

static HISTORY_PAGES: AtomicU64 = AtomicU64::new(0);
static HISTORY_PAGE_BYTES: AtomicU64 = AtomicU64::new(0);
static FIRST_HISTORY_PAGE_MS: AtomicU64 = AtomicU64::new(0);
static LAST_HISTORY_PAGE_MS: AtomicU64 = AtomicU64::new(0);
static HISTORY_PAGE_SEEDS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static GOVERNANCE_CLOSED_MS: AtomicU64 = AtomicU64::new(0);
static FIRST_MESSAGE_MS: AtomicU64 = AtomicU64::new(0);
static FIRST_MESSAGE_FROM_HISTORY: AtomicBool = AtomicBool::new(false);
static FIRST_LIVE_MESSAGE_MS: AtomicU64 = AtomicU64::new(0);
static BYTES_AT_FIRST_SCREEN: AtomicU64 = AtomicU64::new(0);
static PASS_DONE_MS: AtomicU64 = AtomicU64::new(0);
static PULL_ANSWERS: AtomicU64 = AtomicU64::new(0);
static PULL_OPERATIONS: AtomicU64 = AtomicU64::new(0);
static PULL_BYTES: AtomicU64 = AtomicU64::new(0);
static FIRST_PULL_ANSWER_MS: AtomicU64 = AtomicU64::new(0);
static LAST_PULL_ANSWER_MS: AtomicU64 = AtomicU64::new(0);

/// What this process received of Space history: the ranged history pages
/// its backfill took (`scoped_room::history_backfill`) and the pull answers
/// (`OpsPush`) its sessions received, with their bytes and when the first
/// and the last came (ms since the epoch, 0 for none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CatchUp {
    pub history_pages: u64,
    pub history_page_bytes: u64,
    pub first_history_page_ms: u64,
    pub last_history_page_ms: u64,
    pub pull_answers: u64,
    pub pull_operations: u64,
    pub pull_bytes: u64,
    pub first_pull_answer_ms: u64,
    pub last_pull_answer_ms: u64,
}

/// What this process received of Space history so far.
#[must_use]
pub fn catch_up() -> CatchUp {
    CatchUp {
        history_pages: HISTORY_PAGES.load(Ordering::Relaxed),
        history_page_bytes: HISTORY_PAGE_BYTES.load(Ordering::Relaxed),
        first_history_page_ms: FIRST_HISTORY_PAGE_MS.load(Ordering::Relaxed),
        last_history_page_ms: LAST_HISTORY_PAGE_MS.load(Ordering::Relaxed),
        pull_answers: PULL_ANSWERS.load(Ordering::Relaxed),
        pull_operations: PULL_OPERATIONS.load(Ordering::Relaxed),
        pull_bytes: PULL_BYTES.load(Ordering::Relaxed),
        first_pull_answer_ms: FIRST_PULL_ANSWER_MS.load(Ordering::Relaxed),
        last_pull_answer_ms: LAST_PULL_ANSWER_MS.load(Ordering::Relaxed),
    }
}

/// S7/S8's join probe: when a joiner's governance closed, the first message
/// and the first live message reached its projection, each history page's
/// lowest seed time, the bytes it had taken by the first screen, and when
/// its pass finished. Milliseconds since the epoch; 0 means not yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JoinProbe {
    pub governance_closed_ms: u64,
    pub first_message_ms: u64,
    /// Whether the first message came from a history page rather than live.
    pub first_message_from_history: bool,
    pub first_live_message_ms: u64,
    pub page_seed_times_ms: Vec<u64>,
    pub bytes_at_first_screen: u64,
    pub pass_done_ms: u64,
}

/// This process's join probe (see [`JoinProbe`]). A run resets it before the
/// join it measures.
#[must_use]
pub fn join_probe() -> JoinProbe {
    JoinProbe {
        governance_closed_ms: GOVERNANCE_CLOSED_MS.load(Ordering::Relaxed),
        first_message_ms: FIRST_MESSAGE_MS.load(Ordering::Relaxed),
        first_message_from_history: FIRST_MESSAGE_FROM_HISTORY.load(Ordering::Relaxed),
        first_live_message_ms: FIRST_LIVE_MESSAGE_MS.load(Ordering::Relaxed),
        page_seed_times_ms: HISTORY_PAGE_SEEDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
        bytes_at_first_screen: BYTES_AT_FIRST_SCREEN.load(Ordering::Relaxed),
        pass_done_ms: PASS_DONE_MS.load(Ordering::Relaxed),
    }
}

/// Clears [`join_probe`] for the next join.
pub fn reset_join_probe() {
    GOVERNANCE_CLOSED_MS.store(0, Ordering::Relaxed);
    FIRST_MESSAGE_MS.store(0, Ordering::Relaxed);
    FIRST_MESSAGE_FROM_HISTORY.store(false, Ordering::Relaxed);
    FIRST_LIVE_MESSAGE_MS.store(0, Ordering::Relaxed);
    BYTES_AT_FIRST_SCREEN.store(0, Ordering::Relaxed);
    PASS_DONE_MS.store(0, Ordering::Relaxed);
    HISTORY_PAGE_SEEDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

/// The join exchange closed: the joiner holds the Space's governance and
/// the seal target is queued.
pub(crate) fn note_governance_closed() {
    let _ =
        GOVERNANCE_CLOSED_MS.compare_exchange(0, epoch_ms(), Ordering::Relaxed, Ordering::Relaxed);
}

/// A visible message reached the projection; `from_history` when a history
/// page carried it.
pub(crate) fn note_message_projected(from_history: bool) {
    if FIRST_MESSAGE_MS
        .compare_exchange(0, epoch_ms(), Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        FIRST_MESSAGE_FROM_HISTORY.store(from_history, Ordering::Relaxed);
        BYTES_AT_FIRST_SCREEN.store(
            HISTORY_PAGE_BYTES.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
    }
    if !from_history && FIRST_LIVE_MESSAGE_MS.load(Ordering::Relaxed) == 0 {
        FIRST_LIVE_MESSAGE_MS.store(epoch_ms(), Ordering::Relaxed);
    }
}

/// A channel's windowed pass finished.
pub(crate) fn note_pass_done() {
    let _ = PASS_DONE_MS.compare_exchange(0, epoch_ms(), Ordering::Relaxed, Ordering::Relaxed);
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn note_arrival(first: &AtomicU64, last: &AtomicU64) {
    let now = epoch_ms();
    let _ = first.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
    last.store(now, Ordering::Relaxed);
}

/// Counts one ranged history page the backfill took, of `bytes` encoded,
/// and records its lowest seed's time for the join probe.
pub(crate) fn note_history_page(bytes: u64, lowest_seed_ms: Option<u64>) {
    HISTORY_PAGES.fetch_add(1, Ordering::Relaxed);
    HISTORY_PAGE_BYTES.fetch_add(bytes, Ordering::Relaxed);
    note_arrival(&FIRST_HISTORY_PAGE_MS, &LAST_HISTORY_PAGE_MS);
    if let Some(seed) = lowest_seed_ms {
        HISTORY_PAGE_SEEDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(seed);
    }
}

/// Counts one pull answer a session received: `operations` operations and
/// `bytes` of operation bodies and channel objects.
pub(crate) fn note_pull_answer(operations: usize, bytes: u64) {
    PULL_ANSWERS.fetch_add(1, Ordering::Relaxed);
    PULL_OPERATIONS.fetch_add(
        u64::try_from(operations).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    PULL_BYTES.fetch_add(bytes, Ordering::Relaxed);
    note_arrival(&FIRST_PULL_ANSWER_MS, &LAST_PULL_ANSWER_MS);
}

/// The production relay planner's Space additions under the caller's configuration.
pub fn effective_space_relays(
    app: &crate::HubApp,
    configured: &hub_net::RelayChoice,
) -> Result<Vec<String>, String> {
    crate::scoped_room::space_relay_choice(app, configured)
        .map(|choice| {
            choice
                .space_urls()
                .iter()
                .map(ToString::to_string)
                .collect()
        })
        .map_err(|error| error.to_string())
}

mod network_restart;
pub(crate) use network_restart::fail_network_start;
pub use network_restart::{arm_network_start_failure, network_start_attempts};

/// The ciphertext blob of `room`'s current Space avatar as this device's governance shows it,
/// lowercase hex; `None` while the Space has none.
pub fn space_avatar_blob(
    app: &crate::HubApp,
    room: hub_core::ids::RoomId,
) -> Result<Option<String>, String> {
    let state = crate::scoped_room::governance_state_for_hooks(app, room)?;
    Ok(state.space_avatar().map(|current| {
        data_encoding::HEXLOWER.encode(current.avatar.ciphertext_blob_hash.as_bytes())
    }))
}

/// Whether this device's blob store still holds the ciphertext blob `hash` (lowercase hex).
pub fn blob_held(app: &crate::HubApp, hash: &str) -> Result<bool, String> {
    let bytes: [u8; 32] = data_encoding::HEXLOWER
        .decode(hash.as_bytes())
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| "invalid blob hash".to_owned())?;
    app.store()
        .physical_blobs()
        .is_held(hub_store::PhysicalBlobKey::from_bytes(bytes))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_trace_sample_is_kept() {
        start_swarm_trace();
        note_swarm_state(Duration::from_millis(5), 1, 64 * 1024);
        let samples = swarm_trace();
        assert_eq!(samples.len(), 1, "a fast first sample is not skipped");
        assert_eq!(samples[0].gets, 1);
        assert_eq!(samples[0].window_bytes, 64 * 1024);
    }
}

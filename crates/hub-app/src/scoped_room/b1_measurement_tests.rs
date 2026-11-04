//! Release-mode measurements of the scoped room (plan measurement B1): ADR
//! 0055 plan slice B1a's cost of admission and reads by channel depth, and
//! plan slice M11g's live delivery over the session runtime's gossip fan-out
//! at 50, 100 and 500 members.
//!
//! [`b1_admission_and_read_cost_by_channel_depth`] (B1a) measures, per the
//! plan's own "Performance before the MVP ships" section, what one admitted
//! message and one read cost as a channel's history grows: in-process, no
//! network, author and admission per message, the member's own reads, its
//! store's growth, and [`super::metrics`]'s phase timers, which show *where*
//! the time goes.
//!
//! [`b1_delivery_latency_by_member_count`] (M11g) runs real session runtimes
//! with the production fan-out over `hub_net::scoped_link::MemoryNetwork`
//! and reports what M11's budgets bound (plan section "M11 on the scoped
//! path"): per delivered message the author-to-reader latency and the
//! admissions it took, the time until every online member holds every
//! message, what each device writes per minute by frame kind, the writer
//! queues' largest backlog and longest stretch above their soft budget, and
//! the gossip state per room. It asserts nothing about the budgets; the
//! coordinator compares its line against them.
//!
//! [`b1_presence_bandwidth_by_online_count`] (plan slice S44g) runs the same
//! runtimes over an idle Space whose members are all online and reports what
//! online presence costs each device: the presence and typing frames and
//! bytes it writes, against the design's budget of 20 KB/s, which it
//! asserts for the mean device.
//!
//! All three tests are `#[ignore]` (never run by an ordinary `cargo test`) and
//! **must each run alone**, one process per test, in release mode -- see
//! `super::metrics`'s own module doc for exactly why (the phase timers and
//! the writer-queue watch are process-wide, and the default test harness
//! otherwise runs `#[test]`/`#[tokio::test]` functions concurrently):
//!
//! ```text
//! cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::b1_measurement_tests::b1_admission_and_read_cost_by_channel_depth
//! cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::b1_measurement_tests::b1_delivery_latency_by_member_count
//! cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::b1_measurement_tests::b1_presence_bandwidth_by_online_count
//! ```
//!
//! [`relayed_admission_pages_stay_within_budget`] (store consolidation slice
//! S0) is the exception: compiled only with the `swarm-hooks` feature, it is
//! an ordinary test that counts its commits on its own thread, so it runs
//! beside the others and asserts its page budget in any profile:
//!
//! ```text
//! cargo test -p hub-app --features swarm-hooks --lib -- --exact --nocapture scoped_room::b1_measurement_tests::relayed_admission_pages_stay_within_budget
//! ```
//!
//! Env vars (all optional, each read once):
//!
//! - `HUB_B1_DEPTH` (default `1000`): total messages
//!   [`b1_admission_and_read_cost_by_channel_depth`] sends, in rounds of 100.
//! - `HUB_B1_REPORT_DIR`: when set,
//!   [`b1_admission_and_read_cost_by_channel_depth`] writes one JSON report
//!   to `<HUB_B1_REPORT_DIR>/<test name>.json` (the directory is created if
//!   missing). Either way it also prints a compact human summary per round.
//! - `HUB_B1_MEMBERS` (default `10`): comma-separated total Space sizes
//!   (owner included, matching the ADR's own "an *N*-member Space" usage)
//!   [`b1_delivery_latency_by_member_count`] runs, one configuration per
//!   value.
//! - `HUB_B1_ONLINE` (default every member): how many members run a session
//!   runtime, the owner included; at least 2. The rest joined the Space and
//!   are gone: they hold no runtime and no store, and the online members'
//!   dials to them fail.
//! - `HUB_B1_SENDERS` (default `1`): how many online members send, the owner
//!   first.
//! - `HUB_B1_RATE` (default `10`): messages per second, every sender
//!   together, round robin over senders and then channels; `0` measures an
//!   idle Space, whose traffic is anti-entropy alone.
//! - `HUB_B1_DURATION_S` (default `10`): seconds of sending, and the least
//!   the measured window lasts.
//! - `HUB_B1_CHANNELS` (default `1`): open channels the owner creates; every
//!   sender writes in each.
//! - `HUB_B1_LINK_DELAY_MS` (default `0`): one-way delay on every stream
//!   write (`MemoryNetwork::with_link_delay`).
//! - `HUB_B1_SETTLE_SECS` (default `90`): real-second bound on the session
//!   graph reaching every online member (see [`settle_session_topology`]),
//!   on the warm-up messages reaching every online member, and on delivery
//!   once sending ends. Only the first two panic when exceeded.
//! - `RUST_LOG`: when set, [`b1_delivery_latency_by_member_count`] installs a
//!   `tracing` subscriber, so the session runtime's own diagnostics show why
//!   a session graph did not form (see [`init_test_logging`]).
//! - `HUB_B1_PRESENCE_ONLINE` (default `100,500`): comma-separated Space
//!   sizes, every member online, [`b1_presence_bandwidth_by_online_count`]
//!   runs, one configuration per value.
//! - `HUB_B1_PRESENCE_WARM_UP_S` (default `70`): seconds
//!   [`b1_presence_bandwidth_by_online_count`] waits once the session graph
//!   formed, so every cold snapshot and every device's first announcement
//!   are past before it counts.
//! - `HUB_B1_PRESENCE_WINDOW_S` (default `180`): seconds it counts, three
//!   heartbeats.
//!
//! [`b1_presence_bandwidth_by_online_count`] prints one line per
//! configuration, `B1P` and then `key=value` fields in the same style:
//! `online`; `online_at_owner`, the members the owner shows online at the
//! window's end; `sessions_mean`; `window_s`; `frames_per_min.<kind>` and
//! `bytes_per_min.<kind>` for `presence`, `presence_request` and `typing`,
//! what one device wrote per minute on average; `presence_bytes_per_s.mean`
//! and `.max`, the presence and typing bytes one device wrote per second on
//! average and at most; `presence_frames_per_s.mean`; and
//! `budget_bytes_per_s`.
//!
//! [`b1_delivery_latency_by_member_count`] prints one line per configuration,
//! `B1D` and then space-separated `key=value` fields, always the same keys in
//! the same order: whole numbers bare, measures with three decimals.
//!
//! - The configuration: `members`, `online`, `senders`, `rate`,
//!   `duration_s`, `channels`, `link_delay_ms`.
//! - Delivery: `messages` sent; `deliveries` expected (every message at
//!   every online member but its sender); `delivered` by the end;
//!   `samples`, the deliveries with a latency; `lagged`, admission events a
//!   latency reader missed; `p50_ms`, `p95_ms` and `max_ms` of the latency
//!   from `send_text` returning to the reader's admission;
//!   `admissions_per_delivery`, the hand-offs of a measured message to an
//!   online member's admission, by any path, per delivery; `settle_ms`, from
//!   the last send until every online member holds every message.
//! - The session graph: `topology_ms`, from the runtimes' start until it
//!   reaches every online member; `sessions_mean`, the members' live
//!   sessions then; `max_hop`, the owner's farthest member then.
//! - `window_s`: the measured window, from the first send until delivery
//!   completed or gave up, and at least `HUB_B1_DURATION_S`.
//! - Wire: `frames_per_min.<kind>` and `bytes_per_min.<kind>` for each kind
//!   of [`WIRE_KINDS`] and `total`, what one online device wrote per minute
//!   of the window on average, whole frames with their headers;
//!   `max_device_bytes_per_min`, the most one device wrote.
//! - Writer queues: `max_queue_bytes`, the largest backlog of one queue;
//!   `max_over_soft_ms`, the longest one held more live and must-deliver
//!   bytes than its soft budget; `queues_over_soft`, how often one went
//!   above it.
//! - Gossip state per room, over the online members at the window's end:
//!   `gossip_state_bytes.max` and `.mean`, an estimate
//!   ([`GossipStateSize::approx_bytes`]); `gossip_seen.max`,
//!   `gossip_digests.max`, `gossip_topics.max`, `gossip_neighbours.max`,
//!   `gossip_tracked.max` and `gossip_timers.max`, what it counts.
//! - `phase.<name>.calls` and `phase.<name>.mean_us` for each of
//!   [`super::metrics`]'s phases, over the window, every online member
//!   together.
//!
//! `TestAccount`/`RuntimeAccount` and the small per-account helpers below are
//! trimmed, adapted copies of `tests.rs`'s/`projection_tests.rs`'s (in-process
//! authoring and import) and `end_to_end_tests.rs`'s/`session_runtime_tests.rs`'s
//! (full runtime over `hub_net::scoped_link::MemoryNetwork`) own same-named
//! helpers, per this crate's established convention (see any of those
//! modules' own doc comments) of copying rather than widening another
//! module's visibility across independent test modules.
//!
//! This module has no `serde_json` (or any other new) dependency available:
//! `crates/hub-app/Cargo.toml` does not list it, so the JSON report below is
//! written by hand with plain `format!` calls rather than a real serializer.
//! Every string embedded in it is a `&'static` identifier this module
//! controls (a phase name, a fixed field name, a test name); nothing here
//! ever JSON-encodes untrusted or free-form text, so no escaping is needed.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fmt::Write as _,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::encode_canonical_body,
    frame::{FRAME_HEADER_LEN, FrameHeader},
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind,
        derive_room_scoped_gossip_topic,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener,
    scoped_link::{MemoryStreamWrite, MemoryWriteTap},
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{LocalIdentity, RoomScopedAdmissionObject};
use tokio::sync::{Semaphore, broadcast};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedInviteTicket, ScopedMessagePageRequest, ScopedRoomSessionRuntime, authoring,
    gossip::GossipStateSize, governance, metrics,
};

// ---------------------------------------------------------------------
// Env vars and small numeric/report helpers shared by both tests.
// ---------------------------------------------------------------------

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

/// Parses the comma-separated counts `name` holds -- `HUB_B1_MEMBERS`'s
/// total Space sizes (owner included), or `HUB_B1_PRESENCE_ONLINE`'s online
/// members; falls back to `default` when unset, empty or unparseable.
fn env_counts(name: &str, default: &[usize]) -> Vec<usize> {
    let parsed: Vec<usize> = std::env::var(name)
        .ok()
        .map(|value| {
            value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default();
    if parsed.is_empty() {
        default.to_vec()
    } else {
        parsed
    }
}

/// Sum of every regular file's size under `path`, recursively -- "the data
/// directory's file sizes" B1a's brief asks for, whatever files a store
/// happens to keep there (today just `hub.redb` plus the instance lock, but
/// this deliberately does not hardcode either name). Missing/unreadable
/// entries contribute `0` rather than panicking: a report's byte counts are
/// a diagnostic, not a correctness assertion.
fn directory_size_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            total += directory_size_bytes(&entry.path());
        } else if let Ok(metadata) = entry.metadata() {
            total += metadata.len();
        }
    }
    total
}

/// Mean and max of a batch of durations, in milliseconds, plus the sample
/// count -- the shape every per-round/per-run timing in both reports below
/// uses.
#[derive(Clone, Copy, Debug, Default)]
struct DurationStats {
    count: usize,
    mean_ms: f64,
    max_ms: f64,
}

impl DurationStats {
    fn from_samples(samples: &[Duration]) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        let total: Duration = samples.iter().sum();
        let max = samples.iter().copied().max().unwrap_or_default();
        Self {
            count: samples.len(),
            mean_ms: total.as_secs_f64() * 1000.0 / samples.len() as f64,
            max_ms: max.as_secs_f64() * 1000.0,
        }
    }

    fn to_json(self) -> String {
        format!(
            "{{\"count\":{},\"mean_ms\":{:.4},\"max_ms\":{:.4}}}",
            self.count, self.mean_ms, self.max_ms
        )
    }
}

/// The `p` (`0.0..=1.0`) percentile of `sorted_ms`, which the caller must
/// have already sorted ascending. Nearest-rank, clamped to the last index.
fn percentile_ms(sorted_ms: &[f64], p: f64) -> f64 {
    if sorted_ms.is_empty() {
        return 0.0;
    }
    let rank = (((sorted_ms.len() - 1) as f64) * p).round() as usize;
    sorted_ms[rank.min(sorted_ms.len() - 1)]
}

/// Renders one [`metrics::snapshot`] result as a JSON object keyed by
/// [`metrics::Phase::name`].
fn phases_json(snapshot: &[(&'static str, metrics::PhaseSnapshot)]) -> String {
    let parts: Vec<String> = snapshot
        .iter()
        .map(|(name, snap)| {
            format!(
                "\"{name}\":{{\"calls\":{},\"total_ns\":{},\"max_ns\":{},\"mean_ns\":{:.1}}}",
                snap.calls,
                snap.total_nanos,
                snap.max_nanos,
                snap.mean_nanos()
            )
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// Writes `json_body` to `<HUB_B1_REPORT_DIR>/<test_name>.json` when that env
/// var is set (creating the directory if needed), and either way prints
/// where it went (or that no report dir was configured) so a human running
/// this directly still gets a pointer.
fn write_report(test_name: &str, json_body: &str) {
    match std::env::var("HUB_B1_REPORT_DIR") {
        Ok(dir) => {
            let dir_path = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir_path).expect("create HUB_B1_REPORT_DIR");
            let file_path = dir_path.join(format!("{test_name}.json"));
            std::fs::write(&file_path, json_body).expect("write B1 JSON report");
            println!("B1: wrote {}", file_path.display());
        }
        Err(_) => {
            println!("B1: HUB_B1_REPORT_DIR not set, no JSON report written for {test_name}");
        }
    }
}

// ---------------------------------------------------------------------
// b1_admission_and_read_cost_by_channel_depth: in-process, no network.
// ---------------------------------------------------------------------

/// One locally created account plus its data directory, closed over its own
/// `HubApp` -- trimmed copy of `tests.rs`'s own `TestAccount`, minus
/// `restart` (nothing here needs it). Also where every account of
/// [`b1_delivery_latency_by_member_count`] starts: an online one binds into
/// a [`RuntimeAccount`], and an offline one is dropped once it has joined.
/// `dir` (not `_dir`: this file actually reads it back, for
/// [`directory_size_bytes`]) must outlive every store operation below; it is
/// declared last so the app closes its store before the directory goes.
struct TestAccount {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    dir: tempfile::TempDir,
}

impl TestAccount {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        Self {
            app,
            identity,
            unlocked,
            dir,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

fn space_scope_operations(app: &Arc<HubApp>, room_id: RoomId) -> Vec<SignedRoomScopedOperation> {
    authoring::fetch_scope_operations(app.store(), authoring::space_scope(room_id))
        .expect("read space scope operations")
}

fn channel_scope_operations(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<SignedRoomScopedOperation> {
    authoring::fetch_scope_operations(app.store(), authoring::channel_scope(room_id, channel_id))
        .expect("read channel scope operations")
}

/// The membership incarnation `account_id` writes under in `channel_id`: its
/// writer lane there (ADR 0055 plan slice S34b).
fn channel_lane(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> RoomOperationId {
    let state = governance::state(app, room_id).expect("read the Space's governance");
    state
        .channel_lane_basis(channel_id, account_id)
        .expect("account holds access to the channel")
}

/// One exact operation from `scope`'s own durable history, by a raw,
/// uninstrumented store point lookup (`hub_store::Store::room_scoped_durable_operation`,
/// the same primitive `admission.rs`'s own duplicate check uses) -- never
/// through `authoring::fetch_scope_operations`, so gathering a round's own
/// new operations never itself shows up as `FetchScopeOperations` cost in
/// that round's [`metrics::snapshot`]. Also why this is a point lookup at
/// all rather than one `fetch_scope_operations` call sliced to the new tail:
/// the latter would cost `O(depth)` on the *owner's* side every round, and
/// (worse) would eventually exceed `registry::MAX_PENDING_IMPORT_OPERATIONS`
/// (256) once depth passed a couple of hundred messages, well inside this
/// test's default 1,000.
fn durable_operation(
    app: &Arc<HubApp>,
    scope: RoomScopeIdBody,
    operation_id: RoomOperationId,
) -> SignedRoomScopedOperation {
    let scope_id = derive_room_scope_id(&scope).expect("derive scope id");
    app.store()
        .room_scoped_durable_operation(scope_id, operation_id)
        .expect("read durable operation")
        .expect("operation is durably admitted")
}

/// `operation`'s own channel object, if it is a `MESSAGE` -- read through the
/// same raw, uninstrumented `Store::room_scoped_object` primitive
/// `admission.rs`/`tests.rs`'s own `move_message` use, for the same "keep
/// harness bookkeeping out of the phase snapshot" reason as
/// [`durable_operation`].
fn message_object(
    app: &Arc<HubApp>,
    operation: &SignedRoomScopedOperation,
) -> Option<RoomScopedAdmissionObject> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return None;
    }
    let publication = decode_scoped_channel_publication(operation).expect("decode publication");
    let object_id =
        derive_channel_object_commitment_digest(&publication.commitment).expect("derive object id");
    app.store()
        .room_scoped_object(object_id)
        .expect("read object")
}

/// ADR 0055 plan slice B1a: the owner sends text in rounds of 100, up to
/// [`env_usize`]`("HUB_B1_DEPTH", 1000)` total, and a single member admits
/// each round's new operations through `import_operations` -- measuring, per
/// round, author (`send_text`) and admission (`import_operations`) latency,
/// the member's own read-side latency (`messages`/`channels`/`list_spaces`),
/// the member's on-disk store growth, and the phase-timer breakdown reset at
/// the top of every round. See this module's own top doc for the env vars,
/// how to run this alone, and why the report is hand-written JSON.
#[ignore = "ADR 0055 plan slice B1a baseline measurement: run alone via --exact, \
            see this crate's scoped_room::b1_measurement_tests module doc"]
#[test]
fn b1_admission_and_read_cost_by_channel_depth() {
    const ROUND_SIZE: usize = 100;
    let depth = env_usize("HUB_B1_DEPTH", 1_000);
    let round_count = if depth == 0 {
        0
    } else {
        depth.div_ceil(ROUND_SIZE)
    };

    let owner = TestAccount::create("b1a-owner");
    let member = TestAccount::create("b1a-member");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    // -- Setup: Space, channel, membership, channel access, epoch key,
    // owner's writer lane. Small fixed timestamps throughout: this test
    // never spawns a runtime, so nothing here reads the real wall clock
    // (see this module's own top doc / the B1 brief's "wall-clock admission"
    // trap, which is specific to the runtime-driven second test).
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "B1 Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("member local authority"),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_020)
        .expect("invite member");
    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            space_scope_operations(&owner.app, room_id),
            Vec::new(),
        )
        .expect("member imports space ops");
    assert!(
        report.rejected.is_empty(),
        "space import rejected: {report:?}"
    );
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_030)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_040)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_050,
        )
        .expect("grant member channel access");
    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_scope_operations(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .expect("member imports channel ops");
    assert!(
        report.rejected.is_empty(),
        "channel import rejected: {report:?}"
    );

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_060)
        .expect("open owner's writer lane");

    let owner_lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, owner_lane);
    // Seeded once, at essentially zero depth: the `OPENED` control operation
    // every message in this lane causally depends on. Metrics reset at the
    // top of round 1 below, so this one instrumented fetch (cheap, one
    // operation) never shows up in any round's own snapshot.
    let opened_ops = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read seeded writer lane");

    let mut round_json_items: Vec<String> = Vec::with_capacity(round_count);
    let mut previous_store_bytes = directory_size_bytes(member.dir.path());

    for round_index in 1..=round_count {
        let already_sent = (round_index - 1) * ROUND_SIZE;
        let round_size = ROUND_SIZE.min(depth - already_sent);

        metrics::reset();

        // Author and admit one message at a time (never batched into one
        // `import_operations` call for the whole round): a batched call
        // would only ever yield one aggregate duration for the round, but
        // the brief asks for genuine mean/max *per message*, and per-message
        // calls are also the more informative shape here -- each one is its
        // own `admit_batch` over the member's current (round-by-round
        // growing) writer-lane depth, so this is exactly the "does admission
        // cost grow with existing depth" curve B1a exists to plot. The seed
        // `OPENED` operation rides along on every call; after the first one
        // it is already durably admitted, so re-sending it is just one more
        // cheap dedup check.
        let mut author_times = Vec::with_capacity(round_size);
        let mut admission_times = Vec::with_capacity(round_size);
        for offset in 0..round_size {
            let text = format!("b1-{}", already_sent + offset);
            let now_ms = 1_100 + (already_sent + offset) as u64;
            let author_start = Instant::now();
            let sent = owner
                .app
                .scoped_rooms()
                .send_text(owner.device(), room_id, channel_id, &text, now_ms)
                .unwrap_or_else(|error| {
                    panic!("round {round_index} message {offset} send failed: {error:?}")
                });
            author_times.push(author_start.elapsed());

            let operation = durable_operation(&owner.app, writer, sent.operation_id);
            let objects = message_object(&owner.app, &operation)
                .into_iter()
                .collect::<Vec<_>>();
            let mut ops = opened_ops.clone();
            ops.push(operation);

            let admission_start = Instant::now();
            let import_report = member
                .app
                .scoped_rooms()
                .import_operations(room_id, ops, objects)
                .unwrap_or_else(|error| {
                    panic!("round {round_index} message {offset} import failed: {error:?}")
                });
            admission_times.push(admission_start.elapsed());
            assert!(
                import_report.rejected.is_empty(),
                "round {round_index} message {offset} import rejected: {import_report:?}"
            );
            assert!(
                import_report.pending.is_empty(),
                "round {round_index} message {offset} import still pending: {import_report:?}"
            );
        }
        let admission_per_message = DurationStats::from_samples(&admission_times);

        let messages_start = Instant::now();
        let page = member
            .app
            .scoped_rooms()
            .messages(
                member.device(),
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50,
                },
            )
            .expect("member reads messages page");
        let messages_elapsed = messages_start.elapsed();
        assert!(
            !page.messages.is_empty(),
            "round {round_index}: empty message page"
        );

        let channels_start = Instant::now();
        member
            .app
            .scoped_rooms()
            .channels(room_id)
            .expect("member reads channels");
        let channels_elapsed = channels_start.elapsed();

        let list_spaces_start = Instant::now();
        member
            .app
            .scoped_rooms()
            .list_spaces()
            .expect("member lists spaces");
        let list_spaces_elapsed = list_spaces_start.elapsed();

        let phases = metrics::snapshot();

        let store_bytes = directory_size_bytes(member.dir.path());
        let growth_per_message =
            store_bytes.saturating_sub(previous_store_bytes) as f64 / round_size as f64;
        previous_store_bytes = store_bytes;

        let author_stats = DurationStats::from_samples(&author_times);
        println!(
            "B1a round {round_index}/{round_count} depth={} author_send_text_ms(mean={:.3},max={:.3}) \
             member_admission_ms(mean={:.3},max={:.3}) messages_ms={:.3} channels_ms={:.3} \
             list_spaces_ms={:.3} store_bytes={store_bytes} growth_per_message={growth_per_message:.1}",
            already_sent + round_size,
            author_stats.mean_ms,
            author_stats.max_ms,
            admission_per_message.mean_ms,
            admission_per_message.max_ms,
            messages_elapsed.as_secs_f64() * 1000.0,
            channels_elapsed.as_secs_f64() * 1000.0,
            list_spaces_elapsed.as_secs_f64() * 1000.0,
        );

        round_json_items.push(format!(
            "{{\"round\":{round_index},\"depth_after_round\":{},\
             \"author_send_text_ms\":{},\"member_admission_ms\":{},\
             \"member_messages_page_ms\":{:.4},\"member_channels_ms\":{:.4},\
             \"member_list_spaces_ms\":{:.4},\"store_bytes_total\":{store_bytes},\
             \"store_bytes_growth_per_message\":{growth_per_message:.2},\"phases\":{}}}",
            already_sent + round_size,
            author_stats.to_json(),
            admission_per_message.to_json(),
            messages_elapsed.as_secs_f64() * 1000.0,
            channels_elapsed.as_secs_f64() * 1000.0,
            list_spaces_elapsed.as_secs_f64() * 1000.0,
            phases_json(&phases),
        ));
    }

    let report_json = format!(
        "{{\"test\":\"b1_admission_and_read_cost_by_channel_depth\",\"depth\":{depth},\
         \"round_size\":{ROUND_SIZE},\"rounds\":[{}]}}",
        round_json_items.join(",")
    );
    write_report("b1_admission_and_read_cost_by_channel_depth", &report_json);
}

// ---------------------------------------------------------------------
// b1_delivery_latency_by_member_count: full runtimes over MemoryNetwork,
// real clock.
// ---------------------------------------------------------------------

/// The knobs of [`b1_delivery_latency_by_member_count`], read once from the
/// environment; see this module's own top doc for each one's meaning and
/// default.
#[derive(Clone, Debug)]
struct DeliveryKnobs {
    member_counts: Vec<usize>,
    /// `None` runs every member.
    online: Option<usize>,
    senders: usize,
    /// Messages per second, every sender together.
    rate: usize,
    duration: Duration,
    channels: usize,
    link_delay: Option<Duration>,
    /// Bound on forming the session graph, on the warm-up and on delivery
    /// once sending ends.
    settle_bound: Duration,
}

impl DeliveryKnobs {
    fn from_env() -> Self {
        let online = std::env::var("HUB_B1_ONLINE")
            .ok()
            .and_then(|value| value.trim().parse().ok());
        let link_delay_ms = env_usize("HUB_B1_LINK_DELAY_MS", 0);
        Self {
            member_counts: env_counts("HUB_B1_MEMBERS", &[10]),
            online,
            senders: env_usize("HUB_B1_SENDERS", 1).max(1),
            rate: env_usize("HUB_B1_RATE", 10),
            duration: Duration::from_secs(env_usize("HUB_B1_DURATION_S", 10) as u64),
            channels: env_usize("HUB_B1_CHANNELS", 1).max(1),
            link_delay: (link_delay_ms > 0).then(|| Duration::from_millis(link_delay_ms as u64)),
            settle_bound: Duration::from_secs(env_usize(
                "HUB_B1_SETTLE_SECS",
                DEFAULT_B1_SETTLE_SECS,
            ) as u64),
        }
    }
}

/// Default bound for [`DeliveryKnobs::settle_bound`], in real seconds --
/// overridable via `HUB_B1_SETTLE_SECS`; see this module's own top doc.
const DEFAULT_B1_SETTLE_SECS: usize = 90;

/// How many members join at once: every acceptance of one group names the
/// same last invite, so the Space's heads grow to one group's size, which
/// must stay within the causal parents an operation may name (32).
const JOIN_GROUP: usize = 30;

/// Operations one import hands admission at once, within its pending bound
/// (`registry::MAX_PENDING_IMPORT_OPERATIONS`, 256).
const IMPORT_CHUNK: usize = 200;

/// Wall-clock milliseconds. Copied from `end_to_end_tests.rs`'s/
/// `session_runtime_tests.rs`'s own `test_now_ms`: every operation this
/// runtime-driven test authors must be stamped with real time, matching the
/// B1 brief's own "wall-clock admission" trap -- `session_runtime.rs`'s
/// inbound accept path judges invite/session validity against the real
/// clock however this test's own timers are set up, and (unlike those two
/// files) this test does not pause its clock at all in the first place: the
/// whole point is measuring *real* delivery latency.
fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// How many accounts are created, or members join, at once: creating one
/// derives two vault keys with a 64 MiB KDF, so this bounds memory as well
/// as threads.
fn setup_parallelism() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
}

/// Runs every job of `jobs` on the blocking pool, at most
/// [`setup_parallelism`] at once, and returns their results in order.
async fn run_blocking<T, F>(jobs: impl IntoIterator<Item = F>) -> Vec<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let permits = Arc::new(Semaphore::new(setup_parallelism()));
    let mut handles = Vec::new();
    for job in jobs {
        let permit = Arc::clone(&permits)
            .acquire_owned()
            .await
            .expect("the setup semaphore is never closed");
        handles.push(tokio::task::spawn_blocking(move || {
            let _permit = permit;
            job()
        }));
    }
    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        results.push(handle.await.expect("a setup job panicked"));
    }
    results
}

/// One online account: a [`TestAccount`] whose device key bundle was moved
/// out of its vault session by binding one throwaway `LocalOnly` endpoint,
/// the way a runtime takes it -- trimmed copy of `end_to_end_tests.rs`'s own
/// `TestAccount`. `_dir` is declared last so the app closes its store before
/// the directory goes, and must outlive every store operation below,
/// including this account's own runtime.
struct RuntimeAccount {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    _dir: tempfile::TempDir,
}

impl RuntimeAccount {
    async fn bind(account: TestAccount) -> Self {
        let TestAccount {
            app,
            identity,
            unlocked,
            dir,
        } = account;
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        Self {
            app,
            identity,
            device,
            _dir: dir,
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }

    /// How many times arrivals have handed `operation_id` to this account's
    /// admission.
    fn admissions_of(&self, operation_id: RoomOperationId) -> u64 {
        self.app.scoped_room_runtime.admissions_of(operation_id)
    }

    /// The size of `room_id`'s gossip state on this account.
    fn gossip_state(&self, room_id: RoomId) -> GossipStateSize {
        self.app
            .scoped_room_runtime
            .gossip_room(&self.app, room_id)
            .expect("the room's gossip driver")
            .state_size()
    }
}

/// Registers with `app`, whose account is `own`, every authority of
/// `authorities` but its own.
fn register_authorities(
    app: &Arc<HubApp>,
    own: AccountId,
    authorities: &[Arc<AcceptedRoomAccountAuthority>],
) {
    for authority in authorities {
        if authority.account_id() != own {
            app.scoped_rooms()
                .register_account_authority(Arc::clone(authority));
        }
    }
}

/// `operations` ordered so each comes after every operation of the set it
/// names as its predecessor or a causal parent, which a store's own read
/// (ordered by id) does not promise: an import in chunks then never leaves
/// an operation pending on one a later chunk carries.
fn causal_order(operations: Vec<SignedRoomScopedOperation>) -> Vec<SignedRoomScopedOperation> {
    let ids: BTreeSet<RoomOperationId> = operations
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let mut waiting: BTreeMap<RoomOperationId, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = BTreeMap::new();
    let mut by_id: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    for operation in operations {
        let id = operation.unsigned.operation_id;
        let body = &operation.unsigned.id_body;
        let dependencies: BTreeSet<RoomOperationId> = body
            .causal_parents
            .as_slice()
            .iter()
            .copied()
            .chain(body.previous_operation_id)
            .filter(|dependency| ids.contains(dependency))
            .collect();
        for dependency in &dependencies {
            dependents.entry(*dependency).or_default().push(id);
        }
        waiting.insert(id, dependencies.len());
        by_id.insert(id, operation);
    }
    let mut ready: VecDeque<RoomOperationId> = waiting
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut ordered = Vec::with_capacity(by_id.len());
    while let Some(id) = ready.pop_front() {
        for dependent in dependents.remove(&id).unwrap_or_default() {
            let count = waiting
                .get_mut(&dependent)
                .expect("every dependent is an operation of the set");
            *count -= 1;
            if *count == 0 {
                ready.push_back(dependent);
            }
        }
        ordered.push(by_id.remove(&id).expect("each operation is ordered once"));
    }
    assert!(by_id.is_empty(), "admitted operations never form a cycle");
    ordered
}

/// Whether `app`'s store durably holds `operation_id` in `scope_id` -- a
/// raw point lookup, never a decrypt loop or a fold, so checking costs next
/// to nothing and never shows in the phase snapshot.
fn holds(app: &Arc<HubApp>, scope_id: RoomScopeId, operation_id: RoomOperationId) -> bool {
    app.store()
        .room_scoped_durable_operation(scope_id, operation_id)
        .expect("store lookup")
        .is_some()
}

/// Imports into `app` every operation of `operations`, in causal order, that
/// its store does not hold yet, [`IMPORT_CHUNK`] at a time; every one must
/// be admitted.
fn import_missing(app: &Arc<HubApp>, room_id: RoomId, operations: &[SignedRoomScopedOperation]) {
    let missing: Vec<SignedRoomScopedOperation> = operations
        .iter()
        .filter(|operation| {
            let scope_id = derive_room_scope_id(&operation.unsigned.id_body.scope)
                .expect("derive an operation's scope id");
            !holds(app, scope_id, operation.unsigned.operation_id)
        })
        .cloned()
        .collect();
    for chunk in missing.chunks(IMPORT_CHUNK) {
        let report = app
            .scoped_rooms()
            .import_operations(room_id, chunk.to_vec(), Vec::new())
            .expect("import operations");
        assert!(
            report.rejected.is_empty() && report.pending.is_empty(),
            "an import did not admit everything: {report:?}"
        );
    }
}

/// What a member needs of the Space to join it or catch up: operations in
/// causal order, and the authority of every member so far, the owner's
/// first.
struct SpaceSoFar {
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
    authorities: Vec<Arc<AcceptedRoomAccountAuthority>>,
}

/// Brings `app` up to `space` and accepts `ticket` with `device`, returning
/// the joiner's own authority and its acceptance.
fn accept_invite(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    ticket: &ScopedInviteTicket,
    space: &SpaceSoFar,
) -> Joined {
    let authority = app
        .scoped_rooms()
        .local_account_authority(space.room_id)
        .expect("joiner's local authority");
    register_authorities(app, authority.account_id(), &space.authorities);
    import_missing(app, space.room_id, &space.operations);
    let request = app
        .scoped_rooms()
        .request_join(device, ticket, test_now_ms())
        .expect("build join request");
    let acceptance = app
        .scoped_rooms()
        .accept_join(device, ticket, request, test_now_ms())
        .expect("member accepts invite");
    (authority, acceptance)
}

/// One member of a join group: an online account, by index, or a member
/// created only to join, which never runs a runtime and whose store is gone
/// once it has joined.
// Keep fixture ownership unchanged so heap indirection does not change the memory measurement.
#[allow(clippy::large_enum_variant)]
enum Joiner {
    Online(usize),
    Offline(TestAccount),
}

/// A joiner's own authority and its acceptance.
type Joined = (Arc<AcceptedRoomAccountAuthority>, SignedRoomScopedOperation);

/// One joiner's part of a group: the job that accepts its invite on the
/// blocking pool.
type JoinJob = Box<dyn FnOnce() -> Joined + Send>;

/// Joins every online account but the owner (`online[0]`), then `offline`
/// members that never run a runtime, to `room_id`, [`JOIN_GROUP`] at a
/// time: the owner invites a group, each of its members imports the Space
/// so far -- invites included -- and accepts on the blocking pool, and the
/// owner admits the group's acceptances. A member registers the authorities
/// of every member before its group; memory stays at one group of offline
/// stores. Returns every member's authority, the owner's first, and for each
/// online account how many of them it registered as it joined.
async fn join_members(
    online: &[RuntimeAccount],
    offline: usize,
    room_id: RoomId,
    label: &str,
) -> (Vec<Arc<AcceptedRoomAccountAuthority>>, Vec<usize>) {
    let owner = &online[0];
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("owner local authority");
    let mut authorities = vec![owner_authority];
    let mut registered = vec![0; online.len()];
    // Joiners by position: the online accounts but the owner, then the
    // offline members.
    let online_joiners = online.len() - 1;
    let joiner_count = online_joiners + offline;
    let mut next = 0;
    while next < joiner_count {
        let group = next..(next + JOIN_GROUP).min(joiner_count);
        next = group.end;
        let first = authorities.len();
        let offline_in_group = group.end - group.start.max(online_joiners).min(group.end);
        let mut created = run_blocking((0..offline_in_group).map(|index| {
            let password = format!("{label}-offline-{}", first + index);
            move || TestAccount::create(&password)
        }))
        .await
        .into_iter();
        let mut joiners = Vec::with_capacity(group.len());
        for position in group {
            let joiner = if position < online_joiners {
                Joiner::Online(position + 1)
            } else {
                Joiner::Offline(created.next().expect("one account per offline joiner"))
            };
            let account_id = match &joiner {
                Joiner::Online(index) => online[*index].account_id(),
                Joiner::Offline(account) => account.account_id(),
            };
            joiners.push((joiner, invite(owner, room_id, account_id)));
        }
        let space = Arc::new(SpaceSoFar {
            room_id,
            operations: causal_order(space_scope_operations(&owner.app, room_id)),
            authorities: authorities.clone(),
        });
        let mut jobs: Vec<JoinJob> = Vec::with_capacity(joiners.len());
        for (joiner, ticket) in joiners {
            let space = Arc::clone(&space);
            match joiner {
                Joiner::Online(index) => {
                    registered[index] = first;
                    let app = Arc::clone(&online[index].app);
                    let device = Arc::clone(&online[index].device);
                    let job: JoinJob =
                        Box::new(move || accept_invite(&app, &device, &ticket, &space));
                    jobs.push(job);
                }
                Joiner::Offline(account) => {
                    // The account drops, store and all, once it has joined.
                    let job: JoinJob = Box::new(move || {
                        accept_invite(&account.app, account.device(), &ticket, &space)
                    });
                    jobs.push(job);
                }
            }
        }
        let mut acceptances = Vec::with_capacity(jobs.len());
        for (authority, acceptance) in run_blocking(jobs).await {
            authorities.push(Arc::clone(&authority));
            owner
                .app
                .scoped_rooms()
                .register_account_authority(authority);
            acceptances.push(acceptance);
        }
        let accepted: Vec<RoomOperationId> = acceptances
            .iter()
            .map(|acceptance| acceptance.unsigned.operation_id)
            .collect();
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, acceptances, Vec::new())
            .expect("owner imports acceptances");
        assert!(
            accepted.iter().all(|id| report.admitted.contains(id)),
            "the owner did not admit every acceptance: {report:?}"
        );
    }
    (authorities, registered)
}

/// The owner invites `member` into `room_id`.
fn invite(owner: &RuntimeAccount, room_id: RoomId, member: AccountId) -> ScopedInviteTicket {
    owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member, test_now_ms())
        .expect("invite member")
}

/// One sender's writer lane in one channel: what its measured messages
/// travel in.
struct Lane {
    /// The sender's index among the online accounts.
    sender: usize,
    channel_id: RoomChannelId,
    scope_id: RoomScopeId,
}

/// One configuration's Space, ready to measure: its online accounts, the
/// owner first and the senders after it, and every sender's lane in every
/// channel, sender-major.
struct PreparedSpace {
    online: Vec<RuntimeAccount>,
    room_id: RoomId,
    lanes: Vec<Lane>,
}

/// Builds one configuration's Space in-process, so its runtimes start from
/// a steady state rather than from each member knowing only the owner: the
/// owner creates it, every member joins ([`join_members`]), the owner
/// creates [`DeliveryKnobs::channels`] open channels (each sealed to every
/// member, ADR 0055 plan slice S34d), every online member imports the whole
/// Space scope and every channel's authority scope, and every sender opens
/// its writer lane in every channel, which every online member imports too.
async fn prepare_space(
    knobs: &DeliveryKnobs,
    members: usize,
    online_count: usize,
) -> PreparedSpace {
    let label = format!("b1d-{members}");
    let created = run_blocking((0..online_count).map(|index| {
        let password = format!("{label}-online-{index}");
        move || TestAccount::create(&password)
    }))
    .await;
    let mut online = Vec::with_capacity(online_count);
    for account in created {
        online.push(RuntimeAccount::bind(account).await);
    }
    let owner = &online[0];
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "B1 Space", test_now_ms())
        .expect("create space")
        .room_id;
    let (authorities, registered) =
        join_members(&online, members - online_count, room_id, &label).await;

    let channel_ids: Vec<RoomChannelId> = (0..knobs.channels)
        .map(|index| {
            let name = format!("b1-{index}");
            owner
                .app
                .scoped_rooms()
                .create_channel(&owner.device, room_id, &name, test_now_ms())
                .expect("create channel")
        })
        .collect();
    let mut operations = causal_order(space_scope_operations(&owner.app, room_id));
    for channel_id in &channel_ids {
        let channel_operations = channel_scope_operations(&owner.app, room_id, *channel_id);
        operations.extend(causal_order(channel_operations));
    }
    let space = Arc::new(SpaceSoFar {
        room_id,
        operations,
        authorities,
    });
    let catch_ups: Vec<_> = online[1..]
        .iter()
        .zip(&registered[1..])
        .map(|(account, first)| {
            let app = Arc::clone(&account.app);
            let own = account.account_id();
            let first = *first;
            let space = Arc::clone(&space);
            move || {
                register_authorities(&app, own, &space.authorities[first..]);
                import_missing(&app, room_id, &space.operations);
            }
        })
        .collect();
    run_blocking(catch_ups).await;

    let senders = knobs.senders.min(online_count);
    let mut lanes = Vec::with_capacity(senders * channel_ids.len());
    let mut lane_operations = Vec::new();
    for (sender, account) in online[..senders].iter().enumerate() {
        for channel_id in &channel_ids {
            account
                .app
                .scoped_rooms()
                .ensure_writer_lane(&account.device, room_id, *channel_id, test_now_ms())
                .expect("open a sender's writer lane");
            let basis = channel_lane(&account.app, room_id, *channel_id, account.account_id());
            let scope = authoring::writer_scope(room_id, *channel_id, account.account_id(), basis);
            lanes.push(Lane {
                sender,
                channel_id: *channel_id,
                scope_id: derive_room_scope_id(&scope).expect("lane scope id"),
            });
            lane_operations.extend(
                authoring::fetch_scope_operations(account.app.store(), scope)
                    .expect("read a sender's writer lane"),
            );
        }
    }
    let lane_operations = Arc::new(causal_order(lane_operations));
    run_blocking(online.iter().map(|account| {
        let app = Arc::clone(&account.app);
        let lane_operations = Arc::clone(&lane_operations);
        move || import_missing(&app, room_id, &lane_operations)
    }))
    .await;
    PreparedSpace {
        online,
        room_id,
        lanes,
    }
}

/// One poll of every runtime's own
/// [`ScopedRoomSessionRuntime::connected_peers`] for `room_id`:
/// `own_counts[i]` is `accounts[i]`'s own reported live-session count
/// (index-aligned with both `runtimes` and `accounts`, owner at index `0`),
/// and the returned adjacency is the *undirected* closure of every reported
/// edge: an edge counts as soon as either endpoint reports it. Each side of
/// a session installs it into its own state independently
/// (`session_runtime.rs`'s own `install_session` runs once per side, on
/// that side's own handshake completion), so the two sides can briefly
/// disagree around install or teardown; requiring both directions to agree
/// before counting an edge would only make settling flakier for no real
/// benefit.
async fn poll_session_graph(
    runtimes: &[ScopedRoomSessionRuntime],
    accounts: &[AccountId],
    room_id: RoomId,
) -> (Vec<usize>, BTreeMap<AccountId, BTreeSet<AccountId>>) {
    let mut own_counts = Vec::with_capacity(runtimes.len());
    let mut adjacency: BTreeMap<AccountId, BTreeSet<AccountId>> = accounts
        .iter()
        .map(|&account| (account, BTreeSet::new()))
        .collect();
    for (runtime, &account) in runtimes.iter().zip(accounts) {
        let peers = runtime.connected_peers(room_id).await;
        own_counts.push(peers.len());
        for peer in peers {
            adjacency.entry(account).or_default().insert(peer);
            adjacency.entry(peer).or_default().insert(account);
        }
    }
    (own_counts, adjacency)
}

/// BFS hop distance from `owner` to every account reachable from it over the
/// undirected graph `adjacency` describes ([`poll_session_graph`]'s own
/// result). An account absent from the returned map was not reached at all
/// at the time of that poll.
fn hop_distances_from_owner(
    adjacency: &BTreeMap<AccountId, BTreeSet<AccountId>>,
    owner: AccountId,
) -> BTreeMap<AccountId, usize> {
    let mut distances = BTreeMap::new();
    distances.insert(owner, 0_usize);
    let mut frontier = VecDeque::new();
    frontier.push_back(owner);
    while let Some(current) = frontier.pop_front() {
        let current_distance = distances[&current];
        let Some(neighbors) = adjacency.get(&current) else {
            continue;
        };
        for &neighbor in neighbors {
            if distances.contains_key(&neighbor) {
                continue;
            }
            distances.insert(neighbor, current_distance + 1);
            frontier.push_back(neighbor);
        }
    }
    distances
}

/// One point-in-time read of the live scoped-room session graph among a
/// run's online accounts: each one's own live session count
/// (`connected_peers(room_id).len()`), and each non-owner's BFS hop
/// distance from the owner, `None` when the graph did not reach it.
/// `member_live_sessions`/`member_hops` are index-aligned with the online
/// accounts after the owner.
struct SessionTopology {
    owner_live_sessions: usize,
    member_live_sessions: Vec<usize>,
    member_hops: Vec<Option<usize>>,
}

impl SessionTopology {
    /// One poll of [`poll_session_graph`], owner at `accounts[0]`.
    async fn poll(
        runtimes: &[ScopedRoomSessionRuntime],
        accounts: &[AccountId],
        room_id: RoomId,
    ) -> Self {
        let (own_counts, adjacency) = poll_session_graph(runtimes, accounts, room_id).await;
        let hops = hop_distances_from_owner(&adjacency, accounts[0]);
        Self {
            owner_live_sessions: own_counts[0],
            member_live_sessions: own_counts[1..].to_vec(),
            member_hops: accounts[1..]
                .iter()
                .map(|account| hops.get(account).copied())
                .collect(),
        }
    }

    /// The mean of [`Self::member_live_sessions`]; `0.0` for no members,
    /// which never happens here.
    fn member_live_sessions_mean(&self) -> f64 {
        if self.member_live_sessions.is_empty() {
            0.0
        } else {
            self.member_live_sessions.iter().sum::<usize>() as f64
                / self.member_live_sessions.len() as f64
        }
    }

    /// The largest hop distance among reachable members.
    fn max_hop_distance(&self) -> usize {
        self.member_hops
            .iter()
            .copied()
            .flatten()
            .max()
            .unwrap_or(0)
    }
}

/// Installs a `tracing` subscriber when `RUST_LOG` is set, so the session
/// runtime's own `tracing::debug!`/`tracing::warn!` diagnostics become
/// visible, and stays silent otherwise. Copied from `end_to_end_tests.rs`'s
/// own same-named helper, per this module's copying convention.
fn init_test_logging() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_test_writer()
            .try_init();
    });
}

/// Cooperatively yields so any already-queued, non-timer work settles.
/// Copied from `end_to_end_tests.rs`'s own `settle`.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// Polls the live scoped-room session graph (see [`poll_session_graph`])
/// every `POLL_INTERVAL` of real time until every account in `accounts` is
/// BFS-reachable from the owner (`accounts[0]`) over it, bounded by `bound`
/// real time. Reachable here means reachable at all, possibly through other
/// members, not only directly from the owner: ADR 0055 plan slice S27's
/// bounded fan-out (owner decision 24) caps every device at 5 outbound and
/// 15 member sessions per Space, so once a run has more members than that a
/// member can only ever be settled through a relay. Panics naming exactly
/// which accounts never became reachable and every runtime's own
/// live-session count if the bound is hit.
async fn settle_session_topology(
    runtimes: &[ScopedRoomSessionRuntime],
    accounts: &[AccountId],
    room_id: RoomId,
    bound: Duration,
) -> SessionTopology {
    const POLL_INTERVAL: Duration = Duration::from_millis(200);
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let topology = SessionTopology::poll(runtimes, accounts, room_id).await;
        if topology.member_hops.iter().all(Option::is_some) {
            return topology;
        }
        if tokio::time::Instant::now() >= deadline {
            let unreachable: Vec<String> = topology
                .member_hops
                .iter()
                .enumerate()
                .filter(|(_, hop)| hop.is_none())
                .map(|(index, _)| format!("{:?}", accounts[index + 1]))
                .collect();
            let mut peer_counts = vec![format!("owner={}", topology.owner_live_sessions)];
            peer_counts.extend(
                topology
                    .member_live_sessions
                    .iter()
                    .enumerate()
                    .map(|(index, count)| format!("member[{index}]={count}")),
            );
            panic!(
                "session graph never reached every online member within {bound:?}: \
                 unreachable={unreachable:?} peer_counts=[{}]",
                peer_counts.join(", ")
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `account` sends `text` in `channel_id`; returns the message's operation.
fn send(
    account: &RuntimeAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> RoomOperationId {
    account
        .app
        .scoped_rooms()
        .send_text(&account.device, room_id, channel_id, text, test_now_ms())
        .unwrap_or_else(|error| panic!("sending {text:?} failed: {error:?}"))
        .operation_id
}

/// Waits, bounded by `bound`, until every online account holds every
/// warm-up message of `warm_ups` (by lane scope); panics naming the
/// accounts still missing one.
async fn wait_for_warm_ups(
    online: &[RuntimeAccount],
    warm_ups: &[(RoomScopeId, RoomOperationId)],
    bound: Duration,
) {
    let deadline = Instant::now() + bound;
    loop {
        let missing: Vec<usize> = online
            .iter()
            .enumerate()
            .filter(|(_, account)| {
                warm_ups
                    .iter()
                    .any(|(scope, operation)| !holds(&account.app, *scope, *operation))
            })
            .map(|(index, _)| index)
            .collect();
        if missing.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the warm-up messages never reached online accounts {missing:?} within {bound:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// One measured message: its operation, its lane's index and when its
/// sender's `send_text` returned.
struct Sent {
    operation_id: RoomOperationId,
    lane: usize,
    at: Instant,
}

/// Waits until every online account but a message's own sender holds every
/// message of `sent`, or until `deadline`, and returns when it stopped
/// waiting and how many such deliveries were still missing then. A writer
/// lane admits in order, so each account keeps a cursor per lane and only
/// ever looks up the next message of that lane it lacks: one pass costs one
/// store point lookup per account and lane, plus what arrived.
async fn wait_for_delivery(
    online: &[RuntimeAccount],
    lanes: &[Lane],
    sent: &[Sent],
    deadline: Instant,
) -> (Instant, usize) {
    let mut by_lane: Vec<Vec<RoomOperationId>> = lanes.iter().map(|_| Vec::new()).collect();
    for message in sent {
        by_lane[message.lane].push(message.operation_id);
    }
    let mut cursors = vec![vec![0_usize; lanes.len()]; online.len()];
    loop {
        let mut missing = 0;
        for (index, account) in online.iter().enumerate() {
            for (lane_index, lane) in lanes.iter().enumerate() {
                if lane.sender == index {
                    continue;
                }
                let messages = &by_lane[lane_index];
                let cursor = &mut cursors[index][lane_index];
                while let Some(next) = messages.get(*cursor)
                    && holds(&account.app, lane.scope_id, *next)
                {
                    *cursor += 1;
                }
                missing += messages.len() - *cursor;
            }
        }
        let now = Instant::now();
        if missing == 0 || now >= deadline {
            return (now, missing);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// When each `MESSAGE` operation reached one online account's store, as the
/// account's live-admission broadcast announced it -- the one every commit
/// publishes to (`super::registry::ScopedLiveAdmission`) -- read by a task of
/// its own, so nothing polls. An arrival is stamped when that task takes
/// it, a scheduling delay after the commit.
struct DeliveryLog {
    arrivals: Arc<Mutex<Vec<(RoomOperationId, Instant)>>>,
    /// Broadcast events the task fell too far behind to read.
    lagged: Arc<AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

impl DeliveryLog {
    fn watch(app: &Arc<HubApp>, room_id: RoomId) -> Self {
        let mut admissions = app.scoped_room_runtime.subscribe_live(room_id);
        let arrivals: Arc<Mutex<Vec<(RoomOperationId, Instant)>>> = Arc::default();
        let lagged = Arc::new(AtomicU64::new(0));
        let task_arrivals = Arc::clone(&arrivals);
        let task_lagged = Arc::clone(&lagged);
        let task = tokio::spawn(async move {
            loop {
                match admissions.recv().await {
                    Ok(admission) => {
                        let at = Instant::now();
                        let messages = admission
                            .operations
                            .iter()
                            .filter(|live| {
                                live.operation.unsigned.id_body.operation_kind
                                    == RoomOperationKind::MESSAGE
                            })
                            .map(|live| (live.operation.unsigned.operation_id, at));
                        task_arrivals
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .extend(messages);
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        task_lagged.fetch_add(missed, Ordering::Relaxed);
                    }
                    // The broadcast outlives the run; were it closed, its
                    // receive would be ready on every poll.
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        });
        Self {
            arrivals,
            lagged,
            task,
        }
    }

    fn arrivals(&self) -> Vec<(RoomOperationId, Instant)> {
        self.arrivals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn lagged(&self) -> u64 {
        self.lagged.load(Ordering::Relaxed)
    }
}

impl Drop for DeliveryLog {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The kinds [`WireCount`] splits the frames each device writes into, in
/// the order a report line prints them: the gossip frames (M11b), the
/// anti-entropy frames (digests, heads, `WantOps` and the `OpsPush` that
/// answers it), the online presence and typing frames (plan slices S44e and
/// S45b), the handshake stream's frames, and every other frame.
const WIRE_KINDS: [&str; 13] = [
    "push",
    "ihave",
    "graft",
    "prune",
    "digest",
    "heads",
    "want",
    "ops",
    "presence",
    "presence_request",
    "typing",
    "handshake",
    "other",
];

/// [`WIRE_KINDS`]' indices of the presence and typing frames.
const WIRE_PRESENCE: [usize; 3] = [8, 9, 10];

/// [`WIRE_KINDS`]' index of the handshake stream's frames.
const WIRE_HANDSHAKE: usize = 11;

/// [`WIRE_KINDS`]' index of every frame of no other kind.
const WIRE_OTHER: usize = 12;

/// The [`WIRE_KINDS`] index of a sync-stream frame whose canonical body
/// starts with `prefix`. The body is postcard: the frame's `WireVersion`
/// (1) and then its kind's tag, as `RoomScopedFrameKind`'s own `Serialize`
/// writes it, both varints below 128 and so one byte each;
/// [`assert_wire_layout`] checks that holds.
fn wire_kind(prefix: &[u8]) -> usize {
    match prefix {
        [1, 19] => 0,
        [1, 20] => 1,
        [1, 21] => 2,
        [1, 22] => 3,
        [1, 23] => 4,
        [1, 1] => 5,
        [1, 3] => 6,
        [1, 2] => 7,
        [1, 27] => 8,
        [1, 28] => 9,
        [1, 29] => 10,
        _ => WIRE_OTHER,
    }
}

/// Checks what [`wire_kind`] relies on, with a prune on `channel_id`'s
/// topic: a session frame's canonical body starts with its version and its
/// kind's tag.
fn assert_wire_layout(room_id: RoomId, channel_id: RoomChannelId) {
    let topic = derive_room_scoped_gossip_topic(&authoring::channel_scope(room_id, channel_id))
        .expect("derive a channel's topic")
        .expect("a channel travels on a topic");
    let prune = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::GossipPrune { topic },
    };
    let body = encode_canonical_body(&prune).expect("encode a prune");
    assert_eq!(
        WIRE_KINDS[wire_kind(&body[..2])],
        "prune",
        "a session frame's body no longer starts with its version and tag"
    );
}

/// Where one stream direction's bytes stand in its frames: each frame is a
/// [`FRAME_HEADER_LEN`]-byte header naming its body's length, then the
/// body, whose first two bytes name its kind ([`wire_kind`]).
#[derive(Default)]
struct FrameCursor {
    /// The current frame's header bytes so far, while it is incomplete.
    header: Vec<u8>,
    /// The current frame's first body bytes, up to two.
    prefix: Vec<u8>,
    /// Body bytes of the current frame still to come; `None` while its
    /// header is.
    body_left: Option<usize>,
    /// The current frame's whole length, header included.
    frame_len: usize,
    /// Set once a header does not decode; nothing after it is counted.
    lost: bool,
}

impl FrameCursor {
    /// Feeds `bytes`, the next ones written on the stream, calling `frame`
    /// with the body prefix and the length of every frame they complete.
    fn feed(&mut self, mut bytes: &[u8], mut frame: impl FnMut(&[u8], usize)) {
        while !bytes.is_empty() && !self.lost {
            match self.body_left {
                None => {
                    let take = (FRAME_HEADER_LEN - self.header.len()).min(bytes.len());
                    self.header.extend_from_slice(&bytes[..take]);
                    bytes = &bytes[take..];
                    if self.header.len() < FRAME_HEADER_LEN {
                        return;
                    }
                    let Ok(header) = FrameHeader::decode(&self.header) else {
                        self.lost = true;
                        return;
                    };
                    let body_len = usize::try_from(header.body_len()).unwrap_or(usize::MAX);
                    self.header.clear();
                    self.prefix.clear();
                    self.frame_len = FRAME_HEADER_LEN.saturating_add(body_len);
                    self.body_left = Some(body_len);
                }
                Some(left) => {
                    let take = left.min(bytes.len());
                    let wanted = 2_usize.saturating_sub(self.prefix.len()).min(take);
                    self.prefix.extend_from_slice(&bytes[..wanted]);
                    bytes = &bytes[take..];
                    self.body_left = Some(left - take);
                }
            }
            if self.body_left == Some(0) {
                frame(&self.prefix, self.frame_len);
                self.body_left = None;
            }
        }
    }
}

/// Frames and bytes of one kind one device wrote.
#[derive(Clone, Copy, Debug, Default)]
struct WireTally {
    frames: u64,
    bytes: u64,
}

/// One device's [`WireTally`] per [`WIRE_KINDS`] entry.
type WireTallies = [WireTally; WIRE_KINDS.len()];

#[derive(Default)]
struct WireState {
    /// Every stream direction's cursor, by link, stream and writer.
    cursors: HashMap<(u64, u64, IrohEndpointId), FrameCursor>,
    counting: bool,
    /// What each device wrote while counting.
    written: HashMap<IrohEndpointId, WireTallies>,
}

/// Counts the frames and bytes every device writes over a [`MemoryNetwork`],
/// by kind, through the network's write tap: every stream direction's bytes
/// are followed frame by frame all along, and each frame completed while
/// counting is tallied for its writer. The first stream of a link carries
/// the S11a handshake; every later one a sync loop.
#[derive(Clone, Default)]
struct WireCount {
    state: Arc<Mutex<WireState>>,
}

impl WireCount {
    fn tap(&self) -> MemoryWriteTap {
        let count = self.clone();
        Arc::new(move |write: MemoryStreamWrite<'_>| count.observe(write))
    }

    fn observe(&self, write: MemoryStreamWrite<'_>) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *guard;
        let counting = state.counting;
        let written = &mut state.written;
        let cursor = state
            .cursors
            .entry((write.link, write.stream, write.writer))
            .or_default();
        cursor.feed(write.bytes, |prefix, frame_len| {
            if !counting {
                return;
            }
            let kind = if write.stream == 0 {
                WIRE_HANDSHAKE
            } else {
                wire_kind(prefix)
            };
            let tally = &mut written.entry(write.writer).or_default()[kind];
            tally.frames += 1;
            tally.bytes += frame_len as u64;
        });
    }

    /// Starts counting afresh.
    fn start(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.written.clear();
        state.counting = true;
    }

    /// Stops counting, returning what each device wrote since [`Self::start`].
    fn stop(&self) -> HashMap<IrohEndpointId, WireTallies> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.counting = false;
        std::mem::take(&mut state.written)
    }
}

/// ADR 0055 plan slice M11g, plan measurement B1: for each total Space size
/// in `HUB_B1_MEMBERS` (owner included), builds the Space in-process
/// ([`prepare_space`]), starts a full [`ScopedRoomSessionRuntime`] with the
/// production fan-out for each of its online members over one
/// [`MemoryNetwork`] -- with `HUB_B1_LINK_DELAY_MS`'s one-way delay on every
/// link, and a write tap counting what each device writes ([`WireCount`])
/// -- waits for the session graph to reach every online member, sends one
/// warm-up message per lane and waits for it everywhere, then has the
/// senders send `HUB_B1_RATE` messages a second for `HUB_B1_DURATION_S`
/// seconds, round robin over senders and channels, and waits for every
/// online member to hold every one. Offline members hold no runtime and no
/// store once they have joined. Prints one `B1D` line per configuration --
/// see this module's own top doc for the knobs and the line -- and asserts
/// nothing about M11's budgets: only that the session graph forms and the
/// warm-up arrives.
#[ignore = "ADR 0055 plan slice M11g measurement: run alone via --exact, \
            see this crate's scoped_room::b1_measurement_tests module doc"]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn b1_delivery_latency_by_member_count() {
    init_test_logging();
    let knobs = DeliveryKnobs::from_env();
    for members in knobs.member_counts.clone() {
        assert!(
            members >= 2,
            "HUB_B1_MEMBERS entries must be at least 2 (the owner plus at least one other \
             member): got {members}"
        );
        let online = knobs.online.unwrap_or(members).clamp(2, members);
        let prepared = prepare_space(&knobs, members, online).await;
        println!("{}", measure_delivery(&knobs, members, prepared).await);
    }
}

/// Runs one configuration of [`b1_delivery_latency_by_member_count`] over
/// `prepared` and returns its report line.
async fn measure_delivery(
    knobs: &DeliveryKnobs,
    members: usize,
    prepared: PreparedSpace,
) -> String {
    let PreparedSpace {
        online,
        room_id,
        lanes,
    } = prepared;
    assert_wire_layout(room_id, lanes[0].channel_id);
    let senders = lanes.iter().map(|lane| lane.sender + 1).max().unwrap_or(1);
    let channels = lanes.len() / senders;

    let wire = WireCount::default();
    let network = MemoryNetwork::new().with_write_tap(wire.tap());
    let network = match knobs.link_delay {
        Some(delay) => network.with_link_delay(delay),
        None => network,
    };
    let logs: Vec<DeliveryLog> = online
        .iter()
        .map(|account| DeliveryLog::watch(&account.app, room_id))
        .collect();
    let topology_start = Instant::now();
    let runtimes: Vec<ScopedRoomSessionRuntime> = online
        .iter()
        .map(|account| {
            ScopedRoomSessionRuntime::spawn(
                Arc::clone(&account.app),
                account.identity,
                Arc::clone(&account.device),
                network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
                network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                    as Arc<dyn ScopedListener>,
            )
        })
        .collect();
    let accounts: Vec<AccountId> = online.iter().map(RuntimeAccount::account_id).collect();
    let topology = settle_session_topology(&runtimes, &accounts, room_id, knobs.settle_bound).await;
    let topology_elapsed = topology_start.elapsed();
    settle().await;

    let warm_ups: Vec<(RoomScopeId, RoomOperationId)> = lanes
        .iter()
        .map(|lane| {
            let sender = &online[lane.sender];
            let warm_up = send(sender, room_id, lane.channel_id, "b1d-warm-up");
            (lane.scope_id, warm_up)
        })
        .collect();
    wait_for_warm_ups(&online, &warm_ups, knobs.settle_bound).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    // The measured window: everything below until delivery completes and
    // at least `HUB_B1_DURATION_S` has passed.
    metrics::reset();
    metrics::watch_writer_backlogs();
    wire.start();
    let window_start = Instant::now();
    let message_count = knobs.rate * knobs.duration.as_secs() as usize;
    let interval = match u32::try_from(knobs.rate) {
        Ok(rate) if rate > 0 => Duration::from_secs(1) / rate,
        _ => Duration::ZERO,
    };
    let mut sent = Vec::with_capacity(message_count);
    for index in 0..message_count {
        let due = window_start + interval * u32::try_from(index).expect("a bounded message count");
        tokio::time::sleep_until(tokio::time::Instant::from_std(due)).await;
        let lane = (index % senders) * channels + (index / senders) % channels;
        let sender = &online[lanes[lane].sender];
        let text = format!("b1d-{index}");
        let operation_id = send(sender, room_id, lanes[lane].channel_id, &text);
        sent.push(Sent {
            operation_id,
            lane,
            at: Instant::now(),
        });
    }
    let last_send = sent.last().map_or(window_start, |message| message.at);
    let (completed_at, undelivered) =
        wait_for_delivery(&online, &lanes, &sent, last_send + knobs.settle_bound).await;
    let window_floor = window_start + knobs.duration;
    if Instant::now() < window_floor {
        tokio::time::sleep_until(tokio::time::Instant::from_std(window_floor)).await;
    }
    let written = wire.stop();
    let window = window_start.elapsed();
    let backlog = metrics::writer_backlog_snapshot();
    let phases = metrics::snapshot();

    // Latency: every arrival of a measured message at an online account
    // other than its sender.
    let sent_by_id: HashMap<RoomOperationId, (usize, Instant)> = sent
        .iter()
        .map(|message| {
            (
                message.operation_id,
                (lanes[message.lane].sender, message.at),
            )
        })
        .collect();
    let mut latencies_ms = Vec::with_capacity(sent.len() * online.len());
    let mut last_arrival = last_send;
    for (index, log) in logs.iter().enumerate() {
        for (operation_id, at) in log.arrivals() {
            let Some(&(sender, sent_at)) = sent_by_id.get(&operation_id) else {
                continue;
            };
            if sender != index {
                let latency = at.saturating_duration_since(sent_at);
                latencies_ms.push(latency.as_secs_f64() * 1000.0);
                last_arrival = last_arrival.max(at);
            }
        }
    }
    latencies_ms.sort_by(|a, b| a.partial_cmp(b).expect("finite latency"));
    let deliveries = sent.len() * (online.len() - 1);
    let delivered = deliveries - undelivered;
    let settle_at = if undelivered == 0 && latencies_ms.len() == deliveries {
        last_arrival
    } else {
        completed_at
    };
    let admissions: u64 = sent
        .iter()
        .map(|message| {
            let sender = lanes[message.lane].sender;
            online
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != sender)
                .map(|(_, account)| account.admissions_of(message.operation_id))
                .sum::<u64>()
        })
        .sum();
    let gossip: Vec<GossipStateSize> = online
        .iter()
        .map(|account| account.gossip_state(room_id))
        .collect();

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }

    let ratio = |numerator: f64, denominator: usize| {
        if denominator == 0 {
            0.0
        } else {
            numerator / denominator as f64
        }
    };
    let lagged: u64 = logs.iter().map(DeliveryLog::lagged).sum();
    let link_delay_ms = knobs.link_delay.unwrap_or_default().as_millis();
    let admissions_per_delivery = ratio(admissions as f64, delivered);
    let settle_ms = settle_at.saturating_duration_since(last_send).as_secs_f64() * 1000.0;
    let mut line = ReportLine(String::from("B1D"));
    line.count("members", members)
        .count("online", online.len())
        .count("senders", senders)
        .count("rate", knobs.rate)
        .count("duration_s", knobs.duration.as_secs())
        .count("channels", channels)
        .count("link_delay_ms", link_delay_ms)
        .count("messages", sent.len())
        .count("deliveries", deliveries)
        .count("delivered", delivered)
        .count("samples", latencies_ms.len())
        .count("lagged", lagged)
        .measure("p50_ms", percentile_ms(&latencies_ms, 0.50))
        .measure("p95_ms", percentile_ms(&latencies_ms, 0.95))
        .measure("max_ms", latencies_ms.last().copied().unwrap_or(0.0))
        .measure("admissions_per_delivery", admissions_per_delivery)
        .measure("settle_ms", settle_ms)
        .measure("topology_ms", topology_elapsed.as_secs_f64() * 1000.0)
        .measure("sessions_mean", topology.member_live_sessions_mean())
        .count("max_hop", topology.max_hop_distance())
        .measure("window_s", window.as_secs_f64());

    // What each online device wrote per minute, by kind: the mean over the
    // online devices, and the most any one of them wrote.
    let minutes = (window.as_secs_f64() / 60.0).max(f64::MIN_POSITIVE);
    let mut totals: WireTallies = Default::default();
    let mut max_device_bytes = 0_u64;
    for tallies in written.values() {
        for (total, tally) in totals.iter_mut().zip(tallies) {
            total.frames += tally.frames;
            total.bytes += tally.bytes;
        }
        let device_bytes: u64 = tallies.iter().map(|tally| tally.bytes).sum();
        max_device_bytes = max_device_bytes.max(device_bytes);
    }
    let per_device_minute = |count: u64| ratio(count as f64, online.len()) / minutes;
    for (kind, total) in WIRE_KINDS.iter().zip(&totals) {
        let frames = per_device_minute(total.frames);
        line.measure(&format!("frames_per_min.{kind}"), frames);
    }
    let all_frames: u64 = totals.iter().map(|tally| tally.frames).sum();
    line.measure("frames_per_min.total", per_device_minute(all_frames));
    for (kind, total) in WIRE_KINDS.iter().zip(&totals) {
        let bytes = per_device_minute(total.bytes);
        line.measure(&format!("bytes_per_min.{kind}"), bytes);
    }
    let all_bytes: u64 = totals.iter().map(|tally| tally.bytes).sum();
    let max_device_bytes_per_min = max_device_bytes as f64 / minutes;
    let over_soft_ms = backlog.max_over_soft.as_secs_f64() * 1000.0;
    line.measure("bytes_per_min.total", per_device_minute(all_bytes))
        .measure("max_device_bytes_per_min", max_device_bytes_per_min)
        .count("max_queue_bytes", backlog.max_backlog_bytes)
        .measure("max_over_soft_ms", over_soft_ms)
        .count("queues_over_soft", backlog.queues_over_soft);

    let gossip_bytes: Vec<usize> = gossip.iter().map(GossipStateSize::approx_bytes).collect();
    let gossip_max = gossip_bytes.iter().copied().max().unwrap_or(0);
    let gossip_total: usize = gossip_bytes.iter().sum();
    let gossip_mean = ratio(gossip_total as f64, gossip_bytes.len());
    let most = |field: fn(&GossipStateSize) -> usize| gossip.iter().map(field).max().unwrap_or(0);
    line.count("gossip_state_bytes.max", gossip_max)
        .measure("gossip_state_bytes.mean", gossip_mean)
        .count("gossip_seen.max", most(|size| size.seen))
        .count("gossip_digests.max", most(|size| size.digests))
        .count("gossip_topics.max", most(|size| size.topics))
        .count("gossip_neighbours.max", most(|size| size.neighbours))
        .count("gossip_tracked.max", most(|size| size.tracked_operations))
        .count("gossip_timers.max", most(|size| size.timers));
    for (name, snapshot) in &phases {
        let mean_us = snapshot.mean_nanos() / 1000.0;
        line.count(&format!("phase.{name}.calls"), snapshot.calls)
            .measure(&format!("phase.{name}.mean_us"), mean_us);
    }
    line.0
}

/// The design's budget for online presence (plan slice S44g): presence and
/// typing bytes one online device writes per second.
const PRESENCE_BUDGET_BYTES_PER_SECOND: f64 = 20_000.0;

/// Plan slice S44g (ADR 0055 owner decisions 77 and 78): for each Space
/// size in `HUB_B1_PRESENCE_ONLINE`, every member online, builds the Space
/// ([`prepare_space`]), starts every member's full runtime over one
/// [`MemoryNetwork`] whose write tap counts what each device writes
/// ([`WireCount`]), waits for the session graph and
/// `HUB_B1_PRESENCE_WARM_UP_S` more, then counts `HUB_B1_PRESENCE_WINDOW_S`
/// seconds of an idle Space. Prints one `B1P` line per configuration (see
/// this module's own top doc) and asserts that the mean device writes at
/// most [`PRESENCE_BUDGET_BYTES_PER_SECOND`] of presence and typing frames.
#[ignore = "plan slice S44g measurement: run alone via --exact, \
            see this crate's scoped_room::b1_measurement_tests module doc"]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn b1_presence_bandwidth_by_online_count() {
    init_test_logging();
    let warm_up = Duration::from_secs(env_usize("HUB_B1_PRESENCE_WARM_UP_S", 70) as u64);
    let window = Duration::from_secs(env_usize("HUB_B1_PRESENCE_WINDOW_S", 180) as u64);
    let settle_bound = env_usize("HUB_B1_SETTLE_SECS", DEFAULT_B1_SETTLE_SECS) as u64;
    for online in env_counts("HUB_B1_PRESENCE_ONLINE", &[100, 500]) {
        assert!(
            online >= 2,
            "HUB_B1_PRESENCE_ONLINE entries must be at least 2: got {online}"
        );
        let knobs = DeliveryKnobs {
            member_counts: vec![online],
            online: Some(online),
            senders: 1,
            rate: 0,
            duration: window,
            channels: 1,
            link_delay: None,
            settle_bound: Duration::from_secs(settle_bound),
        };
        let prepared = prepare_space(&knobs, online, online).await;
        println!(
            "{}",
            measure_presence(&knobs, prepared, warm_up, window).await
        );
    }
}

/// Runs one configuration of [`b1_presence_bandwidth_by_online_count`] over
/// `prepared` and returns its report line.
async fn measure_presence(
    knobs: &DeliveryKnobs,
    prepared: PreparedSpace,
    warm_up: Duration,
    window: Duration,
) -> String {
    let PreparedSpace {
        online,
        room_id,
        lanes,
    } = prepared;
    assert_wire_layout(room_id, lanes[0].channel_id);

    let wire = WireCount::default();
    let network = MemoryNetwork::new().with_write_tap(wire.tap());
    let runtimes: Vec<ScopedRoomSessionRuntime> = online
        .iter()
        .map(|account| {
            ScopedRoomSessionRuntime::spawn(
                Arc::clone(&account.app),
                account.identity,
                Arc::clone(&account.device),
                network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
                network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                    as Arc<dyn ScopedListener>,
            )
        })
        .collect();
    let accounts: Vec<AccountId> = online.iter().map(RuntimeAccount::account_id).collect();
    let topology = settle_session_topology(&runtimes, &accounts, room_id, knobs.settle_bound).await;
    tokio::time::sleep(warm_up).await;

    wire.start();
    let window_start = Instant::now();
    tokio::time::sleep(window).await;
    let written = wire.stop();
    let seconds = window_start.elapsed().as_secs_f64().max(f64::MIN_POSITIVE);
    let online_at_owner = online[0]
        .app
        .scoped_rooms()
        .space_presence(room_id)
        .map(|members| members.iter().filter(|member| member.online).count())
        .unwrap_or(0);
    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }

    let devices = online.len() as f64;
    let minutes = seconds / 60.0;
    let mut totals: WireTallies = Default::default();
    let mut max_device_bytes = 0_u64;
    for tallies in written.values() {
        for kind in WIRE_PRESENCE {
            totals[kind].frames += tallies[kind].frames;
            totals[kind].bytes += tallies[kind].bytes;
        }
        let device_bytes: u64 = WIRE_PRESENCE.iter().map(|kind| tallies[*kind].bytes).sum();
        max_device_bytes = max_device_bytes.max(device_bytes);
    }
    let all_bytes: u64 = WIRE_PRESENCE.iter().map(|kind| totals[*kind].bytes).sum();
    let all_frames: u64 = WIRE_PRESENCE.iter().map(|kind| totals[*kind].frames).sum();
    let mean_bytes_per_second = all_bytes as f64 / devices / seconds;

    let mut line = ReportLine(String::from("B1P"));
    line.count("online", online.len())
        .count("online_at_owner", online_at_owner)
        .measure("sessions_mean", topology.member_live_sessions_mean())
        .measure("window_s", seconds);
    for kind in WIRE_PRESENCE {
        let frames = totals[kind].frames as f64 / devices / minutes;
        line.measure(&format!("frames_per_min.{}", WIRE_KINDS[kind]), frames);
    }
    for kind in WIRE_PRESENCE {
        let bytes = totals[kind].bytes as f64 / devices / minutes;
        line.measure(&format!("bytes_per_min.{}", WIRE_KINDS[kind]), bytes);
    }
    line.measure("presence_bytes_per_s.mean", mean_bytes_per_second)
        .measure(
            "presence_bytes_per_s.max",
            max_device_bytes as f64 / seconds,
        )
        .measure(
            "presence_frames_per_s.mean",
            all_frames as f64 / devices / seconds,
        )
        .measure("budget_bytes_per_s", PRESENCE_BUDGET_BYTES_PER_SECOND);
    assert!(
        mean_bytes_per_second <= PRESENCE_BUDGET_BYTES_PER_SECOND,
        "online presence is over its budget: {}",
        line.0
    );
    line.0
}

/// One report line being written: its label, then `key=value` fields,
/// space-separated.
struct ReportLine(String);

impl ReportLine {
    /// Appends a whole-number field.
    fn count(&mut self, key: &str, value: impl std::fmt::Display) -> &mut Self {
        write!(self.0, " {key}={value}").expect("a String takes every write");
        self
    }

    /// Appends a measured field, with three decimals.
    fn measure(&mut self, key: &str, value: f64) -> &mut Self {
        write!(self.0, " {key}={value:.3}").expect("a String takes every write");
        self
    }
}

// ---------------------------------------------------------------------
// relayed_admission_pages_stay_within_budget: what one relayed admission
// commit writes, counted by `hub_store::swarm_hooks`.
// ---------------------------------------------------------------------

/// Members of the page-budget Space, the owner included, as in the stress
/// run.
#[cfg(feature = "swarm-hooks")]
const BUDGET_MEMBERS: usize = 20;
/// Its open channels.
#[cfg(feature = "swarm-hooks")]
const BUDGET_CHANNELS: usize = 10;
/// Members who send, the owner first; the reader who admits is the member
/// after them, and the rest are gone once they have joined.
#[cfg(feature = "swarm-hooks")]
const BUDGET_SENDERS: usize = 3;
/// Messages each sender writes in each channel before the measure: the
/// history the reader already holds.
#[cfg(feature = "swarm-hooks")]
const BUDGET_HISTORY_PER_LANE: usize = 10;
/// Relayed plain-text creates measured, one admission commit each: two per
/// lane, within one burst of the per-author rate limit.
#[cfg(feature = "swarm-hooks")]
const BUDGET_MEASURED: usize = 60;
/// The most pages one relayed admission commit of a received plain-text
/// create may write on average
/// (`hub_store::Store::commit_room_scoped_relayed_admission`). Today's layout
/// (schema 130) is modeled at ~30-33 pages at this Space's table sizes (the
/// store consolidation design, section 1, models ~35 at the quiet stress
/// run's larger tables); this is that plus a margin, to be set to the first
/// measured mean plus ~10%. The co-located layout (schema 131) lowers it to
/// ~22-24.
#[cfg(feature = "swarm-hooks")]
const RELAYED_ADMISSION_PAGE_BUDGET: f64 = 38.0;

/// A sender's writer lane in one channel: the sender's index among the
/// senders, the channel and the lane's scope.
#[cfg(feature = "swarm-hooks")]
type BudgetLane = (usize, RoomChannelId, RoomScopeIdBody);

/// One message a sender wrote, with its object, ready for another member to
/// admit.
#[cfg(feature = "swarm-hooks")]
type BudgetMessage = (SignedRoomScopedOperation, Vec<RoomScopedAdmissionObject>);

/// `senders[lane.0]` sends `text` in its lane `lane`.
#[cfg(feature = "swarm-hooks")]
fn budget_send(
    senders: &[&TestAccount],
    room_id: RoomId,
    lane: BudgetLane,
    text: &str,
) -> BudgetMessage {
    let (sender, channel_id, scope) = lane;
    let account = senders[sender];
    let sent = account
        .app
        .scoped_rooms()
        .send_text(account.device(), room_id, channel_id, text, test_now_ms())
        .unwrap_or_else(|error| panic!("sending {text:?} failed: {error:?}"));
    let operation = durable_operation(&account.app, scope, sent.operation_id);
    let objects = message_object(&account.app, &operation)
        .into_iter()
        .collect();
    (operation, objects)
}

/// Store consolidation slice S0: the pages one relayed admission commit
/// writes for a received plain-text create, in a Space shaped like the
/// stress run's -- [`BUDGET_MEMBERS`] members, [`BUDGET_CHANNELS`] open
/// channels, [`BUDGET_SENDERS`] senders with a lane in every channel and
/// [`BUDGET_HISTORY_PER_LANE`] messages of history in each -- stay within
/// [`RELAYED_ADMISSION_PAGE_BUDGET`] on average. The reader admits
/// [`BUDGET_MEASURED`] creates one at a time, round robin over the lanes,
/// each on an existing chain of another account, and the commit's bytes are
/// counted on this thread alone
/// (`hub_store::swarm_hooks::take_thread_writes`), so tests running beside it
/// do not count. No runtime runs during measurement, so neither the decrypt
/// worker nor the relayed flush commits here; the bloat report has their pages per commit.
/// Prints one `PAGE_BUDGET` line with the measured mean and maximum.
#[cfg(feature = "swarm-hooks")]
#[test]
fn relayed_admission_pages_stay_within_budget() {
    use hub_core::limits::{SPACE_MESSAGE_RATE_LIMIT_CREATES, SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS};
    use hub_store::swarm_hooks::{PAGE_BYTES, take_thread_writes};

    // A member who is not the owner may create at most
    // `SPACE_MESSAGE_RATE_LIMIT_CREATES` in a channel within the rate
    // window, by signed time, which here is the wall clock: the senders write
    // in bursts of that many per lane and wait the window out after each.
    let wait_out_rate_limit = || {
        std::thread::sleep(Duration::from_millis(
            SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS + 100,
        ));
    };
    const _: () = assert!(
        BUDGET_MEASURED <= SPACE_MESSAGE_RATE_LIMIT_CREATES * BUDGET_SENDERS * BUDGET_CHANNELS
    );

    let owner = TestAccount::create("budget-owner");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Budget Space", test_now_ms())
        .expect("create space")
        .room_id;
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("owner local authority");

    // Every member joins in one group, as `join_members` joins one: the
    // owner invites them all, each imports the Space so far and accepts,
    // and the owner admits the acceptances.
    let mut members: Vec<TestAccount> = (1..BUDGET_MEMBERS)
        .map(|index| TestAccount::create(&format!("budget-member-{index}")))
        .collect();
    let tickets: Vec<ScopedInviteTicket> = members
        .iter()
        .map(|member| {
            owner
                .app
                .scoped_rooms()
                .invite(owner.device(), room_id, member.account_id(), test_now_ms())
                .expect("invite member")
        })
        .collect();
    let space = SpaceSoFar {
        room_id,
        operations: causal_order(space_scope_operations(&owner.app, room_id)),
        authorities: vec![Arc::clone(&owner_authority)],
    };
    let mut authorities = vec![owner_authority];
    let mut acceptances = Vec::with_capacity(members.len());
    for (member, ticket) in members.iter().zip(&tickets) {
        let (authority, acceptance) = accept_invite(&member.app, member.device(), ticket, &space);
        owner
            .app
            .scoped_rooms()
            .register_account_authority(Arc::clone(&authority));
        authorities.push(authority);
        acceptances.push(acceptance);
    }
    let accepted: Vec<RoomOperationId> = acceptances
        .iter()
        .map(|acceptance| acceptance.unsigned.operation_id)
        .collect();
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, acceptances, Vec::new())
        .expect("owner imports acceptances");
    assert!(
        accepted.iter().all(|id| report.admitted.contains(id)),
        "the owner did not admit every acceptance: {report:?}"
    );
    // The senders after the owner and the reader stay; the rest are gone.
    drop(members.split_off(BUDGET_SENDERS));

    let channel_ids: Vec<RoomChannelId> = (0..BUDGET_CHANNELS)
        .map(|index| {
            owner
                .app
                .scoped_rooms()
                .create_channel(
                    owner.device(),
                    room_id,
                    &format!("budget-{index}"),
                    test_now_ms(),
                )
                .expect("create channel")
        })
        .collect();
    let mut operations = causal_order(space_scope_operations(&owner.app, room_id));
    for channel_id in &channel_ids {
        let channel_operations = channel_scope_operations(&owner.app, room_id, *channel_id);
        operations.extend(causal_order(channel_operations));
    }
    for member in &members {
        register_authorities(&member.app, member.account_id(), &authorities[1..]);
        import_missing(&member.app, room_id, &operations);
    }

    let senders: Vec<&TestAccount> = std::iter::once(&owner)
        .chain(&members[..BUDGET_SENDERS - 1])
        .collect();
    let reader = &members[BUDGET_SENDERS - 1];
    let mut lanes: Vec<BudgetLane> = Vec::with_capacity(BUDGET_SENDERS * BUDGET_CHANNELS);
    let mut lane_operations = Vec::new();
    for (sender, account) in senders.iter().enumerate() {
        for channel_id in &channel_ids {
            account
                .app
                .scoped_rooms()
                .ensure_writer_lane(account.device(), room_id, *channel_id, test_now_ms())
                .expect("open a sender's writer lane");
            let basis = channel_lane(&account.app, room_id, *channel_id, account.account_id());
            let scope = authoring::writer_scope(room_id, *channel_id, account.account_id(), basis);
            lanes.push((sender, *channel_id, scope));
            lane_operations.extend(
                authoring::fetch_scope_operations(account.app.store(), scope)
                    .expect("read a sender's writer lane"),
            );
        }
    }
    let lane_operations = causal_order(lane_operations);
    for account in senders.iter().copied().chain([reader]) {
        import_missing(&account.app, room_id, &lane_operations);
    }

    // The history the reader holds before the measure, admitted in chunks;
    // the measure starts after a wait as well.
    let mut history: Vec<BudgetMessage> = Vec::new();
    for round in 0..BUDGET_HISTORY_PER_LANE {
        for lane in &lanes {
            history.push(budget_send(
                &senders,
                room_id,
                *lane,
                &format!("history-{round}"),
            ));
        }
        if (round + 1) % SPACE_MESSAGE_RATE_LIMIT_CREATES == 0
            || round + 1 == BUDGET_HISTORY_PER_LANE
        {
            wait_out_rate_limit();
        }
    }
    // Finish the same permission work the runtime owns before measuring admissions.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !reader
        .app
        .scoped_rooms()
        .run_decrypt_chunk(reader.device(), room_id)
        .expect("reader runs its initial permission work")
        .emptied
    {
        assert!(
            Instant::now() < deadline,
            "reader permission work did not settle"
        );
    }
    for chunk in history.chunks(IMPORT_CHUNK) {
        let operations = chunk
            .iter()
            .map(|(operation, _)| operation.clone())
            .collect();
        let objects = chunk
            .iter()
            .flat_map(|(_, objects)| objects.iter().cloned())
            .collect();
        let report = reader
            .app
            .scoped_rooms()
            .import_operations(room_id, operations, objects)
            .expect("reader imports history");
        assert!(
            report.rejected.is_empty() && report.pending.is_empty(),
            "the reader did not admit its history: {report:?}"
        );
    }

    let mut pages = Vec::with_capacity(BUDGET_MEASURED);
    for index in 0..BUDGET_MEASURED {
        let (operation, objects) = budget_send(
            &senders,
            room_id,
            lanes[index % lanes.len()],
            &format!("measured-{index}"),
        );
        // The sender's own commit ran on this thread too: it is not the
        // reader's.
        let _ = take_thread_writes();
        let report = reader
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation], objects)
            .expect("reader admits a relayed create");
        assert!(
            report.rejected.is_empty() && report.pending.is_empty(),
            "the reader did not admit create {index}: {report:?}"
        );
        let commits: Vec<_> = take_thread_writes()
            .into_iter()
            .filter(|site| site.file.ends_with("room_scoped_admission.rs"))
            .collect();
        let [commit] = commits.as_slice() else {
            panic!("create {index}: one admission commit expected, found {commits:?}");
        };
        assert_eq!(
            (commit.counters.transactions, commit.counters.syncs),
            (1, 0),
            "create {index}: a relayed admission commit does not wait for the disk: {commit:?}"
        );
        pages.push(commit.counters.bytes_written as f64 / PAGE_BYTES as f64);
    }

    let mean = pages.iter().sum::<f64>() / pages.len() as f64;
    let max = pages.iter().copied().fold(0.0, f64::max);
    let mut line = ReportLine(String::from("PAGE_BUDGET"));
    line.count("members", BUDGET_MEMBERS)
        .count("channels", BUDGET_CHANNELS)
        .count("lanes", lanes.len())
        .count("history", history.len())
        .count("measured", BUDGET_MEASURED)
        .measure("pages_per_commit.mean", mean)
        .measure("pages_per_commit.max", max)
        .measure("budget", RELAYED_ADMISSION_PAGE_BUDGET);
    println!("{}", line.0);
    assert!(
        mean <= RELAYED_ADMISSION_PAGE_BUDGET,
        "relayed admission commits are over their page budget: {}",
        line.0
    );
}

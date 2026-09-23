//! ADR 0055 plan slice B1a: release-mode baseline measurement and profile of
//! the scoped-room admission and read path, taken *before* S27 (bounded
//! fan-out), S28 (stop refolding on admission and reads) and S29 (indexed
//! message paging) change it. B1b reruns both tests below, unchanged, after
//! those three land, so the two runs are directly comparable.
//!
//! Per the plan's own "Performance before the MVP ships" section:
//! `admission::admit_batch` loads every durable operation of each scope a
//! batch touches (the Space, the channel and the author's whole writer lane)
//! through `authoring::fetch_scope_operations`, then folds all of it with
//! `hub_room::reduce_scoped_space`, so each admitted message costs as much as
//! its author's own history; `authoring::fetch_state` -- and so
//! `messages`/`channels`/`list_spaces` -- refolds a scope's whole history on
//! every call, the same way. S14 measured delivery dropping from about 12 to
//! about 7 messages per 15 seconds once roughly a hundred messages were
//! already in a channel (debug build). The two tests here measure that shape
//! directly, in release mode, and [`super::metrics`]'s phase timers show
//! *where* the time actually goes, so S28's redesign is aimed at the real
//! cost rather than a guess.
//!
//! Both tests are `#[ignore]` (never run by an ordinary `cargo test`) and
//! **must each run alone**, one process per test -- see
//! `super::metrics`'s own module doc for exactly why (the phase-timer
//! registry is process-wide, and the default test harness otherwise runs
//! `#[test]`/`#[tokio::test]` functions concurrently):
//!
//! ```text
//! cargo test --release -p hub-app --lib -- --ignored --exact scoped_room::b1_measurement_tests::b1_admission_and_read_cost_by_channel_depth
//! cargo test --release -p hub-app --lib -- --ignored --exact scoped_room::b1_measurement_tests::b1_delivery_latency_by_member_count
//! ```
//!
//! Env vars (all optional):
//!
//! - `HUB_B1_DEPTH` (default `1000`): total messages
//!   [`b1_admission_and_read_cost_by_channel_depth`] sends, in rounds of 100.
//! - `HUB_B1_MEMBERS` (default `2,10`): comma-separated total Space sizes
//!   (owner included, matching the ADR's own "an *N*-member Space" usage)
//!   [`b1_delivery_latency_by_member_count`] runs, one full scenario per
//!   value.
//! - `HUB_B1_SETTLE_SECS` (default `90`): real-second bound
//!   [`b1_delivery_latency_by_member_count`] allows the live scoped-room
//!   session graph to reach every member from the owner before panicking --
//!   see [`settle_session_topology`]'s own doc.
//! - `HUB_B1_MESSAGES` (default `200`): messages the sender authors per
//!   member-count run in [`b1_delivery_latency_by_member_count`], one every
//!   100 ms of real time.
//! - `HUB_B1_REPORT_DIR`: when set, each test writes one JSON report to
//!   `<HUB_B1_REPORT_DIR>/<test name>.json` (the directory is created if
//!   missing). Either way, both tests also print a compact human summary
//!   with `println!`.
//! - `RUST_LOG`: when set, [`b1_delivery_latency_by_member_count`] installs a
//!   `tracing` subscriber, so the session runtime's own diagnostics show why
//!   a session graph did not form (see [`init_test_logging`]).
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
//! `crates/hub-app/Cargo.toml` does not list it, and this slice's own touch
//! list does not include that manifest, so every JSON report below is
//! written by hand with plain `format!` calls rather than a real serializer.
//! Every string embedded in it is a `&'static` identifier this module
//! controls (a phase name, a fixed field name, a test name); nothing here
//! ever JSON-encodes untrusted or free-form text, so no escaping is needed.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{ScopedMessagePageRequest, ScopedRoomSessionRuntime, authoring, metrics};

// ---------------------------------------------------------------------
// Env vars and small numeric/report helpers shared by both tests.
// ---------------------------------------------------------------------

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

/// Parses `HUB_B1_MEMBERS` into a list of total Space sizes (owner
/// included); falls back to `[2, 10]` when unset, empty or unparseable.
fn env_member_counts() -> Vec<usize> {
    let parsed: Vec<usize> = std::env::var("HUB_B1_MEMBERS")
        .ok()
        .map(|value| {
            value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default();
    if parsed.is_empty() {
        vec![2, 10]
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
/// `restart` (nothing here needs it). `dir` (not `_dir`: this file actually
/// reads it back, for [`directory_size_bytes`]) must outlive every store
/// operation below.
struct TestAccount {
    dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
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
            dir,
            app,
            identity,
            unlocked,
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
    let state = authoring::fetch_state(
        app,
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold Space and channel state");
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

/// One locally created account, its own bound (but never dialed-by-hand)
/// endpoint identity, and its data directory -- trimmed copy of
/// `end_to_end_tests.rs`'s own `TestAccount`. `_dir` is never read again
/// after `create` (this test tracks no store-size metric), but must outlive
/// every store operation below, including this account's own runtime.
struct RuntimeAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl RuntimeAccount {
    async fn create(password: &str) -> Self {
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
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        Self {
            _dir: dir,
            app,
            identity,
            device,
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// One poll of every runtime's own
/// [`ScopedRoomSessionRuntime::connected_peers`] for `room_id`:
/// `own_counts[i]` is `accounts[i]`'s own reported live-session count
/// (index-aligned with both `runtimes` and `accounts`, owner at index `0`,
/// matching how both are built in [`b1_delivery_latency_by_member_count`]),
/// and the returned adjacency is the *undirected* closure of every reported
/// edge: an edge counts as soon as either endpoint reports it. Each side of
/// a session installs it into its own state independently
/// (`session_runtime.rs`'s own `install_session` runs once per side, on
/// that side's own handshake completion), so the two sides can briefly
/// disagree around install or teardown; requiring both directions to agree
/// before counting an edge would only make settling flakier for no real
/// benefit. Used by both [`settle_session_topology`]'s own poll loop and the
/// one-shot post-delivery snapshot in [`poll_session_topology`].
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

/// One point-in-time read of the live scoped-room session graph in a
/// `b1_delivery_latency_by_member_count` run, in report shape: the owner's
/// and each member's own live session count
/// (`connected_peers(room_id).len()`), and each member's BFS hop distance
/// from the owner. Replaces this test's former authority-based
/// `owner_live_sessions`/`member_live_sessions_*` fields, which counted
/// known peer-governance authorities (a much weaker, misleadingly-named
/// signal -- see this module's own top doc) rather than anything about live
/// sessions. `member_live_sessions`/`member_hops` are index-aligned with the
/// run's own `members`. `None` in `member_hops` means the graph this
/// snapshot polled did not reach that member at all;
/// [`settle_session_topology`] itself never returns one with any `None` in
/// it, but the post-delivery snapshot from [`poll_session_topology`] can.
struct SessionTopology {
    owner_live_sessions: usize,
    member_live_sessions: Vec<usize>,
    member_hops: Vec<Option<usize>>,
}

impl SessionTopology {
    /// Builds a report-shaped snapshot from one [`poll_session_graph`]
    /// call's results: `own_counts`/`accounts` are that call's own
    /// parameter and first return value, and `hops` is
    /// [`hop_distances_from_owner`]'s own result over its second one.
    fn from_poll(
        accounts: &[AccountId],
        owner_account: AccountId,
        own_counts: &[usize],
        hops: &BTreeMap<AccountId, usize>,
    ) -> Self {
        debug_assert_eq!(accounts.first().copied(), Some(owner_account));
        Self {
            owner_live_sessions: own_counts[0],
            member_live_sessions: own_counts[1..].to_vec(),
            member_hops: accounts[1..]
                .iter()
                .map(|account| hops.get(account).copied())
                .collect(),
        }
    }

    /// Min, max and mean of [`Self::member_live_sessions`]; `(0, 0, 0.0)`
    /// for zero members, which never happens here (every run has the owner
    /// plus at least one other member).
    fn member_live_sessions_stats(&self) -> (usize, usize, f64) {
        let min = self.member_live_sessions.iter().copied().min().unwrap_or(0);
        let max = self.member_live_sessions.iter().copied().max().unwrap_or(0);
        let mean = if self.member_live_sessions.is_empty() {
            0.0
        } else {
            self.member_live_sessions.iter().sum::<usize>() as f64
                / self.member_live_sessions.len() as f64
        };
        (min, max, mean)
    }

    /// The largest hop distance among reachable members; `None` if every
    /// member is unreachable (only possible for a post-delivery snapshot).
    fn max_hop_distance(&self) -> Option<usize> {
        self.member_hops.iter().copied().flatten().max()
    }

    fn to_json(&self) -> String {
        let (min, max, mean) = self.member_live_sessions_stats();
        let hop_items: Vec<String> = self
            .member_hops
            .iter()
            .map(|hop| json_optional_usize(*hop))
            .collect();
        format!(
            "{{\"owner_live_sessions\":{},\"member_live_sessions_min\":{min},\
             \"member_live_sessions_max\":{max},\"member_live_sessions_mean\":{mean:.4},\
             \"member_hop_distances\":[{}],\"max_hop_distance\":{}}}",
            self.owner_live_sessions,
            hop_items.join(","),
            json_optional_usize(self.max_hop_distance()),
        )
    }
}

/// Renders `value` as a JSON number, or the JSON `null` literal for `None`
/// -- this module's hand-written JSON (see this module's own top doc) never
/// omits a key, so an absent reading (an unreachable member's hop distance)
/// still needs a valid token in its place.
fn json_optional_usize(value: Option<usize>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => "null".to_string(),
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

/// Default bound for [`settle_session_topology`], in real seconds --
/// overridable via `HUB_B1_SETTLE_SECS`; see this module's own top doc.
const DEFAULT_B1_SETTLE_SECS: usize = 90;

/// One immediate poll of the live-session topology, with no waiting -- used
/// for the post-delivery snapshot in [`b1_delivery_latency_by_member_count`],
/// where "the graph no longer reaches every member" is itself an
/// interesting diagnostic rather than a failure (unlike at settle, nothing
/// here requires full reachability).
async fn poll_session_topology(
    runtimes: &[ScopedRoomSessionRuntime],
    accounts: &[AccountId],
    owner_account: AccountId,
    room_id: RoomId,
) -> SessionTopology {
    let (own_counts, adjacency) = poll_session_graph(runtimes, accounts, room_id).await;
    let hops = hop_distances_from_owner(&adjacency, owner_account);
    SessionTopology::from_poll(accounts, owner_account, &own_counts, &hops)
}

/// Polls the live scoped-room session graph (see [`poll_session_graph`])
/// every `POLL_INTERVAL` of real time until every account in `accounts`
/// other than `owner_account` is BFS-reachable from it over that graph,
/// bounded by `HUB_B1_SETTLE_SECS` real seconds (default
/// [`DEFAULT_B1_SETTLE_SECS`], matching `end_to_end_tests.rs`'s own
/// `WAIT_FOR_HARD_BOUND`/this module's former `B1_SETTLE_BOUND`). Reachable
/// here means reachable at all, possibly through other members, not only
/// directly from the owner: ADR 0055 plan slice S27's bounded fan-out (owner
/// decision 24) caps every device at 5 outbound and 15 inbound member
/// sessions per Space, so once a run has more members than that a member
/// can only ever be settled through a relay, never a direct owner session.
/// The condition itself needs `.await`
/// ([`ScopedRoomSessionRuntime::connected_peers`] is an async runtime
/// command), so this is its own loop rather than a call through a
/// sync-condition helper like `end_to_end_tests.rs`'s own `wait_for`. Panics
/// naming exactly which members never became reachable and every runtime's
/// own live-session count if the bound is hit.
async fn settle_session_topology(
    runtimes: &[ScopedRoomSessionRuntime],
    accounts: &[AccountId],
    owner_account: AccountId,
    room_id: RoomId,
) -> SessionTopology {
    const POLL_INTERVAL: Duration = Duration::from_millis(200);
    let settle_bound =
        Duration::from_secs(env_usize("HUB_B1_SETTLE_SECS", DEFAULT_B1_SETTLE_SECS) as u64);
    let deadline = tokio::time::Instant::now() + settle_bound;
    loop {
        let topology = poll_session_topology(runtimes, accounts, owner_account, room_id).await;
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
                "session graph never reached every member within {settle_bound:?}: \
                 unreachable={unreachable:?} peer_counts=[{}]",
                peer_counts.join(", ")
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One non-blocking sweep: for every member, advances its own delivery
/// cursor (`next_index`) as far as newly-durable messages allow, recording
/// each message's latency (against `send_instants`, same index as
/// `operation_ids`) the *first* time it is observed durable in the sender's
/// `scope_id`. Uses only the raw, uninstrumented
/// `Store::room_scoped_durable_operation` point lookup -- "a cheap store
/// lookup, never a decrypt loop" -- so sweeping's own cost never shows up as
/// `FetchScopeOperations`/`ReduceScopedSpace` in the run's phase snapshot:
/// those must reflect only each member's own `admit_batch` admission, not
/// this harness checking for it. Because a writer lane admits strictly in
/// causal order, each member's own cursor only ever needs to check its
/// *next* unseen message, so one sweep costs at most `members.len()` point
/// lookups, never a scan of everything sent so far.
///
/// Callers must sweep *while sending is still in progress*, not only after
/// it finishes: polling only after the whole send phase ends would
/// time-stamp every early message's "latency" as roughly the entire send
/// phase's own duration (whenever the first post-send sweep happens to
/// reach it), not the moment it actually became durable.
fn sweep_delivery(
    members: &[RuntimeAccount],
    scope_id: RoomScopeId,
    operation_ids: &[RoomOperationId],
    send_instants: &[Instant],
    next_index: &mut [usize],
    latencies: &mut [Vec<Duration>],
) {
    let available = operation_ids.len();
    for member_index in 0..members.len() {
        while next_index[member_index] < available {
            let operation_id = operation_ids[next_index[member_index]];
            let seen = members[member_index]
                .app
                .store()
                .room_scoped_durable_operation(scope_id, operation_id)
                .expect("member store lookup")
                .is_some();
            if !seen {
                break;
            }
            latencies[member_index].push(
                Instant::now().saturating_duration_since(send_instants[next_index[member_index]]),
            );
            next_index[member_index] += 1;
        }
    }
}

/// ADR 0055 plan slice B1a: for each total Space size in
/// [`env_member_counts`] (owner included), builds membership in-process
/// (owner invites and admits every other member by import, exactly like
/// [`b1_admission_and_read_cost_by_channel_depth`]'s own setup), creates an
/// open channel, whose grant to everyone gives every member access and whose
/// first epoch is sealed to every member (ADR 0055 plan slice S34d), starts one
/// full [`ScopedRoomSessionRuntime`] per account over a shared
/// [`MemoryNetwork`], waits for every member to become reachable from the
/// owner over the live scoped-room session graph -- not necessarily by a
/// direct session with the owner, see [`settle_session_topology`]'s own doc
/// for why -- then has the owner send [`env_usize`]`("HUB_B1_MESSAGES",
/// 200)` messages at a steady one-per-100ms real-time pace and measures, for
/// each message, the time until every other member's store durably holds
/// it, split both by delivery window and by each member's own hop distance
/// from the owner at settle. See this module's own top doc for the env
/// vars.
#[ignore = "ADR 0055 plan slice B1a baseline measurement: run alone via --exact, \
            see this crate's scoped_room::b1_measurement_tests module doc"]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn b1_delivery_latency_by_member_count() {
    init_test_logging();
    let member_counts = env_member_counts();
    let message_count = env_usize("HUB_B1_MESSAGES", 200);
    const MESSAGE_INTERVAL: Duration = Duration::from_millis(100);
    const WINDOW: usize = 100;

    let mut run_json_items: Vec<String> = Vec::with_capacity(member_counts.len());

    for total_members in member_counts {
        assert!(
            total_members >= 2,
            "HUB_B1_MEMBERS entries must be at least 2 (the owner plus at least one other \
             member): got {total_members}"
        );
        let other_count = total_members - 1;

        let owner = RuntimeAccount::create(&format!("b1d-owner-{total_members}")).await;
        let owner_account = owner.account_id();
        let mut members = Vec::with_capacity(other_count);
        for index in 0..other_count {
            members
                .push(RuntimeAccount::create(&format!("b1d-member-{total_members}-{index}")).await);
        }

        let space = owner
            .app
            .scoped_rooms()
            .create_space(&owner.device, "B1 Space", test_now_ms())
            .expect("create space");
        let room_id = space.room_id;

        // Every member learns every other member's authority up front. The
        // handshake exchanges only each peer's own authority, so without
        // this a member could not admit another member's acceptance (it
        // would stay pending on an unknown author), the next invite that
        // depends on it would stay pending too, and members would never see
        // one another -- the gap ADR 0055 decision 25's authority relay
        // closes. This baseline measures today's full-mesh sessions, so it
        // gives the runtimes what that relay will provide.
        for (index, member) in members.iter().enumerate() {
            for (other_index, other) in members.iter().enumerate() {
                if index != other_index {
                    member.app.scoped_rooms().register_account_authority(
                        other
                            .app
                            .scoped_rooms()
                            .local_account_authority(room_id)
                            .expect("member local authority"),
                    );
                }
            }
        }

        for member in &members {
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
                .invite(&owner.device, room_id, member.account_id(), test_now_ms())
                .expect("invite member");
            let space_ops = authoring::fetch_scope_operations(
                owner.app.store(),
                authoring::space_scope(room_id),
            )
            .expect("read owner's space scope operations");
            let report = member
                .app
                .scoped_rooms()
                .import_operations(room_id, space_ops, Vec::new())
                .expect("member imports space ops");
            assert!(
                report.rejected.is_empty(),
                "space import rejected: {report:?}"
            );
            let request = member
                .app
                .scoped_rooms()
                .request_join(&member.device, &ticket, test_now_ms())
                .expect("build join request");
            let accept_op = member
                .app
                .scoped_rooms()
                .accept_join(&member.device, &ticket, request, test_now_ms())
                .expect("member accepts invite");
            let report = owner
                .app
                .scoped_rooms()
                .import_operations(room_id, vec![accept_op.clone()], Vec::new())
                .expect("owner imports acceptance");
            assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
        }

        // A real joiner redeems its invite over a session with the issuer
        // (exempt from decision 24's inbound cap) and syncs the Space there,
        // and later members reach it through sync. Start the runtimes from
        // that steady state: every member holds the whole Space scope, so no
        // member begins knowing only the owner, whose inbound sessions fill
        // first. Otherwise the first member joins knowing the owner alone,
        // every other member is unknown to it and refused, and once the
        // owner is full it never meets anyone.
        let all_space_ops =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .expect("read owner's space scope operations");
        for member in &members {
            let report = member
                .app
                .scoped_rooms()
                .import_operations(room_id, all_space_ops.clone(), Vec::new())
                .expect("member imports the whole space scope");
            assert!(
                report.rejected.is_empty(),
                "space import rejected: {report:?}"
            );
        }

        let channel_id = owner
            .app
            .scoped_rooms()
            .create_channel(&owner.device, room_id, "general", test_now_ms())
            .expect("create channel");
        owner
            .app
            .scoped_rooms()
            .ensure_writer_lane(&owner.device, room_id, channel_id, test_now_ms())
            .expect("open owner's writer lane");
        let owner_membership = {
            let state = authoring::fetch_state(
                &owner.app,
                room_id,
                &[
                    authoring::space_scope(room_id),
                    authoring::channel_scope(room_id, channel_id),
                ],
            )
            .expect("fold Space and channel state");
            state
                .channel_lane_basis(channel_id, owner_account)
                .expect("owner holds access to its own channel")
        };
        let sender_scope_id = derive_room_scope_id(&authoring::writer_scope(
            room_id,
            channel_id,
            owner_account,
            owner_membership,
        ))
        .expect("derive owner's writer scope id");

        let network = MemoryNetwork::new();
        let mut runtimes = Vec::with_capacity(total_members);
        runtimes.push(ScopedRoomSessionRuntime::spawn(
            Arc::clone(&owner.app),
            owner.identity,
            Arc::clone(&owner.device),
            network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
            network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                as Arc<dyn ScopedListener>,
        ));
        for member in &members {
            runtimes.push(ScopedRoomSessionRuntime::spawn(
                Arc::clone(&member.app),
                member.identity,
                Arc::clone(&member.device),
                network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
                network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                    as Arc<dyn ScopedListener>,
            ));
        }

        let accounts: Vec<AccountId> = std::iter::once(owner_account)
            .chain(members.iter().map(RuntimeAccount::account_id))
            .collect();

        let settle_start = Instant::now();
        let settle_topology =
            settle_session_topology(&runtimes, &accounts, owner_account, room_id).await;
        settle().await;
        let settle_elapsed = settle_start.elapsed();

        metrics::reset();

        // `next_index`/`latencies` are advanced by `sweep_delivery`, called
        // repeatedly both *during* sending (every `DELIVERY_SWEEP_INTERVAL`
        // inside each inter-message gap, so a fast delivery is timestamped
        // close to when it actually happened) and, below, in a patient
        // catch-up loop for any stragglers still in flight once sending
        // finishes -- see `sweep_delivery`'s own doc for why interleaving
        // matters.
        const DELIVERY_SWEEP_INTERVAL: Duration = Duration::from_millis(10);
        let mut next_index = vec![0_usize; members.len()];
        let mut latencies: Vec<Vec<Duration>> = members
            .iter()
            .map(|_| Vec::with_capacity(message_count))
            .collect();
        let mut operation_ids = Vec::with_capacity(message_count);
        let mut send_instants = Vec::with_capacity(message_count);
        for index in 0..message_count {
            let sent = owner
                .app
                .scoped_rooms()
                .send_text(
                    &owner.device,
                    room_id,
                    channel_id,
                    &format!("b1d-{index}"),
                    test_now_ms(),
                )
                .unwrap_or_else(|error| panic!("owner failed to send message #{index}: {error:?}"));
            operation_ids.push(sent.operation_id);
            send_instants.push(Instant::now());
            sweep_delivery(
                &members,
                sender_scope_id,
                &operation_ids,
                &send_instants,
                &mut next_index,
                &mut latencies,
            );
            if index + 1 < message_count {
                let mut remaining = MESSAGE_INTERVAL;
                while remaining > Duration::ZERO {
                    let chunk = remaining.min(DELIVERY_SWEEP_INTERVAL);
                    tokio::time::sleep(chunk).await;
                    remaining -= chunk;
                    sweep_delivery(
                        &members,
                        sender_scope_id,
                        &operation_ids,
                        &send_instants,
                        &mut next_index,
                        &mut latencies,
                    );
                }
            }
        }

        // Catch-up: any message still not durable everywhere once sending
        // finished (the slow tail this test cares most about, once the
        // channel gets deep) is waited out here, with a clear panic naming
        // exactly which member and message never arrived.
        let catch_up_deadline = Instant::now()
            + Duration::from_millis(message_count as u64 * 100)
            + Duration::from_secs(60);
        loop {
            sweep_delivery(
                &members,
                sender_scope_id,
                &operation_ids,
                &send_instants,
                &mut next_index,
                &mut latencies,
            );
            if next_index.iter().all(|&index| index >= message_count) {
                break;
            }
            if Instant::now() >= catch_up_deadline {
                let stuck: Vec<String> = members
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| next_index[*index] < message_count)
                    .map(|(index, member)| {
                        format!(
                            "member[{index}] ({:?}) stuck at message {}/{message_count}",
                            member.account_id(),
                            next_index[index]
                        )
                    })
                    .collect();
                panic!(
                    "delivery did not complete within the bound: {}",
                    stuck.join("; ")
                );
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let phases = metrics::snapshot();

        let post_topology =
            poll_session_topology(&runtimes, &accounts, owner_account, room_id).await;

        // `by_window` (every member together, keyed by where in the send
        // sequence a message fell) is the same aggregation this report has
        // always had; `by_hop` sits next to it, keyed instead by the
        // member's own hop distance from the owner measured at settle (a
        // member's hop distance is fixed for the run: the graph only grows
        // more connected as more sessions come up, never loses the shortest
        // path this measured), so the two are filled in one pass over
        // `latencies` rather than two.
        let mut by_window: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
        let mut by_hop: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
        for (member_index, member_latencies) in latencies.iter().enumerate() {
            let hop = settle_topology.member_hops[member_index];
            for (message_index, duration) in member_latencies.iter().enumerate() {
                let latency_ms = duration.as_secs_f64() * 1000.0;
                by_window
                    .entry(message_index / WINDOW)
                    .or_default()
                    .push(latency_ms);
                if let Some(hop) = hop {
                    by_hop.entry(hop).or_default().push(latency_ms);
                }
            }
        }
        let mut window_json_items = Vec::with_capacity(by_window.len());
        for (window, mut values) in by_window {
            values.sort_by(|a, b| a.partial_cmp(b).expect("finite latency"));
            let p50 = percentile_ms(&values, 0.50);
            let p95 = percentile_ms(&values, 0.95);
            let max = values.last().copied().unwrap_or(0.0);
            println!(
                "B1d members={total_members} window_start={} samples={} p50_ms={p50:.3} \
                 p95_ms={p95:.3} max_ms={max:.3}",
                window * WINDOW,
                values.len(),
            );
            window_json_items.push(format!(
                "{{\"window_start_message\":{},\"samples\":{},\"p50_ms\":{p50:.4},\
                 \"p95_ms\":{p95:.4},\"max_ms\":{max:.4}}}",
                window * WINDOW,
                values.len(),
            ));
        }
        let mut hop_json_items = Vec::with_capacity(by_hop.len());
        for (hop, mut values) in by_hop {
            values.sort_by(|a, b| a.partial_cmp(b).expect("finite latency"));
            let p50 = percentile_ms(&values, 0.50);
            let p95 = percentile_ms(&values, 0.95);
            let max = values.last().copied().unwrap_or(0.0);
            println!(
                "B1d members={total_members} hop={hop} samples={} p50_ms={p50:.3} \
                 p95_ms={p95:.3} max_ms={max:.3}",
                values.len(),
            );
            hop_json_items.push(format!(
                "{{\"hop\":{hop},\"samples\":{},\"p50_ms\":{p50:.4},\
                 \"p95_ms\":{p95:.4},\"max_ms\":{max:.4}}}",
                values.len(),
            ));
        }

        let (settle_min, settle_max, settle_mean) = settle_topology.member_live_sessions_stats();
        println!(
            "B1d members={total_members} settle_ms={:.1} settle_owner_live_sessions={} \
             settle_member_live_sessions(min={settle_min},max={settle_max},mean={settle_mean:.2}) \
             settle_max_hop_distance={:?}",
            settle_elapsed.as_secs_f64() * 1000.0,
            settle_topology.owner_live_sessions,
            settle_topology.max_hop_distance(),
        );
        let (post_min, post_max, post_mean) = post_topology.member_live_sessions_stats();
        println!(
            "B1d members={total_members} post_delivery_owner_live_sessions={} \
             post_delivery_member_live_sessions(min={post_min},max={post_max},mean={post_mean:.2}) \
             post_delivery_max_hop_distance={:?}",
            post_topology.owner_live_sessions,
            post_topology.max_hop_distance(),
        );

        run_json_items.push(format!(
            "{{\"member_count\":{total_members},\"messages\":{message_count},\
             \"message_interval_ms\":{},\"settle_ms\":{:.1},\
             \"session_topology_at_settle\":{},\
             \"session_topology_after_delivery\":{},\
             \"windows\":[{}],\"by_hop\":[{}],\"phases\":{}}}",
            MESSAGE_INTERVAL.as_millis(),
            settle_elapsed.as_secs_f64() * 1000.0,
            settle_topology.to_json(),
            post_topology.to_json(),
            window_json_items.join(","),
            hop_json_items.join(","),
            phases_json(&phases),
        ));

        for runtime in runtimes {
            let _ = runtime.shutdown().await;
        }
    }

    let report_json = format!(
        "{{\"test\":\"b1_delivery_latency_by_member_count\",\"messages\":{message_count},\
         \"message_interval_ms\":{},\"runs\":[{}]}}",
        MESSAGE_INTERVAL.as_millis(),
        run_json_items.join(",")
    );
    write_report("b1_delivery_latency_by_member_count", &report_json);
}

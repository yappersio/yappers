//! Plan gate G2, scale and durability (`docs/mvp-plan.md`): real session
//! runtimes of a 500-member Space, 100 of its members online, over
//! `hub_net::scoped_link::MemoryNetwork` with the gate's normal network
//! profile, measured against the gate's thresholds.
//!
//! Four tests share one scenario engine ([`run_scenario`]):
//!
//! - [`g2_steady_state`]: every online member sends in turn, 10 messages a
//!   second in total, for `HUB_G2_DURATION_S` seconds (default 300; the
//!   gate's run is 3600), one online member reading slowly throughout.
//! - [`g2_burst`]: the same Space at 50 messages a second for 60 seconds.
//! - [`g2_churn_partition_restart`]: a steady minute; 20 members leave for
//!   a minute and return; a third of the online members are cut off from
//!   the rest for five minutes; 5 members restart. Each event's catch-up is
//!   timed.
//! - [`g2_smoke`]: 50 members, 10 online, every event above scaled down, on
//!   a paused clock. It runs in the ordinary suite and asserts the
//!   invariants, never a timing.
//!
//! The first three are `#[ignore]` and must each run alone, one process per
//! test, in release mode, for the reason `b1_measurement_tests` gives: the
//! phase timers and the writer-queue watch of [`super::metrics`], and the
//! process's own CPU time and memory, are process-wide.
//! `scripts/g2/run-g2.ps1` runs them so and judges their reports:
//!
//! ```text
//! cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::g2_scale_tests::g2_steady_state
//! cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::g2_scale_tests::g2_burst
//! cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::g2_scale_tests::g2_churn_partition_restart
//! ```
//!
//! # A run
//!
//! [`prepare_space`] builds the Space in-process, as `b1_measurement_tests`
//! does: every member a real account with its own signed acceptance, the
//! offline ones gone once they joined, every online member holding the
//! whole Space and a writer lane in every channel. Then every online member
//! starts a [`ScopedRoomSessionRuntime`] over one network, the session graph
//! forms, the owner defines a role, one warm-up message per lane reaches
//! everyone, and the measured window opens: a forged copy of a warm-up is
//! handed to every member's admission, a sender task sends at the rate,
//! round robin over lanes, and the scenario's phases run while it does.
//! The owner assigns the role mid-run -- inside the partition when there is
//! one, to a member cut off by it -- so authority moves under load too.
//! Sending stops, every online member must hold every message and both
//! governance operations within the quiesce bound, and then every member's
//! view is read and compared.
//!
//! # The gate, item by item
//!
//! - Members and peers: `HUB_G2_MEMBERS` signed members, `HUB_G2_ONLINE` of
//!   them production session runtimes with the production fan-out.
//! - Load: `HUB_G2_RATE` messages a second, every online member sending in
//!   turn, so 10 a second from 100 members is one each per 10 seconds.
//! - Network: `HUB_G2_DELAY_MS` one-way delay (50, a 100 ms round trip),
//!   `HUB_G2_JITTER_MS` more at most, `HUB_G2_LOSS` of frames lost (1%),
//!   and a QUIC-sized stream window. A lost frame is retransmitted by
//!   default, arriving `HUB_G2_RETRANSMIT_MS` late with head-of-line
//!   blocking, which is what QUIC does with a lost packet;
//!   `HUB_G2_LOSS_MODE=drop` drops it outright instead, which no QUIC stream
//!   does.
//! - Latency: from `send_text` returning to a receiver's admission of the
//!   message (its commit stamp, as its live-admission broadcast announces
//!   it, [`ArrivalLog`]; the broadcast's read when the stamp is gone, the
//!   report's `unstamped_fallbacks`), for messages
//!   sent while nothing but steady traffic runs, at every online member but
//!   the sender and the slow receiver: p50, p95, p99 and max. The slow
//!   receiver's own, and every other phase's, are reported beside it.
//! - Loss and duplicates after quiescence: every member's own message list
//!   ([`super::ScopedRoomUseCases::messages`], paged to the end) must show
//!   every sent message once, with its own text, and nothing else; its
//!   live-admission broadcast must never admit one twice.
//! - Same authority and view: every member's channels, members with their
//!   roles, and roles, device-local fields aside, must equal the owner's.
//! - A rejected operation never shows: the forged copy must be refused by
//!   every admission, held by no store and shown in no list at the end.
//! - Catch-up: from the churned members' return, the partition's heal and
//!   the restart, until every online member holds everything sent before
//!   it, checked every [`HOLD_CHECK_EVERY`] by an existence read that
//!   yields between members; with the wire bytes and links dialed
//!   meanwhile, and the returning members' sessions.
//! - Resources: process CPU time and working set (Windows) or resident set
//!   (Linux) from the OS, in-process; every device's uplink and downlink by
//!   frame kind through the network's write tap; the writer queues' largest
//!   backlog and longest stretch over their soft budget, the pending
//!   buffers and the gossip state, sampled every `HUB_G2_SAMPLE_S` seconds,
//!   with a growth ratio of their last quarter over their second. Each
//!   sample also carries the process's CPU seconds, every phase timer's
//!   total (`admit_batch` and the admission commit's among them), the
//!   expired live frames, the gossip leaves, the drivers' deferred grafts
//!   sent and dropped and their leaf entries, and the runtime's alive
//!   tasks, global queue depth and busy worker seconds.
//! - Admissions by path ([`ADMISSION_PATHS`]): what every member's
//!   live-admission broadcast announced, pushed, released, pulled or
//!   authored, and the pulls' duplicates, what they brought minus the
//!   distinct operations they admitted.
//! - Repair (SYNC-ROBUST SR-A1, [`RepairTally`]): the pending buffers' peak
//!   and drops, the duplicate admission ratio (hand-offs to admission over
//!   distinct operations), the repairs opened, their requests and the
//!   re-requests after a timeout, the live operations dropped for lying far
//!   past their chain's tip, the repair operations and topic pulls in
//!   flight at their most, and what `WantOps` answers and pulls brought.
//!
//! # What it does not measure
//!
//! Relay egress: `MemoryNetwork` has no relay; every link is direct, so the
//! report says `null`. Real QUIC congestion control and packet pacing: the
//! network models delay, jitter, loss, the stream window and one slow
//! reader, not a bandwidth-limited path. CPU and memory are the whole
//! process, the harness's bookkeeping and every device together; per-node
//! figures divide by the online count. On any platform but Windows and
//! Linux the process figures are `null`.
//!
//! # Workers
//!
//! The measured tests build their runtime by hand with
//! `HUB_G2_WORKER_THREADS` workers (default [`DEFAULT_WORKER_THREADS`]) and
//! record the count in the report's `config`. Every online member shares
//! those workers, so too few of them measure the host's scheduling rather
//! than the protocol: the gate runs with 24 on its 32-core host
//! (`scripts/g2/run-g2.ps1`), and an 8-worker run is an optional stress
//! figure.
//!
//! # Knobs
//!
//! All `HUB_G2_*`, read once, each test's defaults in its own doc:
//! `MEMBERS`, `ONLINE`, `CHANNELS`, `RATE`, `DURATION_S`, `DELAY_MS`,
//! `JITTER_MS`, `LOSS`, `LOSS_MODE` (`retransmit` or `drop`),
//! `RETRANSMIT_MS` (default twice the delay plus 25), `SEED`,
//! `SLOW_READER_BPS` (`0` runs none), `WARM_S`, `CHURN_PEERS`,
//! `CHURN_DOWN_S`, `PARTITION_SHARE`, `PARTITION_S`, `RESTART_PEERS`,
//! `RESTART_DOWN_S`, `SETTLE_S`, `CATCH_UP_S`, `QUIESCE_S`, `SAMPLE_S`,
//! `WORKER_THREADS`, and `REPORT_DIR`, where `<test name>.json` goes
//! (default `target/g2/manual`). `RUST_LOG` installs a `tracing`
//! subscriber.
//!
//! # Voice
//!
//! The gate's voice part -- 100 listeners and 20 speakers for an hour -- is
//! a later slice. Its hook: `hub_net::voice_link::MemoryVoiceNetwork` runs
//! its streams over a `MemoryNetwork` of its own, so a `g2_voice` test
//! belongs here, handing it [`LinkProfile::network`]'s network instead,
//! preparing its Space with [`prepare_space`] and filling this report's
//! `voice` field, `null` until then.
//!
//! The setup and wire-accounting helpers are trimmed copies of
//! `b1_measurement_tests`'s own, per this crate's convention of copying
//! rather than widening a sibling test module's visibility. This crate has
//! no JSON serializer, so the report is written by hand ([`Json`]); every
//! string in it is an identifier this module controls.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError, RwLock, Weak,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::encode_canonical_body,
    frame::{FRAME_HEADER_LEN, FrameHeader},
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::derive_room_scope_id,
    room_scoped_control::RoomChannelAccessMode,
    room_scoped_operation::{SignedRoomScopedOperation, derive_room_scoped_operation_id},
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind,
        derive_room_scoped_gossip_topic,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener,
    scoped_link::{MemoryLinkLoss, MemoryLossEffect, MemoryStreamWrite, MemoryWriteTap},
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{LocalIdentity, RoomScopedAdmissionObject, RoomScopedIndexTable, content_key};
use tokio::{
    sync::{Semaphore, broadcast},
    task::JoinHandle,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    MAX_SCOPED_MESSAGE_PAGE_MESSAGES, ScopedChannelSummary, ScopedInviteTicket,
    ScopedMessageContent, ScopedMessagePageRequest, ScopedRoleSummary, ScopedRoomSessionRuntime,
    ScopedSpaceMember, authoring, gossip::GossipStateSize, governance, metrics,
    registry::ScopedAdmissionPath,
};

// ---------------------------------------------------------------------
// The gate's thresholds and the harness's fixed choices.
// ---------------------------------------------------------------------

/// The gate's bound on p95 latency at healthy connected receivers.
const P95_LIMIT_MS: f64 = 2_000.0;

/// The gate's bound on one catch-up.
const CATCH_UP_LIMIT: Duration = Duration::from_secs(300);

/// The most a sampled queue's last quarter may exceed its second quarter by
/// and still count as bounded.
const GROWTH_LIMIT: f64 = 2.0;

/// How often the session-graph wait checks every member's sessions.
const CHECK_EVERY: Duration = Duration::from_millis(200);

/// How often [`Harness::wait_until_held`] checks what every member holds:
/// catch-ups and quiescence are timed to this.
const HOLD_CHECK_EVERY: Duration = Duration::from_secs(1);

/// The measured tests' runtime workers unless `HUB_G2_WORKER_THREADS` says
/// otherwise; `scripts/g2/run-g2.ps1` runs the gate with 24.
const DEFAULT_WORKER_THREADS: usize = 8;

/// What a member's live-admission broadcast announced, by
/// [`ScopedAdmissionPath`] ([`admission_path_index`]).
const ADMISSION_PATHS: [&str; 4] = ["broadcast", "pushed", "released", "pulled"];

/// About a QUIC stream's receive window (`noq`'s default, about 1.19 MiB;
/// see `MemoryNetwork::with_stream_window`).
const QUIC_STREAM_WINDOW_BYTES: usize = 1_250_000;

/// What [`g2_steady_state`]'s slow receiver reads a second by default.
const DEFAULT_SLOW_READER_BPS: u64 = 32_768;

/// USER_HZ, what `/proc/self/stat` counts CPU time in on Linux.
#[cfg(target_os = "linux")]
const LINUX_CLOCK_TICKS_PER_SECOND: f64 = 100.0;

/// Which part of a run a message was sent in, by [`PHASE_NAMES`] index.
const PHASE_STEADY: u8 = 0;
const PHASE_CHURN: u8 = 1;
const PHASE_PARTITION: u8 = 2;
const PHASE_RESTART: u8 = 3;
const PHASE_WARM_UP: u8 = 4;
const PHASE_NAMES: [&str; 5] = ["steady", "churn", "partition", "restart", "warm_up"];

// ---------------------------------------------------------------------
// The tests.
// ---------------------------------------------------------------------

/// Plan gate G2's steady state: `HUB_G2_MEMBERS` (500) members,
/// `HUB_G2_ONLINE` (100) online, `HUB_G2_RATE` (10) messages a second for
/// `HUB_G2_DURATION_S` (300) seconds, 50 ms one way and 1% loss, one member
/// reading at `HUB_G2_SLOW_READER_BPS` (32768) bytes a second.
#[ignore = "plan gate G2 measurement: run alone via --exact, \
            see this crate's scoped_room::g2_scale_tests module doc"]
#[test]
fn g2_steady_state() {
    let length = env_secs("HUB_G2_DURATION_S", 300);
    let phases = vec![PhaseKind::Steady(length)];
    let scenario = Scenario::measured("g2_steady_state", 10, DEFAULT_SLOW_READER_BPS, phases);
    run_measured(&scenario).assert_invariants();
}

/// Plan gate G2's burst: [`g2_steady_state`]'s Space at `HUB_G2_RATE` (50)
/// messages a second for `HUB_G2_DURATION_S` (60) seconds, no slow reader.
#[ignore = "plan gate G2 measurement: run alone via --exact, \
            see this crate's scoped_room::g2_scale_tests module doc"]
#[test]
fn g2_burst() {
    let length = env_secs("HUB_G2_DURATION_S", 60);
    let phases = vec![PhaseKind::Steady(length)];
    let scenario = Scenario::measured("g2_burst", 50, 0, phases);
    run_measured(&scenario).assert_invariants();
}

/// Plan gate G2's churn, partition and restart, at `HUB_G2_RATE` (10)
/// messages a second throughout: `HUB_G2_WARM_S` (60) steady seconds;
/// `HUB_G2_CHURN_PEERS` (20) members leave for `HUB_G2_CHURN_DOWN_S` (60)
/// seconds; one `HUB_G2_PARTITION_SHARE`th (a third) of the online members
/// are cut off for `HUB_G2_PARTITION_S` (300) seconds; `HUB_G2_RESTART_PEERS`
/// (5) members restart, down `HUB_G2_RESTART_DOWN_S` (10) seconds.
#[ignore = "plan gate G2 measurement: run alone via --exact, \
            see this crate's scoped_room::g2_scale_tests module doc"]
#[test]
fn g2_churn_partition_restart() {
    let phases = vec![
        PhaseKind::Steady(env_secs("HUB_G2_WARM_S", 60)),
        PhaseKind::Churn {
            peers: env_usize("HUB_G2_CHURN_PEERS", 20),
            down: env_secs("HUB_G2_CHURN_DOWN_S", 60),
        },
        PhaseKind::Partition {
            share: env_usize("HUB_G2_PARTITION_SHARE", 3).max(1),
            length: env_secs("HUB_G2_PARTITION_S", 300),
        },
        PhaseKind::Restart {
            peers: env_usize("HUB_G2_RESTART_PEERS", 5),
            down: env_secs("HUB_G2_RESTART_DOWN_S", 10),
        },
    ];
    let scenario = Scenario::measured("g2_churn_partition_restart", 10, 0, phases);
    run_measured(&scenario).assert_invariants();
}

/// Runs a measured `scenario` on a multi-threaded runtime of its own, as
/// `#[tokio::test]` would, with `HUB_G2_WORKER_THREADS`
/// ([`DEFAULT_WORKER_THREADS`]) workers.
fn run_measured(scenario: &Scenario) -> Outcome {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(env_usize("HUB_G2_WORKER_THREADS", DEFAULT_WORKER_THREADS).max(1))
        .enable_all()
        .build()
        .expect("build the measured runtime")
        .block_on(run_scenario(scenario))
}

/// Plan gate G2's small deterministic version: 50 members, 10 online, 2
/// messages a second over the gate's network profile, one member reading
/// slowly, through a steady stretch, the churn of 2 members, the partition
/// of a third, and the restart of 1, on a paused clock. Asserts no loss, no
/// duplicate, equal views and a refused forgery; no timing.
#[tokio::test(start_paused = true)]
async fn g2_smoke() {
    let scenario = Scenario {
        name: "g2_smoke",
        members: 50,
        online: 10,
        channels: 1,
        rate: 2,
        phases: vec![
            PhaseKind::Steady(Duration::from_secs(10)),
            PhaseKind::Churn {
                peers: 2,
                down: Duration::from_secs(10),
            },
            PhaseKind::Partition {
                share: 3,
                length: Duration::from_secs(40),
            },
            PhaseKind::Restart {
                peers: 1,
                down: Duration::from_secs(5),
            },
        ],
        profile: LinkProfile {
            delay: Duration::from_millis(50),
            jitter: Duration::from_millis(10),
            loss: 0.01,
            loss_effect: MemoryLossEffect::Retransmit(Duration::from_millis(125)),
            seed: 1,
            window_bytes: QUIC_STREAM_WINDOW_BYTES,
        },
        slow_reader_bps: 262_144,
        bounds: Bounds {
            settle: Duration::from_secs(120),
            catch_up: Duration::from_secs(300),
            quiesce: Duration::from_secs(300),
        },
        measure_process: false,
        sample_every: Duration::from_secs(10),
    };
    let outcome = run_scenario(&scenario).await;
    outcome.assert_invariants();
    assert!(
        outcome
            .catch_ups
            .iter()
            .all(|catch_up| catch_up.missing == 0),
        "every catch-up completed"
    );
}

/// SYNC-ROBUST SR-A1's small deterministic check: 20 members, 8 online, a
/// burst of 25 messages a second over the gate's network profile, then a
/// quarter of the online members cut off from the rest for 40 seconds while
/// both sides keep sending, on a paused clock. Asserts that the partitioned
/// group heals -- its catch-up completes -- with no loss, no duplicate,
/// equal views and a refused forgery; no timing.
#[tokio::test(start_paused = true)]
async fn g2_partitioned_group_heals_after_a_burst() {
    let scenario = Scenario {
        name: "g2_partitioned_group_heals_after_a_burst",
        members: 20,
        online: 8,
        channels: 1,
        rate: 25,
        phases: vec![
            PhaseKind::Steady(Duration::from_secs(10)),
            PhaseKind::Partition {
                share: 4,
                length: Duration::from_secs(40),
            },
        ],
        profile: LinkProfile {
            delay: Duration::from_millis(50),
            jitter: Duration::from_millis(10),
            loss: 0.01,
            loss_effect: MemoryLossEffect::Retransmit(Duration::from_millis(125)),
            seed: 2,
            window_bytes: QUIC_STREAM_WINDOW_BYTES,
        },
        slow_reader_bps: 0,
        bounds: Bounds {
            settle: Duration::from_secs(120),
            catch_up: Duration::from_secs(300),
            quiesce: Duration::from_secs(300),
        },
        measure_process: false,
        sample_every: Duration::from_secs(10),
    };
    let outcome = run_scenario(&scenario).await;
    outcome.assert_invariants();
    assert!(
        outcome
            .catch_ups
            .iter()
            .all(|catch_up| catch_up.missing == 0),
        "the partitioned group healed"
    );
}

// ---------------------------------------------------------------------
// Env vars.
// ---------------------------------------------------------------------

fn env_text(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn env_usize(name: &str, default: usize) -> usize {
    env_text(name)
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn env_u64(name: &str, default: u64) -> u64 {
    env_text(name)
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn env_f64(name: &str, default: f64) -> f64 {
    env_text(name)
        .and_then(|value| value.parse().ok())
        .filter(|value: &f64| value.is_finite())
        .unwrap_or(default)
}

fn env_secs(name: &str, default: u64) -> Duration {
    Duration::from_secs(env_u64(name, default))
}

// ---------------------------------------------------------------------
// The scenario.
// ---------------------------------------------------------------------

/// One G2 run's shape.
#[derive(Clone, Debug)]
struct Scenario {
    /// The test's name, which names its report.
    name: &'static str,
    /// Space size, the owner included.
    members: usize,
    /// Members running a runtime, the owner included; every one sends.
    online: usize,
    channels: usize,
    /// Messages a second, every online member together.
    rate: usize,
    /// What happens, in order, while messages flow.
    phases: Vec<PhaseKind>,
    profile: LinkProfile,
    /// What the slow receiver, the last online member, reads a second;
    /// `0` runs none.
    slow_reader_bps: u64,
    bounds: Bounds,
    /// Whether the run resets and reads the process-wide phase timers and
    /// writer-queue watch ([`super::metrics`]) and the process's CPU and
    /// memory: only a run alone in its process may.
    measure_process: bool,
    /// How often the queues are sampled.
    sample_every: Duration,
}

impl Scenario {
    /// A measured run named `name`, every knob from the environment, with
    /// `rate`, `slow_reader_bps` and `phases` as its test's defaults.
    fn measured(
        name: &'static str,
        rate: usize,
        slow_reader_bps: u64,
        phases: Vec<PhaseKind>,
    ) -> Self {
        let members = env_usize("HUB_G2_MEMBERS", 500).max(2);
        Self {
            name,
            members,
            online: env_usize("HUB_G2_ONLINE", 100).clamp(2, members),
            channels: env_usize("HUB_G2_CHANNELS", 1).max(1),
            rate: env_usize("HUB_G2_RATE", rate),
            phases,
            profile: LinkProfile::from_env(),
            slow_reader_bps: env_u64("HUB_G2_SLOW_READER_BPS", slow_reader_bps),
            bounds: Bounds {
                settle: env_secs("HUB_G2_SETTLE_S", 300),
                catch_up: env_secs("HUB_G2_CATCH_UP_S", 600),
                quiesce: env_secs("HUB_G2_QUIESCE_S", 600),
            },
            measure_process: true,
            sample_every: env_secs("HUB_G2_SAMPLE_S", 10).max(Duration::from_secs(1)),
        }
    }

    /// The online member reading slowly, if any: the last.
    fn slow(&self) -> Option<usize> {
        (self.slow_reader_bps > 0).then_some(self.online - 1)
    }
}

/// One stretch of a run, while messages keep flowing.
#[derive(Clone, Copy, Debug)]
enum PhaseKind {
    /// Nothing but traffic, for this long.
    Steady(Duration),
    /// `peers` members' runtimes stop for `down` and start again.
    Churn { peers: usize, down: Duration },
    /// One `share`th of the online members, never the owner, is cut off
    /// from the rest for `length`.
    Partition { share: usize, length: Duration },
    /// `peers` members restart: their links drop at once, their runtimes
    /// stop for `down` and start again.
    Restart { peers: usize, down: Duration },
}

impl PhaseKind {
    /// The online members this phase takes, by index: never the owner nor
    /// the slow receiver, and no more than there are.
    fn members(&self, online: usize, slow: Option<usize>) -> Vec<usize> {
        match *self {
            Self::Steady(_) => Vec::new(),
            Self::Churn { peers, .. } => {
                pick(online, online.saturating_sub(peers + 1), peers, slow)
            }
            Self::Partition { share, .. } => pick(online, 1, online / share.max(1), slow),
            Self::Restart { peers, .. } => pick(online, online / 2, peers, slow),
        }
    }

    fn to_json(self) -> String {
        match self {
            Self::Steady(length) => Json::default()
                .text("kind", "steady")
                .num("length_s", length.as_secs_f64())
                .end(),
            Self::Churn { peers, down } => Json::default()
                .text("kind", "churn")
                .int("peers", peers)
                .num("down_s", down.as_secs_f64())
                .end(),
            Self::Partition { share, length } => Json::default()
                .text("kind", "partition")
                .int("share", share)
                .num("length_s", length.as_secs_f64())
                .end(),
            Self::Restart { peers, down } => Json::default()
                .text("kind", "restart")
                .int("peers", peers)
                .num("down_s", down.as_secs_f64())
                .end(),
        }
    }
}

/// `count` online members from index `first` on, skipping the owner and the
/// slow receiver.
fn pick(online: usize, first: usize, count: usize, slow: Option<usize>) -> Vec<usize> {
    (first.max(1)..online)
        .filter(|index| Some(*index) != slow)
        .take(count)
        .collect()
}

/// The network every link of a run crosses.
#[derive(Clone, Copy, Debug)]
struct LinkProfile {
    /// One-way delay.
    delay: Duration,
    /// The most extra delay one write draws.
    jitter: Duration,
    /// The chance one frame is lost.
    loss: f64,
    loss_effect: MemoryLossEffect,
    seed: u64,
    window_bytes: usize,
}

impl LinkProfile {
    fn from_env() -> Self {
        let delay_ms = env_u64("HUB_G2_DELAY_MS", 50);
        let retransmit_ms = env_u64("HUB_G2_RETRANSMIT_MS", 2 * delay_ms + 25);
        let loss_effect = match env_text("HUB_G2_LOSS_MODE").as_deref() {
            Some("drop") => MemoryLossEffect::Drop,
            _ => MemoryLossEffect::Retransmit(Duration::from_millis(retransmit_ms)),
        };
        Self {
            delay: Duration::from_millis(delay_ms),
            jitter: Duration::from_millis(env_u64("HUB_G2_JITTER_MS", 0)),
            loss: env_f64("HUB_G2_LOSS", 0.01).clamp(0.0, 1.0),
            loss_effect,
            seed: env_u64("HUB_G2_SEED", 1),
            window_bytes: QUIC_STREAM_WINDOW_BYTES,
        }
    }

    /// A network with this profile, whose writes `tap` sees.
    fn network(&self, tap: MemoryWriteTap) -> MemoryNetwork {
        let mut network = MemoryNetwork::with_stream_window(self.window_bytes)
            .with_write_tap(tap)
            .with_draw_seed(self.seed);
        if !self.delay.is_zero() {
            network = network.with_link_delay(self.delay);
        }
        if !self.jitter.is_zero() {
            network = network.with_link_jitter(self.jitter);
        }
        if self.loss > 0.0 {
            network = network.with_link_loss(MemoryLinkLoss {
                probability: self.loss,
                effect: self.loss_effect,
            });
        }
        network
    }

    fn to_json(self) -> String {
        let (mode, retransmit) = match self.loss_effect {
            MemoryLossEffect::Drop => ("drop", Duration::ZERO),
            MemoryLossEffect::Retransmit(penalty) => ("retransmit", penalty),
        };
        Json::default()
            .num("delay_ms", self.delay.as_secs_f64() * 1000.0)
            .num("jitter_ms", self.jitter.as_secs_f64() * 1000.0)
            .num("loss", self.loss)
            .text("loss_mode", mode)
            .num("retransmit_ms", retransmit.as_secs_f64() * 1000.0)
            .int("seed", self.seed)
            .int("window_bytes", self.window_bytes)
            .end()
    }
}

/// How long a run waits for what it waits on.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    /// On the session graph reaching every online member, and on the
    /// warm-up reaching everyone.
    settle: Duration,
    /// On each catch-up; [`CATCH_UP_LIMIT`] is the gate's own budget.
    catch_up: Duration,
    /// On delivery once sending stops.
    quiesce: Duration,
}

// ---------------------------------------------------------------------
// Setup: accounts and the Space, in-process (copied from b1).
// ---------------------------------------------------------------------

/// How many members join at once: every acceptance of one group names the
/// same last invite, so the Space's heads grow to one group's size, which
/// must stay within the causal parents an operation may name (32).
const JOIN_GROUP: usize = 30;

/// Operations one import hands admission at once, within its pending bound
/// (`registry::MAX_PENDING_IMPORT_OPERATIONS`, 256).
const IMPORT_CHUNK: usize = 200;

/// Wall-clock milliseconds: a runtime's inbound admission stamps real wall
/// time, so every operation here is authored against it, whatever clock the
/// test runs on.
fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. `_dir` is declared last so the app closes its store before the
/// directory goes.
struct TestAccount {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    _dir: tempfile::TempDir,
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
        // The load these tests drive exceeds one member's rate limit per
        // channel on purpose; the pacing rules have tests of their own.
        app.scoped_room_runtime.index_knobs().pace_freely();
        Self {
            app,
            identity,
            unlocked,
            _dir: dir,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// One online account: a [`TestAccount`] whose device key bundle was moved
/// out of its vault session by binding one throwaway `LocalOnly` endpoint,
/// the way a runtime takes it.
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
            _dir,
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
            _dir,
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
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
/// writer lane there.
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

/// `operation`'s own channel object, if it is a `MESSAGE`, by a raw store
/// read.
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
/// names as its predecessor or a causal parent: an import in chunks then
/// never leaves an operation pending on one a later chunk carries.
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

/// Whether `app`'s store durably holds `operation_id` in `scope_id`: a raw
/// point lookup.
fn holds(app: &Arc<HubApp>, scope_id: RoomScopeId, operation_id: RoomOperationId) -> bool {
    app.store()
        .room_scoped_durable_operation(scope_id, operation_id)
        .expect("store lookup")
        .is_some()
}

/// Whether `app`'s store holds the content `operation_id`: an existence
/// read of its content index row, which the admission's own commit writes,
/// so nothing is decoded.
fn holds_content(app: &Arc<HubApp>, operation_id: RoomOperationId) -> bool {
    app.store()
        .room_scoped_index_get(RoomScopedIndexTable::Content, &content_key(operation_id))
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

/// A joiner's own authority and its acceptance.
type Joined = (Arc<AcceptedRoomAccountAuthority>, SignedRoomScopedOperation);

/// One joiner's part of a group: the job that accepts its invite on the
/// blocking pool.
type JoinJob = Box<dyn FnOnce() -> Joined + Send>;

/// Brings `app` up to `space` and accepts `ticket` with `device`.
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
/// created only to join, whose store is gone once it has joined.
// Keep the offline test account inline rather than adding allocations to the scale fixture.
#[allow(clippy::large_enum_variant)]
enum Joiner {
    Online(usize),
    Offline(TestAccount),
}

/// The owner invites `member` into `room_id`.
fn invite(owner: &RuntimeAccount, room_id: RoomId, member: AccountId) -> ScopedInviteTicket {
    owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member, test_now_ms())
        .expect("invite member")
}

/// Joins every online account but the owner (`online[0]`), then `offline`
/// members that never run a runtime, to `room_id`, [`JOIN_GROUP`] at a
/// time. Returns every member's authority, the owner's first, and for each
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

/// One sender's writer lane in one channel.
struct Lane {
    /// The sender's index among the online accounts.
    sender: usize,
    channel_id: RoomChannelId,
    scope_id: RoomScopeId,
}

/// A Space ready to run: its online accounts, the owner first, and every
/// online account's lane in every channel, sender-major.
struct PreparedSpace {
    online: Vec<RuntimeAccount>,
    room_id: RoomId,
    lanes: Vec<Lane>,
}

/// Builds `label`'s Space in-process, as `b1_measurement_tests`'s own
/// `prepare_space` does, with every online account a sender: the owner
/// creates it, every member joins ([`join_members`]), the owner creates
/// `channels` open channels, every online member imports the whole Space
/// and every channel's authority scope, and every online member opens its
/// writer lane in every channel, which every online member imports too.
async fn prepare_space(
    label: &str,
    members: usize,
    online_count: usize,
    channels: usize,
) -> PreparedSpace {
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
        .create_space(&owner.device, "G2 Space", test_now_ms())
        .expect("create space")
        .room_id;
    let (authorities, registered) =
        join_members(&online, members - online_count, room_id, label).await;

    let channel_ids: Vec<RoomChannelId> = (0..channels)
        .map(|index| {
            let name = format!("g2-{index}");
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

    let mut lanes = Vec::with_capacity(online_count * channel_ids.len());
    let mut lane_operations = Vec::new();
    for (sender, account) in online.iter().enumerate() {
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

/// Installs a `tracing` subscriber when `RUST_LOG` is set.
fn init_test_logging() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_test_writer()
            .try_init();
    });
}

// ---------------------------------------------------------------------
// Wire accounting through the network's write tap (copied from b1, with
// what each device reads added).
// ---------------------------------------------------------------------

/// The kinds [`WireCount`] splits the frames each device writes into: the
/// gossip frames, the anti-entropy frames, the presence and typing frames,
/// the handshake stream's frames, and every other frame.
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

/// [`WIRE_KINDS`]' index of the handshake stream's frames.
const WIRE_HANDSHAKE: usize = 11;

/// [`WIRE_KINDS`]' index of every frame of no other kind.
const WIRE_OTHER: usize = 12;

/// The [`WIRE_KINDS`] index of a sync-stream frame whose canonical body
/// starts with `prefix`: its `WireVersion` (1) and its kind's tag, one byte
/// each ([`assert_wire_layout`]).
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
/// topic.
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

/// Where one stream direction's bytes stand in its frames.
#[derive(Default)]
struct FrameCursor {
    header: Vec<u8>,
    prefix: Vec<u8>,
    body_left: Option<usize>,
    frame_len: usize,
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

/// What every device wrote, by kind, and read, in bytes, while counting.
#[derive(Clone, Default)]
struct WireSnapshot {
    written: HashMap<IrohEndpointId, WireTallies>,
    read: HashMap<IrohEndpointId, u64>,
}

impl WireSnapshot {
    /// Every byte written.
    fn total(&self) -> u64 {
        self.written.values().map(tallies_bytes).sum()
    }

    /// The bytes `peers` wrote or read.
    fn of(&self, peers: &HashSet<IrohEndpointId>) -> u64 {
        let written: u64 = peers
            .iter()
            .filter_map(|peer| self.written.get(peer))
            .map(tallies_bytes)
            .sum();
        let read: u64 = peers.iter().filter_map(|peer| self.read.get(peer)).sum();
        written + read
    }
}

fn tallies_bytes(tallies: &WireTallies) -> u64 {
    tallies.iter().map(|tally| tally.bytes).sum()
}

/// One writer's part of a [`WireCount`].
#[derive(Default)]
struct WriterShard {
    /// Every stream direction this writer feeds, by link and stream.
    cursors: HashMap<(u64, u64), FrameCursor>,
    /// What it wrote while counting, by kind.
    written: WireTallies,
    /// The bytes its writes brought each reader while counting.
    read: HashMap<IrohEndpointId, u64>,
}

/// Counts the frames and bytes every device writes, by kind, and the bytes
/// it reads, through a [`MemoryNetwork`]'s write tap. The first stream of a
/// link carries the handshake; every later one a sync loop. A write the
/// network then loses still counts: its writer sent it. Every writer counts
/// into its own shard, so the tap never makes two writers wait on each
/// other; the shard map is locked for writing only at a writer's first
/// write.
#[derive(Clone, Default)]
struct WireCount {
    counting: Arc<AtomicBool>,
    shards: Arc<RwLock<HashMap<IrohEndpointId, Arc<Mutex<WriterShard>>>>>,
}

impl WireCount {
    fn tap(&self) -> MemoryWriteTap {
        let count = self.clone();
        Arc::new(move |write: MemoryStreamWrite<'_>| count.observe(write))
    }

    /// `writer`'s shard, made at its first write.
    fn shard(&self, writer: IrohEndpointId) -> Arc<Mutex<WriterShard>> {
        let shards = self.shards.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(shard) = shards.get(&writer) {
            return Arc::clone(shard);
        }
        drop(shards);
        let mut shards = self.shards.write().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(shards.entry(writer).or_default())
    }

    /// Every shard so far.
    fn shards(&self) -> Vec<(IrohEndpointId, Arc<Mutex<WriterShard>>)> {
        self.shards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(writer, shard)| (*writer, Arc::clone(shard)))
            .collect()
    }

    fn observe(&self, write: MemoryStreamWrite<'_>) {
        let shard = self.shard(write.writer);
        let mut guard = shard.lock().unwrap_or_else(PoisonError::into_inner);
        let shard = &mut *guard;
        let counting = self.counting.load(Ordering::Relaxed);
        if counting {
            *shard.read.entry(write.reader).or_default() += write.bytes.len() as u64;
        }
        let written = &mut shard.written;
        let cursor = shard.cursors.entry((write.link, write.stream)).or_default();
        cursor.feed(write.bytes, |prefix, frame_len| {
            if !counting {
                return;
            }
            let kind = if write.stream == 0 {
                WIRE_HANDSHAKE
            } else {
                wire_kind(prefix)
            };
            let tally = &mut written[kind];
            tally.frames += 1;
            tally.bytes += frame_len as u64;
        });
    }

    /// Starts counting afresh.
    fn start(&self) {
        self.counting.store(false, Ordering::Relaxed);
        for (_, shard) in self.shards() {
            let mut shard = shard.lock().unwrap_or_else(PoisonError::into_inner);
            shard.written = WireTallies::default();
            shard.read.clear();
        }
        self.counting.store(true, Ordering::Relaxed);
    }

    /// What was counted since [`Self::start`], counting on.
    fn snapshot(&self) -> WireSnapshot {
        let mut snapshot = WireSnapshot::default();
        for (writer, shard) in self.shards() {
            let shard = shard.lock().unwrap_or_else(PoisonError::into_inner);
            snapshot.written.insert(writer, shard.written);
            for (reader, bytes) in &shard.read {
                *snapshot.read.entry(*reader).or_default() += bytes;
            }
        }
        snapshot
    }

    /// Stops counting, returning what was counted since [`Self::start`].
    fn stop(&self) -> WireSnapshot {
        self.counting.store(false, Ordering::Relaxed);
        self.snapshot()
    }
}

// ---------------------------------------------------------------------
// What was sent, and when each member admitted it.
// ---------------------------------------------------------------------

/// One message a run sent.
#[derive(Clone, Copy, Debug)]
struct SentMessage {
    operation_id: RoomOperationId,
    /// Its lane's index.
    lane: usize,
    /// When its sender's `send_text` returned, in ms since the run began.
    at_ms: u32,
    /// Which part of the run it was sent in (`PHASE_*`).
    phase: u8,
}

/// Every message a run sent, in order: the one with index `i` says
/// [`message_text`]`(i)`.
struct Ledger {
    epoch: Instant,
    sent: Mutex<Vec<SentMessage>>,
    index_of: Mutex<HashMap<RoomOperationId, u32>>,
}

impl Ledger {
    fn new(epoch: Instant) -> Self {
        Self {
            epoch,
            sent: Mutex::new(Vec::new()),
            index_of: Mutex::new(HashMap::new()),
        }
    }

    /// Milliseconds since the run began.
    fn now_ms(&self) -> u32 {
        self.ms_at(Instant::now())
    }

    /// Milliseconds from the run's beginning to `at`.
    fn ms_at(&self, at: Instant) -> u32 {
        let elapsed = at.saturating_duration_since(self.epoch);
        u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX)
    }

    fn record(&self, index: u32, operation_id: RoomOperationId, lane: usize, phase: u8) {
        let at_ms = self.now_ms();
        {
            let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
            assert_eq!(sent.len(), index as usize, "messages are recorded in order");
            sent.push(SentMessage {
                operation_id,
                lane,
                at_ms,
                phase,
            });
        }
        self.index_of
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(operation_id, index);
    }

    /// Every message sent so far.
    fn sent(&self) -> Vec<SentMessage> {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn index(&self, operation_id: &RoomOperationId) -> Option<u32> {
        self.index_of
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(operation_id)
            .copied()
    }
}

/// What message `index` of a run says.
fn message_text(index: u32) -> String {
    format!("g2-{index}")
}

/// One message's arrival at a member: its index, the ms since the run
/// began, and whether that is its admission's commit stamp.
type Arrival = (u32, u32, bool);

/// When each `MESSAGE` a member admitted reached its store, as its
/// live-admission broadcast announced it, read by a task of its own: by
/// message index and ms since the run began, or by operation when the
/// arrival beat its sender's own record. The time is the member's own stamp
/// of the admission's commit (plan slice PB-A,
/// `ScopedRoomRuntime::admitted_at`), read as the broadcast announces it;
/// when the stamp is gone -- the member keeps only its latest ones -- it is
/// the moment the task read the broadcast, a scheduling delay later, and
/// the arrival says so.
struct ArrivalLog {
    arrivals: Arc<Mutex<Vec<Arrival>>>,
    early: Arc<Mutex<Vec<(RoomOperationId, u32, bool)>>>,
    /// Broadcast events the task fell too far behind to read.
    lagged: Arc<AtomicU64>,
    /// Every operation the broadcast announced, of any kind, by
    /// [`ADMISSION_PATHS`] index.
    by_path: Arc<[AtomicU64; ADMISSION_PATHS.len()]>,
    task: JoinHandle<()>,
}

/// `path`'s [`ADMISSION_PATHS`] index.
fn admission_path_index(path: ScopedAdmissionPath) -> usize {
    match path {
        ScopedAdmissionPath::Broadcast => 0,
        ScopedAdmissionPath::Pushed { .. } => 1,
        ScopedAdmissionPath::Released => 2,
        ScopedAdmissionPath::Pulled => 3,
    }
}

impl ArrivalLog {
    fn watch(app: &Arc<HubApp>, room_id: RoomId, ledger: Arc<Ledger>) -> Self {
        let mut admissions = app.scoped_room_runtime.subscribe_live(room_id);
        // Weak, so the task never keeps the member's store open past its
        // data directory.
        let stamps: Weak<HubApp> = Arc::downgrade(app);
        let arrivals: Arc<Mutex<Vec<Arrival>>> = Arc::default();
        let early: Arc<Mutex<Vec<(RoomOperationId, u32, bool)>>> = Arc::default();
        let lagged = Arc::new(AtomicU64::new(0));
        let by_path: Arc<[AtomicU64; ADMISSION_PATHS.len()]> = Arc::default();
        let task_arrivals = Arc::clone(&arrivals);
        let task_early = Arc::clone(&early);
        let task_lagged = Arc::clone(&lagged);
        let task_by_path = Arc::clone(&by_path);
        let task = tokio::spawn(async move {
            loop {
                match admissions.recv().await {
                    Ok(admission) => {
                        let read_ms = ledger.now_ms();
                        let app = stamps.upgrade();
                        for live in &admission.operations {
                            task_by_path[admission_path_index(live.path)]
                                .fetch_add(1, Ordering::Relaxed);
                        }
                        let messages = admission.operations.iter().filter(|live| {
                            live.operation.unsigned.id_body.operation_kind
                                == RoomOperationKind::MESSAGE
                        });
                        for live in messages {
                            let operation_id = live.operation.unsigned.operation_id;
                            let stamp = app
                                .as_ref()
                                .and_then(|app| app.scoped_room_runtime.admitted_at(operation_id));
                            let (at_ms, stamped) = match stamp {
                                Some(at) => (ledger.ms_at(at), true),
                                None => (read_ms, false),
                            };
                            match ledger.index(&operation_id) {
                                Some(index) => task_arrivals
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .push((index, at_ms, stamped)),
                                None => task_early
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .push((operation_id, at_ms, stamped)),
                            }
                        }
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
            early,
            lagged,
            by_path,
            task,
        }
    }

    /// Every arrival of a message of `ledger`.
    fn arrivals(&self, ledger: &Ledger) -> Vec<Arrival> {
        let mut arrivals = self
            .arrivals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let early = self.early.lock().unwrap_or_else(PoisonError::into_inner);
        arrivals.extend(early.iter().filter_map(|(operation_id, at_ms, stamped)| {
            Some((ledger.index(operation_id)?, *at_ms, *stamped))
        }));
        arrivals
    }

    fn lagged(&self) -> u64 {
        self.lagged.load(Ordering::Relaxed)
    }

    /// The operations announced so far, by [`ADMISSION_PATHS`] index.
    fn by_path(&self) -> [u64; ADMISSION_PATHS.len()] {
        std::array::from_fn(|index| self.by_path[index].load(Ordering::Relaxed))
    }
}

/// Every member's [`ArrivalLog::by_path`] together.
fn admissions_by_path(nodes: &[Node]) -> [u64; ADMISSION_PATHS.len()] {
    let mut total = [0; ADMISSION_PATHS.len()];
    for node in nodes {
        for (sum, count) in total.iter_mut().zip(node.log.by_path()) {
            *sum += count;
        }
    }
    total
}

impl Drop for ArrivalLog {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ---------------------------------------------------------------------
// The runtimes and the run.
// ---------------------------------------------------------------------

/// One online member: its runtime while it runs, its arrivals, which
/// outlive every restart, and its account, declared last so its data
/// directory goes last.
struct Node {
    runtime: Option<ScopedRoomSessionRuntime>,
    log: ArrivalLog,
    account: RuntimeAccount,
}

impl Node {
    fn endpoint_id(&self) -> IrohEndpointId {
        self.account.endpoint_id()
    }

    /// Starts this member's runtime over `network`, as its device would.
    fn start(&mut self, network: &MemoryNetwork) {
        assert!(
            self.runtime.is_none(),
            "a member runs one runtime at a time"
        );
        let account = &self.account;
        let endpoint_id = account.endpoint_id();
        self.runtime = Some(ScopedRoomSessionRuntime::spawn(
            Arc::clone(&account.app),
            account.identity,
            Arc::clone(&account.device),
            network.dialer(endpoint_id) as Arc<dyn ScopedDialer>,
            network.listen(endpoint_id, ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        ));
    }

    /// Stops this member's runtime, if it runs.
    async fn stop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown().await.expect("a runtime stops cleanly");
        }
    }

    /// How many peers this member holds a live session with in `room_id`.
    async fn sessions(&self, room_id: RoomId) -> usize {
        match &self.runtime {
            Some(runtime) => runtime.connected_peers(room_id).await.len(),
            None => 0,
        }
    }
}

/// The session graph once it reached every online member.
struct Topology {
    sessions_mean: f64,
    max_hop: usize,
}

/// Everything a run holds while it runs.
struct Harness {
    room_id: RoomId,
    lanes: Vec<Lane>,
    nodes: Vec<Node>,
    network: MemoryNetwork,
    wire: WireCount,
    ledger: Arc<Ledger>,
    /// The governance operations the owner authored while messages flowed,
    /// by scope: every member must hold each.
    governance: Vec<(RoomScopeId, RoomOperationId)>,
    bounds: Bounds,
    /// When the measured window opened.
    window_start: Instant,
}

impl Harness {
    fn endpoints(&self, indices: &[usize]) -> Vec<IrohEndpointId> {
        indices
            .iter()
            .map(|index| self.nodes[*index].endpoint_id())
            .collect()
    }

    /// Waits, checking every [`CHECK_EVERY`] until `bound` passes, until
    /// every online member's session graph, over every live session any
    /// member reports, reaches every other from the owner.
    async fn settle_graph(&self, bound: Duration) -> Topology {
        let deadline = Instant::now() + bound;
        let accounts: Vec<AccountId> = self
            .nodes
            .iter()
            .map(|node| node.account.account_id())
            .collect();
        loop {
            let mut sessions = 0;
            let mut adjacency: BTreeMap<AccountId, BTreeSet<AccountId>> = BTreeMap::new();
            for (node, account) in self.nodes.iter().zip(&accounts) {
                let peers = match &node.runtime {
                    Some(runtime) => runtime.connected_peers(self.room_id).await,
                    None => Vec::new(),
                };
                sessions += peers.len();
                for peer in peers {
                    adjacency.entry(*account).or_default().insert(peer);
                    adjacency.entry(peer).or_default().insert(*account);
                }
            }
            let hops = hop_distances(&adjacency, accounts[0]);
            let reached = accounts
                .iter()
                .filter(|account| hops.contains_key(*account))
                .count();
            if reached == accounts.len() {
                return Topology {
                    sessions_mean: sessions as f64 / accounts.len() as f64,
                    max_hop: hops.values().copied().max().unwrap_or(0),
                };
            }
            assert!(
                Instant::now() < deadline,
                "the session graph reached only {reached} of {} online members within {bound:?}",
                accounts.len()
            );
            tokio::time::sleep(CHECK_EVERY).await;
        }
    }

    /// Waits, checking every [`HOLD_CHECK_EVERY`] until `deadline`, until
    /// every online member holds every one of `messages` its own sender did
    /// not write and every governance operation; returns when it stopped
    /// and how many were still missing. A writer lane admits in order, so
    /// each member keeps a cursor per lane and only looks up the next
    /// message of the lane it lacks, by an existence read
    /// ([`holds_content`], with [`holds`] behind it for a row not written
    /// yet). A check never holds a worker for long: it yields between
    /// members.
    async fn wait_until_held(
        &self,
        messages: &[SentMessage],
        deadline: Instant,
    ) -> (Instant, usize) {
        let mut by_lane: Vec<Vec<RoomOperationId>> = vec![Vec::new(); self.lanes.len()];
        for message in messages {
            by_lane[message.lane].push(message.operation_id);
        }
        let mut cursors = vec![vec![0_usize; self.lanes.len()]; self.nodes.len()];
        loop {
            let mut missing = 0;
            for (index, node) in self.nodes.iter().enumerate() {
                let app = &node.account.app;
                for (lane_index, lane) in self.lanes.iter().enumerate() {
                    if lane.sender == index {
                        continue;
                    }
                    let lane_messages = &by_lane[lane_index];
                    let cursor = &mut cursors[index][lane_index];
                    while let Some(next) = lane_messages.get(*cursor)
                        && (holds_content(app, *next) || holds(app, lane.scope_id, *next))
                    {
                        *cursor += 1;
                    }
                    missing += lane_messages.len() - *cursor;
                }
                missing += self
                    .governance
                    .iter()
                    .filter(|(scope_id, operation_id)| !holds(app, *scope_id, *operation_id))
                    .count();
                tokio::task::yield_now().await;
            }
            let now = Instant::now();
            if missing == 0 || now >= deadline {
                return (now, missing);
            }
            tokio::time::sleep(HOLD_CHECK_EVERY).await;
        }
    }

    /// Times one event's catch-up from `from`, when its members returned or
    /// the partition healed: until every online member holds everything
    /// sent before it, bounded by [`Bounds::catch_up`], with the bytes every
    /// device and the event's `peers` moved meanwhile, the links dialed,
    /// and the peers' sessions once caught up.
    async fn catch_up(&self, event: &'static str, peers: &[usize], from: Instant) -> CatchUp {
        let started = from.saturating_duration_since(self.window_start);
        let backlog = self.ledger.sent();
        let wire_before = self.wire.snapshot();
        let (dialed_before, _) = self.network.link_counts();
        let (done_at, missing) = self
            .wait_until_held(&backlog, from + self.bounds.catch_up)
            .await;
        let wire_after = self.wire.snapshot();
        let (dialed_after, open_links) = self.network.link_counts();
        let peer_endpoints: HashSet<IrohEndpointId> = self.endpoints(peers).into_iter().collect();
        let mut sessions = 0;
        for index in peers {
            sessions += self.nodes[*index].sessions(self.room_id).await;
        }
        CatchUp {
            event,
            peers: peers.len(),
            started_s: started.as_secs_f64(),
            backlog: backlog.len(),
            took: done_at.saturating_duration_since(from),
            missing,
            bytes_total: wire_after.total().saturating_sub(wire_before.total()),
            bytes_peers: wire_after
                .of(&peer_endpoints)
                .saturating_sub(wire_before.of(&peer_endpoints)),
            links_dialed: dialed_after.saturating_sub(dialed_before),
            open_links,
            peer_sessions_mean: ratio(sessions as f64, peers.len()),
        }
    }

    /// The owner assigns `role_id` to the online member `subject`, a
    /// governance operation every member must come to hold.
    fn assign_role(&mut self, role_id: RoomOperationId, subject: usize) {
        let owner = &self.nodes[0].account;
        let subject_account = self.nodes[subject].account.account_id();
        let operation_id = owner
            .app
            .scoped_rooms()
            .assign_role(
                &owner.device,
                self.room_id,
                role_id,
                subject_account,
                test_now_ms(),
            )
            .expect("the owner assigns the role");
        let space = derive_room_scope_id(&authoring::space_scope(self.room_id))
            .expect("derive the Space scope id");
        self.governance.push((space, operation_id));
    }
}

/// BFS hop distance from `owner` over the undirected graph `adjacency`; an
/// account absent from the result was not reached.
fn hop_distances(
    adjacency: &BTreeMap<AccountId, BTreeSet<AccountId>>,
    owner: AccountId,
) -> BTreeMap<AccountId, usize> {
    let mut distances = BTreeMap::from([(owner, 0_usize)]);
    let mut frontier = VecDeque::from([owner]);
    while let Some(current) = frontier.pop_front() {
        let distance = distances[&current] + 1;
        for neighbour in adjacency.get(&current).into_iter().flatten() {
            if !distances.contains_key(neighbour) {
                distances.insert(*neighbour, distance);
                frontier.push_back(*neighbour);
            }
        }
    }
    distances
}

/// One event's catch-up ([`Harness::catch_up`]).
#[derive(Clone, Copy, Debug)]
struct CatchUp {
    event: &'static str,
    peers: usize,
    /// When it started, in seconds into the measured window.
    started_s: f64,
    /// Messages sent before it started.
    backlog: usize,
    took: Duration,
    /// Deliveries still missing when the wait gave up; `0` once caught up.
    missing: usize,
    bytes_total: u64,
    bytes_peers: u64,
    links_dialed: u64,
    open_links: usize,
    peer_sessions_mean: f64,
}

impl CatchUp {
    fn to_json(self) -> String {
        let took_ms = self.took.as_secs_f64() * 1000.0;
        let within_budget = self.missing == 0 && self.took <= CATCH_UP_LIMIT;
        Json::default()
            .text("event", self.event)
            .int("peers", self.peers)
            .num("started_s", self.started_s)
            .int("backlog_messages", self.backlog)
            .num("catch_up_ms", took_ms)
            .int("missing", self.missing)
            .flag("within_budget", within_budget)
            .int("bytes_total", self.bytes_total)
            .int("bytes_peers", self.bytes_peers)
            .int("links_dialed", self.links_dialed)
            .int("open_links", self.open_links)
            .num("peer_sessions_mean", self.peer_sessions_mean)
            .end()
    }
}

/// What the sender task sends: `rate` messages a second, round robin over
/// senders and then channels, the first numbered `first_index`.
struct SendPlan {
    room_id: RoomId,
    /// Every lane's sender and channel, sender-major.
    lanes: Vec<(usize, RoomChannelId)>,
    /// Every online member's app and device, by index.
    accounts: Vec<(Arc<HubApp>, Arc<DeviceKeyBundle>)>,
    rate: usize,
    first_index: u32,
}

/// Sends as `plan` says until `stop`, recording each message in `ledger`
/// under the phase `phase` names at the time. A member whose runtime is
/// down still authors, into its own store, as a device does offline.
async fn send_messages(
    plan: SendPlan,
    ledger: Arc<Ledger>,
    phase: Arc<AtomicU8>,
    stop: CancellationToken,
) {
    let interval = match u32::try_from(plan.rate) {
        Ok(rate) if rate > 0 => Duration::from_secs(1) / rate,
        _ => {
            stop.cancelled().await;
            return;
        }
    };
    let senders = plan.accounts.len();
    let channels = plan.lanes.len() / senders;
    let start = Instant::now();
    for count in 0_u32.. {
        let due = start + interval * count;
        tokio::select! {
            biased;
            () = stop.cancelled() => return,
            () = tokio::time::sleep_until(due) => {}
        }
        let count_index = count as usize;
        let lane = (count_index % senders) * channels + (count_index / senders) % channels;
        let (sender, channel_id) = plan.lanes[lane];
        let (app, device) = &plan.accounts[sender];
        let index = plan.first_index + count;
        let text = message_text(index);
        let operation_id = app
            .scoped_rooms()
            .send_text(device, plan.room_id, channel_id, &text, test_now_ms())
            .unwrap_or_else(|error| panic!("sending {text:?} failed: {error:?}"))
            .operation_id;
        ledger.record(index, operation_id, lane, phase.load(Ordering::Relaxed));
    }
}

/// A forged copy of a warm-up message -- its clock moved, its id derived
/// again, its signature left as it was -- and what every member's admission
/// made of it.
struct Forged {
    operation_id: RoomOperationId,
    scope_id: RoomScopeId,
    rejected: usize,
    pending: usize,
    admitted: usize,
}

/// Forges a copy of `original`, `lane`'s warm-up, and hands it with its
/// channel object to every member's admission, as an arrival would.
fn inject_forged(
    nodes: &[Node],
    room_id: RoomId,
    lane: &Lane,
    original: RoomOperationId,
) -> Forged {
    let author = &nodes[lane.sender].account.app;
    let mut forged = author
        .store()
        .room_scoped_durable_operation(lane.scope_id, original)
        .expect("read the warm-up")
        .expect("its sender holds the warm-up");
    let objects: Vec<RoomScopedAdmissionObject> =
        message_object(author, &forged).into_iter().collect();
    forged.unsigned.id_body.created_at_ms += 1;
    forged.unsigned.operation_id = derive_room_scoped_operation_id(&forged.unsigned.id_body)
        .expect("derive the forged operation's id");
    let operation_id = forged.unsigned.operation_id;
    let mut outcome = Forged {
        operation_id,
        scope_id: lane.scope_id,
        rejected: 0,
        pending: 0,
        admitted: 0,
    };
    for node in nodes {
        let rooms = node.account.app.scoped_rooms();
        let imported = rooms.import_operations(room_id, vec![forged.clone()], objects.clone());
        match imported {
            Ok(report) if report.admitted.contains(&operation_id) => outcome.admitted += 1,
            Ok(report)
                if report
                    .pending
                    .iter()
                    .any(|pending| pending.operation_id == operation_id) =>
            {
                outcome.pending += 1
            }
            // Refused, as a report's rejection or as an error.
            Ok(_) | Err(_) => outcome.rejected += 1,
        }
    }
    outcome
}

// ---------------------------------------------------------------------
// Samples over the window.
// ---------------------------------------------------------------------

/// What one sampling interval saw.
#[derive(Clone, Debug, Default)]
struct Sample {
    at_s: f64,
    /// The largest backlog of one writer queue during the interval, and
    /// its longest stretch above its soft budget; `0` unless the run
    /// measures the process.
    writer_backlog_bytes: usize,
    writer_over_soft: Duration,
    queues_over_soft: u64,
    /// The largest pending buffer of one sampled member, at the sample.
    pending_max: usize,
    /// The largest gossip state of one sampled member, at the sample.
    gossip_bytes_max: usize,
    rss_bytes: Option<u64>,
    open_links: usize,
    /// The process's CPU seconds since the window opened; `None` unless the
    /// run measures the process.
    cpu_s: Option<f64>,
    /// Every phase timer that recorded since the window opened, its total
    /// seconds -- `admit_batch` and the admission commit's among them --
    /// and the [`SAMPLED_EVENTS`] counts; empty and `0` unless the run
    /// measures the process.
    phase_totals_s: Vec<(&'static str, f64)>,
    sampled_events: [u64; SAMPLED_EVENTS.len()],
    /// The sampled members that are gossip leaves at the sample.
    leaf_nodes: usize,
    /// The runtime's alive tasks, its global queue's depth, and its
    /// workers' busy seconds since the window opened, every worker
    /// together.
    alive_tasks: usize,
    global_queue_depth: usize,
    workers_busy_s: f64,
}

impl Sample {
    fn to_json(&self) -> String {
        let rss = self
            .rss_bytes
            .map_or_else(|| String::from("null"), |bytes| bytes.to_string());
        let cpu = match self.cpu_s {
            Some(cpu) => json_number(cpu),
            None => String::from("null"),
        };
        let phase_totals = self
            .phase_totals_s
            .iter()
            .fold(Json::default(), |json, (name, seconds)| {
                json.num(name, *seconds)
            })
            .end();
        Json::default()
            .num("at_s", self.at_s)
            .int("writer_backlog_bytes", self.writer_backlog_bytes)
            .num(
                "writer_over_soft_ms",
                self.writer_over_soft.as_secs_f64() * 1000.0,
            )
            .int("queues_over_soft", self.queues_over_soft)
            .int("pending_max", self.pending_max)
            .int("gossip_bytes_max", self.gossip_bytes_max)
            .raw("rss_bytes", rss)
            .int("open_links", self.open_links)
            .raw("cpu_s", cpu)
            .raw("phase_totals_s", phase_totals)
            .raw("events", sampled_events_json(self.sampled_events))
            .int("leaf_nodes", self.leaf_nodes)
            .int("alive_tasks", self.alive_tasks)
            .int("global_queue_depth", self.global_queue_depth)
            .num("workers_busy_s", self.workers_busy_s)
            .end()
    }
}

/// The session events G2 samples, by name: the writers' expired live frames,
/// and the gossip drivers' deferred grafts sent and dropped and their leaf
/// entries.
const SAMPLED_EVENTS: [(&str, metrics::SessionEvent); 4] = [
    ("live_expired", metrics::SessionEvent::LiveExpired),
    (
        "graft_deferred_sent",
        metrics::SessionEvent::GossipGraftDeferredSent,
    ),
    (
        "graft_deferred_dropped",
        metrics::SessionEvent::GossipGraftDeferredDropped,
    ),
    ("leaf_entered", metrics::SessionEvent::GossipLeafEntered),
];

/// The [`SAMPLED_EVENTS`] counts so far.
fn sampled_events() -> [u64; SAMPLED_EVENTS.len()] {
    SAMPLED_EVENTS.map(|(_, event)| metrics::session_event(event))
}

/// `counts`, of [`SAMPLED_EVENTS`], keyed by name.
fn sampled_events_json(counts: [u64; SAMPLED_EVENTS.len()]) -> String {
    SAMPLED_EVENTS
        .iter()
        .zip(counts)
        .fold(Json::default(), |json, ((name, _), count)| {
            json.int(name, count)
        })
        .end()
}

/// Every worker's busy seconds so far on the current runtime, together.
fn workers_busy_s() -> f64 {
    let runtime = tokio::runtime::Handle::current().metrics();
    (0..runtime.num_workers())
        .map(|worker| runtime.worker_total_busy_duration(worker).as_secs_f64())
        .sum()
}

/// A task taking a [`Sample`] every interval, and one more when stopped.
struct Sampler {
    stop: CancellationToken,
    task: JoinHandle<Vec<Sample>>,
}

/// What a [`Sampler`] reads: the members no phase takes down, so sampling
/// never starts a gossip driver on a stopped one.
struct SampleSources {
    apps: Vec<Arc<HubApp>>,
    room_id: RoomId,
    network: MemoryNetwork,
    measure_process: bool,
    start: Instant,
    /// The process's CPU seconds and the workers' busy seconds when the
    /// window opened.
    cpu_start: Option<f64>,
    busy_start: f64,
}

impl Sampler {
    fn spawn(sources: SampleSources, every: Duration) -> Self {
        let stop = CancellationToken::new();
        let task_stop = stop.clone();
        let task = tokio::spawn(async move {
            let mut samples = Vec::new();
            let mut next = sources.start + every;
            loop {
                let stopped = tokio::select! {
                    biased;
                    () = task_stop.cancelled() => true,
                    () = tokio::time::sleep_until(next) => false,
                };
                samples.push(sources.sample());
                // Once stopped the cancellation is ready on every poll, so
                // the loop ends here rather than select on it again.
                if stopped {
                    return samples;
                }
                next += every;
            }
        });
        Self { stop, task }
    }

    async fn stop(self) -> Vec<Sample> {
        self.stop.cancel();
        self.task.await.expect("the sampler never panics")
    }
}

impl SampleSources {
    fn sample(&self) -> Sample {
        let (writer_backlog_bytes, writer_over_soft, queues_over_soft) = if self.measure_process {
            let backlog = metrics::writer_backlog_snapshot();
            metrics::watch_writer_backlogs();
            (
                backlog.max_backlog_bytes,
                backlog.max_over_soft,
                backlog.queues_over_soft,
            )
        } else {
            (0, Duration::ZERO, 0)
        };
        let pending_max = self
            .apps
            .iter()
            .map(|app| app.scoped_room_runtime.peek_pending(self.room_id).len())
            .max()
            .unwrap_or(0);
        let rooms: Vec<_> = self
            .apps
            .iter()
            .filter_map(|app| app.scoped_room_runtime.gossip_room(app, self.room_id).ok())
            .collect();
        let gossip_bytes_max = rooms
            .iter()
            .map(|room| room.state_size().approx_bytes())
            .max()
            .unwrap_or(0);
        let leaf_nodes = rooms.iter().filter(|room| room.is_leaf()).count();
        let usage = if self.measure_process {
            process_usage()
        } else {
            None
        };
        let (phase_totals_s, sampled_events) = if self.measure_process {
            let totals: Vec<(&'static str, f64)> = metrics::snapshot()
                .into_iter()
                .filter(|(_, phase)| phase.calls > 0)
                .map(|(name, phase)| (name, phase.total_nanos as f64 / 1e9))
                .collect();
            (totals, sampled_events())
        } else {
            (Vec::new(), [0; SAMPLED_EVENTS.len()])
        };
        let runtime = tokio::runtime::Handle::current().metrics();
        Sample {
            at_s: self.start.elapsed().as_secs_f64(),
            writer_backlog_bytes,
            writer_over_soft,
            queues_over_soft,
            pending_max,
            gossip_bytes_max,
            rss_bytes: usage.map(|usage| usage.rss_bytes),
            open_links: self.network.link_counts().1,
            cpu_s: usage
                .zip(self.cpu_start)
                .map(|(usage, start)| usage.cpu_seconds - start),
            phase_totals_s,
            sampled_events,
            leaf_nodes,
            alive_tasks: runtime.num_alive_tasks(),
            global_queue_depth: runtime.global_queue_depth(),
            workers_busy_s: workers_busy_s() - self.busy_start,
        }
    }
}

/// How much a sampled series grew after warm-up: the most of its last
/// quarter over the most of its second quarter (at least 1); `None` for a
/// series of fewer than eight samples, too short to judge.
fn growth(series: &[f64]) -> Option<f64> {
    if series.len() < 8 {
        return None;
    }
    let quarter = series.len() / 4;
    let most = |part: &[f64]| part.iter().copied().fold(0.0, f64::max);
    let warm = most(&series[quarter..2 * quarter]).max(1.0);
    Some(most(&series[3 * quarter..]) / warm)
}

// ---------------------------------------------------------------------
// The process, from the OS.
// ---------------------------------------------------------------------

/// The process's CPU time so far and its memory.
#[cfg_attr(
    not(any(all(windows, target_pointer_width = "64"), target_os = "linux")),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug)]
struct ProcessUsage {
    /// User and kernel time, every thread together.
    cpu_seconds: f64,
    /// The working set (Windows) or resident set (Linux) now.
    rss_bytes: u64,
    /// The most it has been.
    peak_rss_bytes: u64,
}

/// The process's usage, from `GetProcessTimes` and
/// `K32GetProcessMemoryInfo`.
#[cfg(all(windows, target_pointer_width = "64"))]
fn process_usage() -> Option<ProcessUsage> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut u64,
            exit: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut usize, bytes: u32) -> i32;
    }

    // `PROCESS_MEMORY_COUNTERS` on 64-bit Windows: `cb` and `PageFaultCount`
    // (two u32s) share the first word, then eight `SIZE_T` counters,
    // `PeakWorkingSetSize` and `WorkingSetSize` first. Each `FILETIME` is
    // two u32s, low first, so one u64.
    let mut counters = [0_usize; 9];
    counters[0] = std::mem::size_of_val(&counters);
    let bytes = u32::try_from(counters[0]).ok()?;
    let (mut creation, mut exit, mut kernel, mut user) = (0_u64, 0_u64, 0_u64, 0_u64);
    // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no
    // closing, and every out pointer points at a live local of the size the
    // call writes.
    let (timed, measured) = unsafe {
        let process = GetCurrentProcess();
        (
            GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user),
            K32GetProcessMemoryInfo(process, counters.as_mut_ptr(), bytes),
        )
    };
    if timed == 0 || measured == 0 {
        return None;
    }
    // `FILETIME`s count 100-nanosecond intervals.
    Some(ProcessUsage {
        cpu_seconds: (kernel + user) as f64 / 10_000_000.0,
        rss_bytes: u64::try_from(counters[2]).ok()?,
        peak_rss_bytes: u64::try_from(counters[1]).ok()?,
    })
}

/// The process's usage, from `/proc/self/stat` and `/proc/self/status`.
#[cfg(target_os = "linux")]
fn process_usage() -> Option<ProcessUsage> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib = |key: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(key))?;
        let value = line.trim().trim_end_matches("kB").trim();
        value.parse::<u64>().ok().map(|kib| kib * 1024)
    };
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // After the command's closing parenthesis the fields start at the third,
    // so utime and stime, the 14th and 15th, sit at 11 and 12.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(ProcessUsage {
        cpu_seconds: (utime + stime) as f64 / LINUX_CLOCK_TICKS_PER_SECOND,
        rss_bytes: kib("VmRSS:")?,
        peak_rss_bytes: kib("VmHWM:")?,
    })
}

/// Not measured on this platform.
#[cfg(not(any(all(windows, target_pointer_width = "64"), target_os = "linux")))]
fn process_usage() -> Option<ProcessUsage> {
    None
}

// ---------------------------------------------------------------------
// Latency and views.
// ---------------------------------------------------------------------

/// The nearest-rank percentiles of a set of latencies, in ms.
#[derive(Clone, Copy, Debug, Default)]
struct Percentiles {
    count: usize,
    p50: f64,
    p95: f64,
    p99: f64,
    max: f64,
}

impl Percentiles {
    fn of(mut samples: Vec<f64>) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        samples.sort_by(f64::total_cmp);
        let at = |p: f64| {
            let rank = (((samples.len() - 1) as f64) * p).round() as usize;
            samples[rank.min(samples.len() - 1)]
        };
        Self {
            count: samples.len(),
            p50: at(0.50),
            p95: at(0.95),
            p99: at(0.99),
            max: samples[samples.len() - 1],
        }
    }

    fn to_json(self) -> String {
        Json::default()
            .int("count", self.count)
            .num("p50_ms", self.p50)
            .num("p95_ms", self.p95)
            .num("p99_ms", self.p99)
            .num("max_ms", self.max)
            .end()
    }
}

/// Every latency of a run, from its members' arrival logs.
struct Latencies {
    /// Messages sent in a steady stretch, at every member but their sender
    /// and the slow receiver.
    healthy: Percentiles,
    /// Every message at the slow receiver.
    slow: Option<Percentiles>,
    /// By the phase a message was sent in, the slow receiver aside.
    by_phase: Vec<(&'static str, Percentiles)>,
    /// Arrivals of a message a member had already admitted.
    duplicate_admissions: u64,
    /// Broadcast events the logs missed.
    lagged: u64,
    /// Latencies above timed to the broadcast's read, their receiver's
    /// commit stamp gone.
    unstamped: u64,
}

fn measure_latencies(harness: &Harness, sent: &[SentMessage], slow: Option<usize>) -> Latencies {
    let mut by_phase: Vec<Vec<f64>> = vec![Vec::new(); PHASE_WARM_UP as usize];
    let mut slow_samples = Vec::new();
    let mut duplicate_admissions = 0;
    let mut lagged = 0;
    let mut unstamped = 0;
    for (index, node) in harness.nodes.iter().enumerate() {
        lagged += node.log.lagged();
        let mut seen = vec![false; sent.len()];
        for (message_index, at_ms, stamped) in node.log.arrivals(&harness.ledger) {
            let Some(message) = sent.get(message_index as usize) else {
                continue;
            };
            if harness.lanes[message.lane].sender == index {
                continue;
            }
            let seen_before = &mut seen[message_index as usize];
            if *seen_before {
                duplicate_admissions += 1;
                continue;
            }
            *seen_before = true;
            if message.phase == PHASE_WARM_UP {
                continue;
            }
            if !stamped {
                unstamped += 1;
            }
            let latency = f64::from(at_ms.saturating_sub(message.at_ms));
            if Some(index) == slow {
                slow_samples.push(latency);
            } else if let Some(samples) = by_phase.get_mut(usize::from(message.phase)) {
                samples.push(latency);
            }
        }
    }
    let by_phase: Vec<(&'static str, Percentiles)> = by_phase
        .into_iter()
        .enumerate()
        .map(|(phase, samples)| (PHASE_NAMES[phase], Percentiles::of(samples)))
        .collect();
    Latencies {
        healthy: by_phase[usize::from(PHASE_STEADY)].1,
        slow: slow.map(|_| Percentiles::of(slow_samples)),
        by_phase,
        duplicate_admissions,
        lagged,
        unstamped,
    }
}

/// What one member shows of the Space's authority, device-local fields
/// (unread and pinned counts, its own access mode and voice standing, which
/// member it is, display names and profile photos still arriving) set aside.
#[derive(Debug, PartialEq, Eq)]
struct AuthorityView {
    channels: Vec<ScopedChannelSummary>,
    members: Vec<ScopedSpaceMember>,
    roles: Vec<ScopedRoleSummary>,
}

fn authority_view(app: &Arc<HubApp>, room_id: RoomId) -> AuthorityView {
    let rooms = app.scoped_rooms();
    let channels = rooms
        .channels(room_id)
        .expect("list channels")
        .into_iter()
        .map(|channel| ScopedChannelSummary {
            pinned_count: 0,
            mode: RoomChannelAccessMode::READ_WRITE,
            voice_standing: None,
            unread_count: 0,
            ..channel
        })
        .collect();
    let members = rooms
        .space_members(room_id)
        .expect("list members")
        .into_iter()
        .map(|member| ScopedSpaceMember {
            is_local: false,
            display_name: None,
            has_avatar: false,
            profile_revision: None,
            photo_hash: None,
            ..member
        })
        .collect();
    AuthorityView {
        channels,
        members,
        roles: rooms.space_roles(room_id).expect("list roles"),
    }
}

/// What every member's views show against what was sent, summed over
/// members.
#[derive(Clone, Copy, Debug, Default)]
struct ViewTally {
    /// Sent messages a member does not show with their content.
    lost: usize,
    /// Messages shown with the wrong text.
    wrong_text: usize,
    /// Messages shown that were never sent.
    unexpected: usize,
    /// Messages listed more than once.
    duplicates: usize,
    /// Messages listed without their content yet.
    content_pending: usize,
    /// Members showing the forged operation.
    forged_shown: usize,
    /// Members whose authority view is not the owner's.
    authority_mismatches: usize,
}

impl ViewTally {
    fn equal(&self) -> bool {
        self.lost == 0
            && self.wrong_text == 0
            && self.unexpected == 0
            && self.duplicates == 0
            && self.authority_mismatches == 0
    }
}

/// Reads every member's authority view and every channel's whole message
/// list, newest page first, and tallies them against `sent`.
fn view_tally(harness: &Harness, sent: &[SentMessage], forged: RoomOperationId) -> ViewTally {
    let mut expected: BTreeMap<RoomChannelId, HashMap<RoomOperationId, String>> = BTreeMap::new();
    for (index, message) in sent.iter().enumerate() {
        let channel_id = harness.lanes[message.lane].channel_id;
        let text = message_text(u32::try_from(index).expect("a bounded message count"));
        expected
            .entry(channel_id)
            .or_default()
            .insert(message.operation_id, text);
    }
    let mut tally = ViewTally::default();
    let owner_view = authority_view(&harness.nodes[0].account.app, harness.room_id);
    for node in &harness.nodes {
        let account = &node.account;
        if authority_view(&account.app, harness.room_id) != owner_view {
            tally.authority_mismatches += 1;
        }
        let mut shows_forged = false;
        for (channel_id, texts) in &expected {
            let mut listed: HashSet<RoomOperationId> = HashSet::new();
            let mut shown: HashSet<RoomOperationId> = HashSet::new();
            let mut before = None;
            loop {
                let page = account
                    .app
                    .scoped_rooms()
                    .messages(
                        &account.device,
                        harness.room_id,
                        *channel_id,
                        ScopedMessagePageRequest {
                            before,
                            limit: MAX_SCOPED_MESSAGE_PAGE_MESSAGES,
                        },
                    )
                    .expect("read a message page");
                for message in page.messages {
                    let operation_id = message.create_operation_id;
                    if !listed.insert(operation_id) {
                        tally.duplicates += 1;
                        continue;
                    }
                    shows_forged |= operation_id == forged;
                    let ScopedMessageContent::Available { text, .. } = message.content else {
                        tally.content_pending += 1;
                        continue;
                    };
                    match texts.get(&operation_id) {
                        Some(want) if text.as_deref() == Some(want.as_str()) => {
                            shown.insert(operation_id);
                        }
                        Some(_) => tally.wrong_text += 1,
                        None => tally.unexpected += 1,
                    }
                }
                match page.next_cursor {
                    Some(cursor) => before = Some(cursor),
                    None => break,
                }
            }
            tally.lost += texts.len() - shown.len();
        }
        tally.forged_shown += usize::from(shows_forged);
    }
    tally
}

// ---------------------------------------------------------------------
// The engine.
// ---------------------------------------------------------------------

/// What a run found that its test asserts.
struct Outcome {
    name: &'static str,
    undelivered: usize,
    views: ViewTally,
    duplicate_admissions: u64,
    forged_admitted: usize,
    forged_held: usize,
    catch_ups: Vec<CatchUp>,
}

impl Outcome {
    /// The gate's invariants: after quiescence nothing authorized is
    /// missing or shown twice, every member shows the same authority and
    /// view, and the forged operation was admitted and shown nowhere.
    fn assert_invariants(&self) {
        let views = &self.views;
        assert!(
            self.undelivered == 0
                && views.equal()
                && self.duplicate_admissions == 0
                && self.forged_admitted == 0
                && self.forged_held == 0
                && views.forged_shown == 0,
            "{}: undelivered={} views={views:?} duplicate_admissions={} forged_admitted={} \
             forged_held={}",
            self.name,
            self.undelivered,
            self.duplicate_admissions,
            self.forged_admitted,
            self.forged_held
        );
    }
}

/// Runs `scenario` from nothing to its report; see the module doc.
async fn run_scenario(scenario: &Scenario) -> Outcome {
    init_test_logging();
    let setup_start = Instant::now();
    let PreparedSpace {
        online,
        room_id,
        lanes,
    } = prepare_space(
        scenario.name,
        scenario.members,
        scenario.online,
        scenario.channels,
    )
    .await;
    let setup = setup_start.elapsed();
    assert_wire_layout(room_id, lanes[0].channel_id);

    let wire = WireCount::default();
    let network = scenario.profile.network(wire.tap());
    let slow = scenario.slow();
    if let Some(slow) = slow {
        network.throttle_reads(online[slow].endpoint_id(), scenario.slow_reader_bps);
    }
    let ledger = Arc::new(Ledger::new(Instant::now()));
    let nodes: Vec<Node> = online
        .into_iter()
        .map(|account| {
            let log = ArrivalLog::watch(&account.app, room_id, Arc::clone(&ledger));
            Node {
                runtime: None,
                log,
                account,
            }
        })
        .collect();
    let mut harness = Harness {
        room_id,
        lanes,
        nodes,
        network,
        wire,
        ledger: Arc::clone(&ledger),
        governance: Vec::new(),
        bounds: scenario.bounds,
        window_start: Instant::now(),
    };
    let topology_start = Instant::now();
    for node in &mut harness.nodes {
        node.start(&harness.network);
    }
    let topology = harness.settle_graph(scenario.bounds.settle).await;
    let topology_took = topology_start.elapsed();

    // The owner defines a role now and assigns it mid-run.
    let owner = &harness.nodes[0].account;
    let role_id = owner
        .app
        .scoped_rooms()
        .define_role(
            &owner.device,
            room_id,
            "g2-role",
            RoomPermissions::NONE,
            Default::default(),
            test_now_ms(),
        )
        .expect("the owner defines a role");
    let space = derive_room_scope_id(&authoring::space_scope(room_id)).expect("Space scope id");
    harness.governance.push((space, role_id));

    for (lane_index, lane) in harness.lanes.iter().enumerate() {
        let index = u32::try_from(lane_index).expect("a bounded lane count");
        let sender = &harness.nodes[lane.sender].account;
        let operation_id = sender
            .app
            .scoped_rooms()
            .send_text(
                &sender.device,
                room_id,
                lane.channel_id,
                &message_text(index),
                test_now_ms(),
            )
            .expect("send a warm-up message")
            .operation_id;
        ledger.record(index, operation_id, lane_index, PHASE_WARM_UP);
    }
    let warm_ups = ledger.sent();
    let settle_deadline = Instant::now() + scenario.bounds.settle;
    let (_, missing) = harness.wait_until_held(&warm_ups, settle_deadline).await;
    assert_eq!(
        missing, 0,
        "the warm-up never reached every online member within {:?}",
        scenario.bounds.settle
    );

    // The measured window.
    let phase_members: Vec<Vec<usize>> = scenario
        .phases
        .iter()
        .map(|kind| kind.members(scenario.online, slow))
        .collect();
    let touched: HashSet<usize> = phase_members.iter().flatten().copied().collect();
    if scenario.measure_process {
        metrics::reset();
        metrics::watch_writer_backlogs();
    }
    let usage_start = if scenario.measure_process {
        process_usage()
    } else {
        None
    };
    harness.wire.start();
    let (dialed_start, _) = harness.network.link_counts();
    let repair_start = RepairTally::of(&harness.nodes, room_id);
    let paths_start = admissions_by_path(&harness.nodes);
    let busy_start = workers_busy_s();
    harness.window_start = Instant::now();
    let window_start = harness.window_start;
    let forged = inject_forged(
        &harness.nodes,
        room_id,
        &harness.lanes[0],
        warm_ups[0].operation_id,
    );
    let sampler = Sampler::spawn(
        SampleSources {
            apps: (0..harness.nodes.len())
                .filter(|index| !touched.contains(index))
                .map(|index| Arc::clone(&harness.nodes[index].account.app))
                .collect(),
            room_id,
            network: harness.network.clone(),
            measure_process: scenario.measure_process,
            start: window_start,
            cpu_start: usage_start.map(|usage| usage.cpu_seconds),
            busy_start,
        },
        scenario.sample_every,
    );
    let phase = Arc::new(AtomicU8::new(PHASE_STEADY));
    let stop_sending = CancellationToken::new();
    let plan = SendPlan {
        room_id,
        lanes: harness
            .lanes
            .iter()
            .map(|lane| (lane.sender, lane.channel_id))
            .collect(),
        accounts: harness
            .nodes
            .iter()
            .map(|node| {
                let account = &node.account;
                (Arc::clone(&account.app), Arc::clone(&account.device))
            })
            .collect(),
        rate: scenario.rate,
        first_index: u32::try_from(warm_ups.len()).expect("a bounded lane count"),
    };
    let sending = tokio::spawn(send_messages(
        plan,
        Arc::clone(&ledger),
        Arc::clone(&phase),
        stop_sending.clone(),
    ));

    let mut catch_ups = Vec::new();
    let has_partition = scenario
        .phases
        .iter()
        .any(|kind| matches!(kind, PhaseKind::Partition { .. }));
    let mut role_assigned = false;
    for (kind, members) in scenario.phases.iter().zip(&phase_members) {
        match *kind {
            PhaseKind::Steady(length) => {
                if has_partition || role_assigned {
                    tokio::time::sleep(length).await;
                } else {
                    tokio::time::sleep(length / 2).await;
                    harness.assign_role(role_id, 1);
                    role_assigned = true;
                    tokio::time::sleep(length - length / 2).await;
                }
            }
            PhaseKind::Churn { down, .. } => {
                phase.store(PHASE_CHURN, Ordering::Relaxed);
                for index in members {
                    harness.nodes[*index].stop().await;
                }
                tokio::time::sleep(down).await;
                for index in members {
                    harness.nodes[*index].start(&harness.network);
                }
                let back = Instant::now();
                catch_ups.push(harness.catch_up("churn", members, back).await);
                phase.store(PHASE_STEADY, Ordering::Relaxed);
            }
            PhaseKind::Partition { length, .. } => {
                let near: Vec<usize> = (0..harness.nodes.len())
                    .filter(|index| !members.contains(index))
                    .collect();
                let far_side = harness.endpoints(members);
                let near_side = harness.endpoints(&near);
                phase.store(PHASE_PARTITION, Ordering::Relaxed);
                harness.network.partition_between(&far_side, &near_side);
                if !role_assigned {
                    harness.assign_role(role_id, members.first().copied().unwrap_or(1));
                    role_assigned = true;
                }
                tokio::time::sleep(length).await;
                harness.network.heal_between(&far_side, &near_side);
                let healed = Instant::now();
                catch_ups.push(harness.catch_up("partition", members, healed).await);
                phase.store(PHASE_STEADY, Ordering::Relaxed);
            }
            PhaseKind::Restart { down, .. } => {
                phase.store(PHASE_RESTART, Ordering::Relaxed);
                for index in members {
                    let endpoint_id = harness.nodes[*index].endpoint_id();
                    harness.network.restart_links(endpoint_id);
                    harness.nodes[*index].stop().await;
                }
                tokio::time::sleep(down).await;
                for index in members {
                    harness.nodes[*index].start(&harness.network);
                }
                let back = Instant::now();
                catch_ups.push(harness.catch_up("restart", members, back).await);
                phase.store(PHASE_STEADY, Ordering::Relaxed);
            }
        }
    }
    if !role_assigned {
        harness.assign_role(role_id, 1);
    }

    // Quiescence.
    stop_sending.cancel();
    sending.await.expect("the sender task never panics");
    let sent = ledger.sent();
    let quiesce_start = Instant::now();
    let (quiesced_at, undelivered) = harness
        .wait_until_held(&sent, quiesce_start + scenario.bounds.quiesce)
        .await;
    let window = window_start.elapsed();
    let samples = sampler.stop().await;
    let wire = harness.wire.stop();
    let (dialed_end, open_links_end) = harness.network.link_counts();
    let phases = scenario.measure_process.then(metrics::snapshot);
    let usage_end = if scenario.measure_process {
        process_usage()
    } else {
        None
    };

    let latencies = measure_latencies(&harness, &sent, slow);
    let views = view_tally(&harness, &sent, forged.operation_id);
    let forged_held = harness
        .nodes
        .iter()
        .filter(|node| holds(&node.account.app, forged.scope_id, forged.operation_id))
        .count();
    let gossip: Vec<GossipStateSize> = harness
        .nodes
        .iter()
        .filter_map(|node| {
            let app = &node.account.app;
            app.scoped_room_runtime.gossip_room(app, room_id).ok()
        })
        .map(|room| room.state_size())
        .collect();
    let pending_end: Vec<usize> = harness
        .nodes
        .iter()
        .map(|node| {
            let runtime = &node.account.app.scoped_room_runtime;
            runtime.peek_pending(room_id).len()
        })
        .collect();
    let pending_drops: u64 = harness
        .nodes
        .iter()
        .map(|node| node.account.app.scoped_room_runtime.pending_drops(room_id))
        .sum();
    let repair = RepairTally::of(&harness.nodes, room_id).since(repair_start);
    let paths_end = admissions_by_path(&harness.nodes);
    let by_path: [u64; ADMISSION_PATHS.len()] =
        std::array::from_fn(|index| paths_end[index].saturating_sub(paths_start[index]));
    let workers_busy = workers_busy_s() - busy_start;
    let events_end = scenario.measure_process.then(sampled_events);
    let runtime_metrics = tokio::runtime::Handle::current().metrics();
    let worker_threads = runtime_metrics.num_workers();
    let sessions_end = {
        let mut sessions = 0;
        for node in &harness.nodes {
            sessions += node.sessions(room_id).await;
        }
        ratio(sessions as f64, harness.nodes.len())
    };
    for node in &mut harness.nodes {
        node.stop().await;
    }

    // The report.
    let online = harness.nodes.len();
    let seconds = window.as_secs_f64().max(f64::MIN_POSITIVE);
    let deliveries = sent.len() * (online - 1);
    let quiesce_took = quiesced_at.saturating_duration_since(quiesce_start);
    let config = Json::default()
        .int("members", scenario.members)
        .int("online", online)
        .int("channels", scenario.channels)
        .int("rate", scenario.rate)
        .int("worker_threads", worker_threads)
        .num("hold_check_ms", HOLD_CHECK_EVERY.as_secs_f64() * 1000.0)
        .raw("profile", scenario.profile.to_json())
        .int("slow_reader_bps", scenario.slow_reader_bps)
        .raw(
            "phases",
            json_array(scenario.phases.iter().map(|kind| kind.to_json())),
        )
        .num("settle_bound_s", scenario.bounds.settle.as_secs_f64())
        .num("catch_up_bound_s", scenario.bounds.catch_up.as_secs_f64())
        .num("quiesce_bound_s", scenario.bounds.quiesce.as_secs_f64())
        .end();
    let setup_json = Json::default()
        .num("prepare_s", setup.as_secs_f64())
        .num("topology_ms", topology_took.as_secs_f64() * 1000.0)
        .num("sessions_mean", topology.sessions_mean)
        .int("max_hop", topology.max_hop)
        .end();
    let delivery = Json::default()
        .int("messages", sent.len())
        .int("deliveries_expected", deliveries)
        .int("undelivered_after_quiescence", undelivered)
        .num("quiesce_ms", quiesce_took.as_secs_f64() * 1000.0)
        .int("lagged_events", latencies.lagged)
        .int("duplicate_admissions", latencies.duplicate_admissions)
        .end();
    let by_phase = latencies
        .by_phase
        .iter()
        .fold(Json::default(), |json, (name, percentiles)| {
            json.raw(name, percentiles.to_json())
        })
        .end();
    let latency = Json::default()
        .raw("healthy", latencies.healthy.to_json())
        .raw(
            "slow_receiver",
            latencies
                .slow
                .map_or_else(|| String::from("null"), Percentiles::to_json),
        )
        .raw("by_phase", by_phase)
        .int("unstamped_fallbacks", latencies.unstamped)
        .num("p95_limit_ms", P95_LIMIT_MS)
        .flag("p95_within_limit", latencies.healthy.p95 <= P95_LIMIT_MS)
        .end();
    let views_json = Json::default()
        .int("lost", views.lost)
        .int("wrong_text", views.wrong_text)
        .int("unexpected", views.unexpected)
        .int("duplicates_shown", views.duplicates)
        .int("content_pending", views.content_pending)
        .int("authority_mismatches", views.authority_mismatches)
        .flag("equal", views.equal())
        .end();
    let rejected = Json::default()
        .int("injected", online)
        .int("rejected", forged.rejected)
        .int("pending", forged.pending)
        .int("admitted", forged.admitted)
        .int("held_at_end", forged_held)
        .int("shown_at_end", views.forged_shown)
        .end();
    // The broadcast announces only what was newly admitted, so its pulled
    // count is the distinct operations pulls brought; the rest of what they
    // brought was held already.
    let pulled_new = by_path[admission_path_index(ScopedAdmissionPath::Pulled)];
    let admissions = ADMISSION_PATHS
        .iter()
        .zip(by_path)
        .fold(Json::default(), |json, (name, count)| json.int(name, count))
        .int("pulled_new", pulled_new)
        .int(
            "pulled_duplicates",
            repair.pulled_operations.saturating_sub(pulled_new),
        )
        .end();
    let leaf_node_seconds: f64 = samples
        .iter()
        .map(|sample| sample.leaf_nodes as f64 * scenario.sample_every.as_secs_f64())
        .sum();
    let runtime_json = Json::default()
        .int("worker_threads", worker_threads)
        .num("workers_busy_s", workers_busy)
        .num(
            "workers_busy_share",
            ratio(workers_busy, worker_threads) / seconds,
        )
        .int("alive_tasks_end", runtime_metrics.num_alive_tasks())
        .int(
            "global_queue_depth_end",
            runtime_metrics.global_queue_depth(),
        )
        .num("leaf_node_seconds", leaf_node_seconds)
        .raw(
            "events",
            events_end.map_or_else(|| String::from("null"), sampled_events_json),
        )
        .end();
    let catch_up_json = json_array(catch_ups.iter().map(|catch_up| catch_up.to_json()));
    let (wire_json, uplink_mean, downlink_mean) = wire_report(&wire, online, seconds);
    let wire_json = wire_json
        .int("links_dialed", dialed_end.saturating_sub(dialed_start))
        .int("open_links_end", open_links_end)
        .num("sessions_mean_end", sessions_end)
        .raw("relay_egress_bytes", String::from("null"))
        .end();
    let queues = queues_report(&samples, &gossip, &pending_end, pending_drops);
    let process = match (usage_start, usage_end) {
        (Some(start), Some(end)) => {
            let cpu = end.cpu_seconds - start.cpu_seconds;
            Json::default()
                .num("cpu_s", cpu)
                .num("cpu_s_per_node", cpu / online as f64)
                .num("cpu_cores_busy", cpu / seconds)
                .int("rss_bytes_end", end.rss_bytes)
                .int("peak_rss_bytes", end.peak_rss_bytes)
                .num(
                    "peak_rss_bytes_per_node",
                    end.peak_rss_bytes as f64 / online as f64,
                )
                .int("cores", setup_parallelism())
                .end()
        }
        _ => String::from("null"),
    };
    let timers_json = phases.map_or_else(|| String::from("null"), |phases| phases_json(&phases));
    let report = Json::default()
        .text("test", scenario.name)
        .raw("config", config)
        .raw("setup", setup_json)
        .num("window_s", seconds)
        .raw("delivery", delivery)
        .raw("latency_ms", latency)
        .raw("views", views_json)
        .raw("rejected_operation", rejected)
        .raw("catch_up", catch_up_json)
        .num("catch_up_limit_ms", CATCH_UP_LIMIT.as_secs_f64() * 1000.0)
        .raw("wire", wire_json)
        .raw("queues", queues)
        .raw("repair", repair.to_json(pending_drops))
        .raw("admissions", admissions)
        .raw("runtime", runtime_json)
        .raw(
            "samples",
            json_array(samples.iter().map(|sample| sample.to_json())),
        )
        .raw("process", process)
        .raw("phase_timers", timers_json)
        .raw("voice", String::from("null"))
        .end();
    let path = report_path(scenario.name, scenario.measure_process);
    if let Some(path) = &path {
        std::fs::write(path, &report).expect("write the G2 report");
    }

    let slow_p95 = latencies
        .slow
        .map_or_else(|| String::from("none"), |slow| format!("{:.1}", slow.p95));
    println!(
        "G2 {}: members={} online={online} rate={}/s window={seconds:.1}s setup={:.1}s \
         workers={worker_threads}",
        scenario.name,
        scenario.members,
        scenario.rate,
        setup.as_secs_f64()
    );
    println!(
        "G2   latency healthy p50={:.1} p95={:.1} p99={:.1} max={:.1} ms (n={}), \
         slow receiver p95={slow_p95} ms, unstamped={}",
        latencies.healthy.p50,
        latencies.healthy.p95,
        latencies.healthy.p99,
        latencies.healthy.max,
        latencies.healthy.count,
        latencies.unstamped
    );
    println!(
        "G2   delivery messages={} undelivered={undelivered} lost={} duplicates={} \
         unexpected={} authority_mismatches={} duplicate_admissions={}",
        sent.len(),
        views.lost,
        views.duplicates,
        views.unexpected,
        views.authority_mismatches,
        latencies.duplicate_admissions
    );
    println!(
        "G2   forged operation rejected={} pending={} admitted={} held={forged_held} shown={}",
        forged.rejected, forged.pending, forged.admitted, views.forged_shown
    );
    for catch_up in &catch_ups {
        println!(
            "G2   catch-up {} peers={} took={:.1}s missing={} bytes={} links_dialed={}",
            catch_up.event,
            catch_up.peers,
            catch_up.took.as_secs_f64(),
            catch_up.missing,
            catch_up.bytes_total,
            catch_up.links_dialed
        );
    }
    println!(
        "G2   wire per peer up={uplink_mean:.0} B/s down={downlink_mean:.0} B/s, links dialed={}",
        dialed_end.saturating_sub(dialed_start)
    );
    println!(
        "G2   repair pending peak={} drops={pending_drops} duplicate admissions ratio={:.3} \
         repairs={} requests={} re-requests after timeout={} given up={} live dropped={} \
         in flight peak={} pulls peak={} pulled={} ops / {} bytes",
        repair.pending_peak,
        repair.duplicate_ratio(),
        repair.opened,
        repair.requests,
        repair.timeouts,
        repair.given_up,
        repair.live_dropped,
        repair.in_flight_peak,
        repair.pulls_peak,
        repair.pulled_operations,
        repair.pulled_bytes
    );
    println!(
        "G2   admissions {} pulled new={pulled_new}, workers busy={workers_busy:.1}s, \
         leaf node-seconds={leaf_node_seconds:.0}",
        ADMISSION_PATHS
            .iter()
            .zip(by_path)
            .map(|(name, count)| format!("{name}={count}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    println!("G2   sessions {}", metrics::session_events());
    if let Some(end) = usage_end {
        println!(
            "G2   process peak rss={:.1} MiB",
            end.peak_rss_bytes as f64 / (1024.0 * 1024.0)
        );
    }
    match &path {
        Some(path) => println!("G2   report {}", path.display()),
        None => println!("G2   no report written (HUB_G2_REPORT_DIR unset)"),
    }

    Outcome {
        name: scenario.name,
        undelivered,
        views,
        duplicate_admissions: latencies.duplicate_admissions,
        forged_admitted: forged.admitted,
        forged_held,
        catch_ups,
    }
}

/// `numerator / denominator`, `0` for no denominator.
fn ratio(numerator: f64, denominator: usize) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator / denominator as f64
    }
}

/// What every online device wrote a second, by kind, and read, over
/// `seconds`: the report's `wire` object, still open for more fields, and
/// the mean uplink and downlink per device.
fn wire_report(wire: &WireSnapshot, online: usize, seconds: f64) -> (Json, f64, f64) {
    let mut totals: WireTallies = Default::default();
    let mut max_uplink = 0_u64;
    for tallies in wire.written.values() {
        for (total, tally) in totals.iter_mut().zip(tallies) {
            total.frames += tally.frames;
            total.bytes += tally.bytes;
        }
        max_uplink = max_uplink.max(tallies_bytes(tallies));
    }
    let per_peer_second = |count: u64| ratio(count as f64, online) / seconds;
    let mut bytes = Json::default();
    let mut frames = Json::default();
    for (kind, total) in WIRE_KINDS.iter().zip(&totals) {
        bytes = bytes.num(kind, per_peer_second(total.bytes));
        frames = frames.num(kind, per_peer_second(total.frames));
    }
    let uplink = per_peer_second(tallies_bytes(&totals));
    let all_frames: u64 = totals.iter().map(|tally| tally.frames).sum();
    let read_total: u64 = wire.read.values().sum();
    let max_downlink = wire.read.values().copied().max().unwrap_or(0);
    let downlink = per_peer_second(read_total);
    let json = Json::default()
        .raw("uplink_bytes_per_peer_s", bytes.num("total", uplink).end())
        .raw(
            "frames_per_peer_s",
            frames.num("total", per_peer_second(all_frames)).end(),
        )
        .num("max_uplink_bytes_per_s", max_uplink as f64 / seconds)
        .num("downlink_bytes_per_peer_s", downlink)
        .num("max_downlink_bytes_per_s", max_downlink as f64 / seconds);
    (json, uplink, downlink)
}

/// The report's `queues` object: the writer queues, pending buffers and
/// gossip state over the window's samples and at its end, and whether each
/// sampled series stayed bounded after warm-up.
fn queues_report(
    samples: &[Sample],
    gossip: &[GossipStateSize],
    pending_end: &[usize],
    pending_drops: u64,
) -> String {
    let series = |field: fn(&Sample) -> f64| samples.iter().map(field).collect::<Vec<f64>>();
    let backlog_growth = growth(&series(|sample| sample.writer_backlog_bytes as f64));
    let pending_growth = growth(&series(|sample| sample.pending_max as f64));
    let gossip_growth = growth(&series(|sample| sample.gossip_bytes_max as f64));
    let growths = [backlog_growth, pending_growth, gossip_growth];
    let bounded = if growths.iter().all(Option::is_some) {
        let within = growths.iter().flatten().all(|grown| *grown <= GROWTH_LIMIT);
        String::from(if within { "true" } else { "false" })
    } else {
        String::from("null")
    };
    let optional = |value: Option<f64>| value.map_or_else(|| String::from("null"), json_number);
    let most = |field: fn(&GossipStateSize) -> usize| gossip.iter().map(field).max().unwrap_or(0);
    let gossip_bytes: Vec<usize> = gossip.iter().map(GossipStateSize::approx_bytes).collect();
    let gossip_json = Json::default()
        .int(
            "state_bytes_max",
            gossip_bytes.iter().copied().max().unwrap_or(0),
        )
        .num(
            "state_bytes_mean",
            ratio(
                gossip_bytes.iter().sum::<usize>() as f64,
                gossip_bytes.len(),
            ),
        )
        .int("seen_max", most(|size| size.seen))
        .int("digests_max", most(|size| size.digests))
        .int("recent_max", most(|size| size.recent))
        .int("topics_max", most(|size| size.topics))
        .int("neighbours_max", most(|size| size.neighbours))
        .int("tracked_max", most(|size| size.tracked_operations))
        .int("timers_max", most(|size| size.timers))
        .end();
    let growth_json = Json::default()
        .raw("writer_backlog", optional(backlog_growth))
        .raw("pending", optional(pending_growth))
        .raw("gossip", optional(gossip_growth))
        .num("limit", GROWTH_LIMIT)
        .raw("bounded", bounded)
        .end();
    let backlog_max = samples
        .iter()
        .map(|sample| sample.writer_backlog_bytes)
        .max()
        .unwrap_or(0);
    let over_soft_max = samples
        .iter()
        .map(|sample| sample.writer_over_soft)
        .max()
        .unwrap_or_default();
    let over_soft_count: u64 = samples.iter().map(|sample| sample.queues_over_soft).sum();
    let over_soft_max_ms = over_soft_max.as_secs_f64() * 1000.0;
    let pending_max = samples
        .iter()
        .map(|sample| sample.pending_max)
        .max()
        .unwrap_or(0);
    let pending_end_max = pending_end.iter().copied().max().unwrap_or(0);
    Json::default()
        .int("writer_backlog_max_bytes", backlog_max)
        .num("writer_over_soft_max_ms", over_soft_max_ms)
        .int("queues_over_soft", over_soft_count)
        .int("pending_max", pending_max)
        .int("pending_end_max", pending_end_max)
        .int("pending_drops", pending_drops)
        .raw("gossip", gossip_json)
        .raw("growth", growth_json)
        .end()
}

/// SYNC-ROBUST SR-A1: what the online members' repairs, pending buffers and
/// admissions did (`super::repair`), summed over them, or at the most of any
/// one for a peak. [`Self::since`] turns the counts into the window's; a
/// peak is the member's since it started.
#[derive(Clone, Copy, Debug, Default)]
struct RepairTally {
    /// The most operations one member's pending buffer held.
    pending_peak: usize,
    /// Hand-offs to admission, and the distinct operations they were.
    admissions_attempted: u64,
    admissions_unique: u64,
    /// Repairs opened, and the `WantOps` frames they sent.
    opened: u64,
    requests: u64,
    /// Requests sent again after one made no progress within its timeout,
    /// and repairs given up.
    timeouts: u64,
    given_up: u64,
    /// Operations admission left to their chain's range for lying too far
    /// past its tip.
    live_dropped: u64,
    /// The most range-repair operations one member had in flight.
    in_flight_peak: u64,
    /// The most topic pulls one member ran at once.
    pulls_peak: usize,
    /// What answers to `WantOps` and topic pulls brought, in operations and
    /// encoded bytes with their channel objects.
    pulled_operations: u64,
    pulled_bytes: u64,
}

impl RepairTally {
    /// What `nodes` did in `room_id` so far.
    fn of(nodes: &[Node], room_id: RoomId) -> Self {
        let mut tally = Self::default();
        for node in nodes {
            let runtime = &node.account.app.scoped_room_runtime;
            let stats = runtime.repairs().stats(room_id);
            let (attempted, unique) = runtime.admission_totals();
            tally.pending_peak = tally.pending_peak.max(runtime.pending_peak(room_id));
            tally.admissions_attempted += attempted;
            tally.admissions_unique += u64::try_from(unique).unwrap_or(u64::MAX);
            tally.opened += stats.opened;
            tally.requests += stats.requests;
            tally.timeouts += stats.timeouts;
            tally.given_up += stats.given_up;
            tally.live_dropped += stats.live_dropped;
            tally.in_flight_peak = tally.in_flight_peak.max(stats.in_flight_peak);
            tally.pulls_peak = tally.pulls_peak.max(stats.pulls_peak);
            tally.pulled_operations += stats.pulled_operations;
            tally.pulled_bytes += stats.pulled_bytes;
        }
        tally
    }

    /// The counts since `start`, the peaks as they stand.
    fn since(self, start: Self) -> Self {
        Self {
            pending_peak: self.pending_peak,
            admissions_attempted: self
                .admissions_attempted
                .saturating_sub(start.admissions_attempted),
            admissions_unique: self
                .admissions_unique
                .saturating_sub(start.admissions_unique),
            opened: self.opened.saturating_sub(start.opened),
            requests: self.requests.saturating_sub(start.requests),
            timeouts: self.timeouts.saturating_sub(start.timeouts),
            given_up: self.given_up.saturating_sub(start.given_up),
            live_dropped: self.live_dropped.saturating_sub(start.live_dropped),
            in_flight_peak: self.in_flight_peak,
            pulls_peak: self.pulls_peak,
            pulled_operations: self
                .pulled_operations
                .saturating_sub(start.pulled_operations),
            pulled_bytes: self.pulled_bytes.saturating_sub(start.pulled_bytes),
        }
    }

    /// Hand-offs to admission per distinct operation handed off.
    fn duplicate_ratio(&self) -> f64 {
        ratio(
            self.admissions_attempted as f64,
            usize::try_from(self.admissions_unique).unwrap_or(usize::MAX),
        )
    }

    /// The report's `repair` object, with the pending buffers' drops.
    fn to_json(self, pending_drops: u64) -> String {
        Json::default()
            .int("pending_peak", self.pending_peak)
            .int("pending_drops", pending_drops)
            .int("admissions_attempted", self.admissions_attempted)
            .int("admissions_unique", self.admissions_unique)
            .num("duplicate_admission_ratio", self.duplicate_ratio())
            .int("repairs_opened", self.opened)
            .int("repair_requests", self.requests)
            .int("re_requests_after_timeout", self.timeouts)
            .int("repairs_given_up", self.given_up)
            .int("live_dropped_far_ahead", self.live_dropped)
            .int("repair_in_flight_peak", self.in_flight_peak)
            .int("pulls_in_flight_peak", self.pulls_peak)
            .int("pulled_operations", self.pulled_operations)
            .int("pulled_bytes", self.pulled_bytes)
            .end()
    }
}

/// Renders one [`metrics::snapshot`] result, keyed by phase name.
fn phases_json(snapshot: &[(&'static str, metrics::PhaseSnapshot)]) -> String {
    snapshot
        .iter()
        .fold(Json::default(), |json, (name, phase)| {
            let phase_json = Json::default()
                .int("calls", phase.calls)
                .int("total_ns", phase.total_nanos)
                .int("max_ns", phase.max_nanos)
                .num("mean_ns", phase.mean_nanos())
                .end();
            json.raw(name, phase_json)
        })
        .end()
}

/// Where the report of test `name` goes: `HUB_G2_REPORT_DIR`, or when
/// `always`, `target/g2/manual`; the directory is created.
fn report_path(name: &str, always: bool) -> Option<PathBuf> {
    let dir = match env_text("HUB_G2_REPORT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None if always => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/g2/manual"),
        None => return None,
    };
    std::fs::create_dir_all(&dir).expect("create the G2 report directory");
    Some(dir.join(format!("{name}.json")))
}

// ---------------------------------------------------------------------
// JSON by hand.
// ---------------------------------------------------------------------

/// One JSON object being written, a field at a time. Keys and text values
/// are identifiers of this module, so nothing is escaped.
#[derive(Default)]
struct Json(Vec<String>);

impl Json {
    fn int(mut self, key: &str, value: impl std::fmt::Display) -> Self {
        self.0.push(format!("\"{key}\":{value}"));
        self
    }

    /// A measure with three decimals; `null` when not finite.
    fn num(self, key: &str, value: f64) -> Self {
        let value = json_number(value);
        self.raw(key, value)
    }

    fn flag(self, key: &str, value: bool) -> Self {
        self.int(key, value)
    }

    fn text(mut self, key: &str, value: &str) -> Self {
        self.0.push(format!("\"{key}\":\"{value}\""));
        self
    }

    /// `json`, already JSON, as the value of `key`.
    fn raw(mut self, key: &str, json: String) -> Self {
        self.0.push(format!("\"{key}\":{json}"));
        self
    }

    fn end(self) -> String {
        format!("{{{}}}", self.0.join(","))
    }
}

/// `value` with three decimals, `null` when not finite.
fn json_number(value: f64) -> String {
    if value.is_finite() {
        format!("{value:.3}")
    } else {
        String::from("null")
    }
}

/// A JSON array of already-JSON `items`.
fn json_array(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

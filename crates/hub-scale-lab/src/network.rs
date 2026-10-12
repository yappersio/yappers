//! Step 2 of the scale lab (`docs/design/proposals/P-SCALE-LAB.md`): many
//! real devices in one process, each running its scoped session runtime
//! (`hub_app::lab_support`) over one `hub_net::MemoryNetwork` with a
//! modelled link delay, measured for the owner's liveness budget (ADR 0056)
//! and for what gossip, presence and sync put on the wire.
//!
//! Every device is a [`LabDevice`] in its own lab dir, a member of every
//! Space of the run through the ordinary invite path; the Spaces' other
//! members are generated and offline. Every device shows the first Space,
//! its first channel open, so every other Space is off screen and keeps
//! fewer sessions.
//!
//! The runs are meant for a paused tokio clock: every time here is virtual,
//! what the protocol's timers, batching and round trips over the modelled
//! links add. CPU cost is step 1's.
//!
//! What a run measures, in order:
//!
//! 1. the session graph forming: a warm-up message in every Space reaching
//!    every device;
//! 2. presence: every device seeing every other device online in the Space
//!    on screen;
//! 3. idle traffic, by frame kind, per device and second;
//! 4. messages in the open channel and the bytes each costs on the wire;
//! 5. a message in every Space off screen;
//! 6. mentions in a Space off screen, until the mentioned device holds the
//!    message, from which its notification comes;
//! 7. member cards one device asks of the others.
//!
//! A DM notification is not measured: DMs travel the account network
//! runtime over real endpoints, which has no in-memory transport.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fmt::{self, Write as _},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_app::{
    HubApp, ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate,
    lab_support::{
        LabAdmissionPaths, LabCounterEvent, LabRotationReason, LabRotationSide, LabSessionRuntime,
        drain_counters_for,
    },
};
use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::{decode_canonical_body, encode_canonical_body},
    domain::ProfileDisplayName,
    frame::{FRAME_HEADER_LEN, FrameHeader},
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scope::derive_room_scope_id,
    room_scoped_session::{ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame},
};
use hub_net::{
    MemoryNetwork, ScopedDialer, ScopedListener,
    scoped_link::{MemoryStreamWrite, MemoryWriteTap},
};
use hub_store::LocalIdentity;
use tokio::time::Instant;

use crate::{
    LabClock, LabContext, LabError, LabResult, device::LabDevice, disk, member, report, space,
};

/// The open-channel gate: the 95th percentile of a message's delivery to
/// the devices viewing its channel.
pub const OPEN_CHANNEL_GATE: Duration = Duration::from_millis(500);

/// How long gossip leaves an announced operation to its grafts before the
/// pull path asks (`GOSSIP_ANNOUNCED_GRACE` in `hub-app`'s
/// `scoped_room/gossip.rs`, kept in step by hand): the graft counters'
/// answer latencies read against it.
pub const GOSSIP_ANNOUNCED_GRACE: Duration = Duration::from_millis(1_500);

/// The hard gate: a message in any Space reaches every member device.
pub const ANY_SPACE_GATE: Duration = Duration::from_secs(10);

/// The mention gate: the mentioned device holds the message.
pub const MENTION_GATE: Duration = Duration::from_secs(2);

/// The presence gate: from the session graph's forming until every device
/// sees every other one online in the Space on screen.
pub const PRESENCE_GATE: Duration = Duration::from_secs(10);

/// How long the session graph may take to form.
const SETTLE_BOUND: Duration = Duration::from_secs(120);

/// How long a measured delivery is waited for; past it the delivery counts
/// as missing, which fails every gate.
const DELIVERY_BOUND: Duration = Duration::from_secs(30);

/// How often deliveries are checked, a store point lookup per device.
const DELIVERY_POLL: Duration = Duration::from_millis(5);

/// How often presence and cards are checked.
const VIEW_POLL: Duration = Duration::from_millis(50);

/// The idle window traffic is counted over.
const IDLE_WINDOW: Duration = Duration::from_secs(60);

/// When every device's profile is set: before anything else it authors.
const PROFILE_SET_AT_MS: u64 = 1_000;

/// Messages sent in the open channel, and mentions sent.
const OPEN_MESSAGES: usize = 6;
const MENTIONS: usize = 3;

/// One multi-device run.
#[derive(Clone, Copy, Debug)]
pub struct NetworkSpec {
    /// Devices running a session runtime, the owner included; at least 2.
    pub online: usize,
    /// Members of every Space, the online devices included.
    pub members: usize,
    /// At least 2: the first on screen, the rest off it.
    pub spaces: usize,
    pub channels: usize,
    pub messages_per_channel: usize,
    /// One-way delay of every link write.
    pub link_delay: Duration,
}

/// One Space of the run and the channel its messages go to.
struct NetSpace {
    room_id: RoomId,
    channel_id: RoomChannelId,
}

/// One online device.
struct NetNode {
    device: LabDevice,
    identity: LocalIdentity,
}

impl NetNode {
    fn app(&self) -> LabResult<&Arc<HubApp>> {
        self.device.app()
    }

    fn account_id(&self) -> AccountId {
        self.device.account_id()
    }
}

/// What a run measured.
pub struct LivenessRun {
    pub label: String,
    pub spec: NetworkSpec,
    /// How long building the stores took, in real time.
    pub build_time: Duration,
    pub measured: Measured,
}

/// The liveness-tail counters of one measured window (P-SCALE-LAB's
/// "Liveness tail investigation", 2026-10-06): grafts, repair answers and
/// session closes, derived from the lab's drained records, as the report's
/// three sections print them.
#[derive(Default, Debug)]
pub struct WindowCounters {
    /// Diagnostic joins only; enqueue accepted never means socket written.
    pub tail_verdict: BTreeMap<&'static str, u64>,
    pub deliveries_near_matched_rotations: u64,
    pub graft_lost_reasons: BTreeMap<&'static str, u64>,
    /// Grafts naming an operation: sent by this window's askers, answered by
    /// its answerers, and folded by the askers that asked, with the answer
    /// latencies those admissions measured.
    pub grafts_sent: u64,
    pub grafts_answered: u64,
    pub graft_answered_operations: u64,
    pub graft_empty_answers: u64,
    pub graft_lookup_misses: u64,
    pub grafts_admitted: u64,
    pub grafts_dropped: u64,
    pub graft_drop_reasons: BTreeMap<&'static str, u64>,
    pub graft_answer_latencies: Vec<Duration>,
    /// Pulled open-channel deliveries, and those whose device sent a graft
    /// for the message that no admission ever answered before the pull.
    pub pulled_deliveries: u64,
    pub pulled_with_graft_unanswered: u64,
    /// Repair answers by their class name.
    pub repair_asks: u64,
    pub repair_asks_below_answerer_floor: u64,
    pub repair_answers: BTreeMap<&'static str, u64>,
    /// How many released open-channel deliveries' waits ended on each class,
    /// or `"no repair"` when no ask named what the delivery missed.
    pub released_waits: BTreeMap<&'static str, u64>,
    /// Session closes by side and reason.
    pub rotations: BTreeMap<(&'static str, &'static str), u64>,
    /// The rotate_sessions and ended_by_peer closes that fired while the
    /// room carried live traffic.
    pub rotations_under_live_traffic: BTreeMap<(&'static str, &'static str), u64>,
}

/// What a run's devices measured once their runtimes ran.
pub struct Measured {
    /// From the runtimes' start until every warm-up reached every device.
    pub settled_after: Duration,
    /// From then until every device saw every other one online; `None`
    /// past [`DELIVERY_BOUND`].
    pub presence_after: Option<Duration>,
    /// Every open-channel delivery, one per message and receiving device.
    pub open_channel: Vec<Option<Duration>>,
    /// How each of `open_channel` came, in the same order: `"pushed"` (an
    /// eager push or a graft's answer), `"released"` from the pending
    /// buffer -- with what it waited for -- or `"pulled"` (anti-entropy or a
    /// repair); `None` when the device's admission broadcast did not name
    /// it.
    pub open_channel_paths: Vec<Option<String>>,
    /// Bounded actual-write metadata joined to observed release; not read-side ingress.
    pub released_frame_traces: Vec<String>,
    /// Every delivery of a message in a Space off screen.
    pub any_space: Vec<Option<Duration>>,
    /// Every mention's delivery to its mentioned device.
    pub mentions: Vec<Option<Duration>>,
    /// Member cards held after asking, of those asked.
    pub cards_held: usize,
    pub cards_asked: usize,
    /// Idle bytes per device and second, by frame kind.
    pub idle_bytes: BTreeMap<String, f64>,
    /// Bytes per device and open-channel message, by frame kind.
    pub message_bytes: BTreeMap<String, f64>,
    /// One open-channel message's operation and channel object, encoded:
    /// what one eager copy of it carries.
    pub message_size: usize,
    /// The session events every device counted while the open-channel
    /// messages travelled: why sessions were dialed and ended, and what
    /// the live path shed.
    pub message_session_events: BTreeMap<String, u64>,
    /// The liveness-tail counters of the same window: grafts, repair
    /// answers and session closes.
    pub message_counters: WindowCounters,
}

impl LivenessRun {
    /// Every gate the run missed; empty when it held them all.
    #[must_use]
    pub fn violations(&self) -> Vec<String> {
        let mut violations = Vec::new();
        let measured = &self.measured;
        match percentile(&measured.open_channel, 0.95) {
            Some(p95) if p95 <= OPEN_CHANNEL_GATE => {}
            p95 => violations.push(format!(
                "open channel: p95 {} over the {OPEN_CHANNEL_GATE:?} gate",
                shown(p95)
            )),
        }
        match worst(&measured.any_space) {
            Some(max) if max <= ANY_SPACE_GATE => {}
            max => violations.push(format!(
                "any Space: max {} over the {ANY_SPACE_GATE:?} hard gate",
                shown(max)
            )),
        }
        match worst(&measured.mentions) {
            Some(max) if max <= MENTION_GATE => {}
            max => violations.push(format!(
                "mention: max {} over the {MENTION_GATE:?} gate",
                shown(max)
            )),
        }
        match measured.presence_after {
            Some(after) if after <= PRESENCE_GATE => {}
            after => violations.push(format!(
                "presence: {} over the {PRESENCE_GATE:?} gate",
                shown(after)
            )),
        }
        violations
    }

    /// The run as markdown.
    #[must_use]
    pub fn markdown(&self) -> String {
        let spec = &self.spec;
        let measured = &self.measured;
        let mut text = format!(
            "# {}\n\n{} devices online of {} members per Space, {} Spaces of {} channels and \
             {} messages each, {:?} one-way link delay; stores built in {:.1} s. Times are \
             virtual (a paused tokio clock): what timers, batching and round trips add.\n\n",
            self.label,
            spec.online,
            spec.members,
            spec.spaces,
            spec.channels,
            spec.messages_per_channel,
            spec.link_delay,
            self.build_time.as_secs_f64()
        );
        text.push_str(
            "| measure | deliveries | p50 | p95 | max | gate |\n|---|---|---|---|---|---|\n",
        );
        for (name, samples, gate) in [
            (
                "open-channel message",
                &measured.open_channel,
                "p95 <= 500 ms",
            ),
            (
                "message in a Space off screen",
                &measured.any_space,
                "max <= 10 s, hard",
            ),
            ("mention", &measured.mentions, "max <= 2 s"),
        ] {
            let _ = writeln!(
                text,
                "| {name} | {} | {} | {} | {} | {gate} |",
                samples.len(),
                shown(percentile(samples, 0.5)),
                shown(percentile(samples, 0.95)),
                shown(worst(samples))
            );
        }
        let _ = writeln!(
            text,
            "| presence of every online member | 1 | | | {} | <= 10 s |",
            shown(measured.presence_after)
        );
        let _ = writeln!(
            text,
            "\nSession graph formed {:.1} s after the runtimes started. Member cards held \
             after asking: {} of {}.",
            measured.settled_after.as_secs_f64(),
            measured.cards_held,
            measured.cards_asked
        );
        let mut by_path: BTreeMap<&str, usize> = BTreeMap::new();
        for path in &measured.open_channel_paths {
            let kind = path
                .as_deref()
                .and_then(|path| path.split(' ').next())
                .unwrap_or("unseen");
            *by_path.entry(kind).or_default() += 1;
        }
        let counted: Vec<String> = by_path
            .iter()
            .map(|(path, count)| format!("{path} {count}"))
            .collect();
        let _ = writeln!(
            text,
            "
Open-channel deliveries by path: {}. One message with its object is {} bytes,              so its GossipPush bytes above are {:.1} copies per device.",
            counted.join(", "),
            measured.message_size,
            measured
                .message_bytes
                .get("GossipPush")
                .copied()
                .unwrap_or(0.0)
                / measured.message_size.max(1) as f64
        );
        let slow: Vec<String> = measured
            .open_channel
            .iter()
            .zip(&measured.open_channel_paths)
            .filter(|(delivery, _)| delivery.is_none_or(|time| time > OPEN_CHANNEL_GATE))
            .map(|(delivery, path)| {
                format!(
                    "{} {}",
                    shown(*delivery),
                    path.as_deref().unwrap_or("unseen")
                )
            })
            .collect();
        let events: Vec<String> = measured
            .message_session_events
            .iter()
            .map(|(name, count)| format!("{name} {count}"))
            .collect();
        let _ = writeln!(
            text,
            "Session events while the open-channel messages travelled, every device: {}.",
            if events.is_empty() {
                "none".to_owned()
            } else {
                events.join(", ")
            }
        );
        for trace in &measured.released_frame_traces {
            let _ = writeln!(text, "Released dependency frame trace: {trace}");
        }
        if self.label.contains("counters") {
            let _ = writeln!(
                text,
                "Counter probe includes a separate two-device old-cache room after measured deliveries, with real GossipPrune/graft/grace/WantOps repair."
            );
        }
        let counters = &measured.message_counters;
        let _ = writeln!(
            text,
            "\nTail verdict (enqueue accepted; admission times observed at the lab watcher):\n| Evidence | Count |\n|---|---:|"
        );
        for row in TAIL_ROWS {
            let _ = writeln!(
                text,
                "| {row} | {} |",
                counters.tail_verdict.get(row).copied().unwrap_or(0)
            );
        }
        let _ = writeln!(
            text,
            "Deliveries observed within 1.5 s after a matched live rotation: {}",
            counters.deliveries_near_matched_rotations
        );
        let _ = writeln!(
            text,
            "Graft silent-drop reasons: {:?}",
            counters.graft_lost_reasons
        );
        let _ = writeln!(
            text,
            "Graft lookup misses without proven held scope mismatch: {}",
            counters.graft_lookup_misses
        );
        let mut latencies = counters.graft_answer_latencies.clone();
        let _ = writeln!(
            text,
            "Grafts naming an operation, the same window: {} sent, {} answered, {} admitted; \
             answer latency p50 {} and p95 {} against the {} ms grace; {} of {} pulled deliveries \
             waited the grace with their graft unanswered.",
            counters.grafts_sent,
            counters.grafts_answered,
            counters.grafts_admitted,
            shown(percentile_of(&mut latencies, 0.5)),
            shown(percentile_of(&mut latencies, 0.95)),
            GOSSIP_ANNOUNCED_GRACE.as_millis(),
            counters.pulled_with_graft_unanswered,
            counters.pulled_deliveries
        );
        let _ = writeln!(
            text,
            "Graft response operations: {}; empty attempts: {}.",
            counters.graft_answered_operations, counters.graft_empty_answers
        );
        let _ = writeln!(
            text,
            "Graft outcomes: admitted {}, dropped {}, drop reasons {:?}.",
            counters.grafts_admitted, counters.grafts_dropped, counters.graft_drop_reasons
        );
        let _ = writeln!(
            text,
            "Repair asks: {}; matched asks below the answerer's floor: {}.",
            counters.repair_asks, counters.repair_asks_below_answerer_floor
        );
        let repair_classes = ["ids-returned", "empty", "not-held-floor", "timeout"];
        let counts_of = |map: &BTreeMap<&'static str, u64>| {
            repair_classes
                .iter()
                .map(|class| format!("{class} {}", map.get(class).copied().unwrap_or(0)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = writeln!(
            text,
            "Repair answers, the same window: {} (not-held-floor: asks below the answerer's \
             floor); released deliveries' waits ended on: {}, no repair {}.",
            counts_of(&counters.repair_answers),
            counts_of(&counters.released_waits),
            counters
                .released_waits
                .get("no repair")
                .copied()
                .unwrap_or(0)
        );
        let rotations = |side: LabRotationSide, reason: LabRotationReason| {
            counters
                .rotations
                .get(&(side.name(), reason.name()))
                .copied()
                .unwrap_or(0)
        };
        let under_traffic = |side: LabRotationSide, reason: LabRotationReason| {
            counters
                .rotations_under_live_traffic
                .get(&(side.name(), reason.name()))
                .copied()
                .unwrap_or(0)
        };
        let other: u64 = counters
            .rotations
            .iter()
            .filter(|((side, reason), _)| {
                !matches!(
                    (*side, *reason),
                    ("local", "rotate_sessions") | ("peer", "ended_by_peer") | ("local", "idle")
                )
            })
            .map(|(_, count)| *count)
            .sum();
        let _ = writeln!(
            text,
            "Rotations, the same window: local rotate_sessions {} ({} under live traffic), peer \
             ended_by_peer {} ({} under live traffic), local idle {}, {} other closes.",
            rotations(LabRotationSide::Local, LabRotationReason::RotateSessions),
            under_traffic(LabRotationSide::Local, LabRotationReason::RotateSessions),
            rotations(LabRotationSide::Peer, LabRotationReason::EndedByPeer),
            under_traffic(LabRotationSide::Peer, LabRotationReason::EndedByPeer),
            rotations(LabRotationSide::Local, LabRotationReason::Idle),
            other
        );
        if !slow.is_empty() {
            let _ = writeln!(
                text,
                "Open-channel deliveries over the gate: {}.",
                slow.join(", ")
            );
        }
        for (title, bytes) in [
            (
                "Idle traffic, bytes per device and second",
                &measured.idle_bytes,
            ),
            (
                "Traffic per open-channel message, bytes per device",
                &measured.message_bytes,
            ),
        ] {
            let _ = writeln!(text, "\n{title}:\n\n| frame kind | bytes |\n|---|---|");
            for (kind, value) in bytes {
                let _ = writeln!(text, "| {kind} | {value:.1} |");
            }
            let total: f64 = bytes.values().sum();
            let _ = writeln!(text, "| total | {total:.1} |");
        }
        let violations = self.violations();
        if violations.is_empty() {
            text.push_str("\nEvery gate held.\n");
        } else {
            let _ = writeln!(text, "\nMissed: {}.", violations.join("; "));
        }
        let _ = writeln!(
            text,
            "\nPeak lab disk in this process: {:.1} MiB.",
            disk::peak_bytes() as f64 / (1024.0 * 1024.0)
        );
        text
    }

    /// Prints the run and writes it to `target/scale-lab/<name>.md`.
    pub fn write(&self, name: &str) -> LabResult<std::path::PathBuf> {
        report::write_markdown(name, &self.markdown())
    }
}

/// The `p` percentile, nearest rank; a missing delivery ranks last, and
/// makes the result `None` when it is the one picked.
fn percentile(samples: &[Option<Duration>], p: f64) -> Option<Duration> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted: Vec<Option<Duration>> = samples.to_vec();
    sorted.sort_by_key(|sample| sample.unwrap_or(Duration::MAX));
    let rank = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[rank.min(sorted.len() - 1)]
}

/// The slowest delivery; `None` when any is missing or there is none.
fn worst(samples: &[Option<Duration>]) -> Option<Duration> {
    samples
        .iter()
        .copied()
        .collect::<Option<Vec<Duration>>>()?
        .into_iter()
        .max()
}

/// The `p` percentile of `samples`, nearest rank, sorting them; `None` when
/// there is none. The counter latencies' own percentile, none ever missing.
fn percentile_of(samples: &mut Vec<Duration>, p: f64) -> Option<Duration> {
    if samples.is_empty() {
        return None;
    }
    samples.sort();
    let rank = (((samples.len() - 1) as f64) * p).round() as usize;
    Some(samples[rank.min(samples.len() - 1)])
}

/// Derives one window's [`WindowCounters`] from the lab's drained records,
/// the window's pulled deliveries and the missing operations its released
/// ones waited for: which grafts went unanswered to the pull, which class
/// each released wait ended on, and how rotations split by side and reason.
fn count_window(
    records: Vec<LabCounterEvent>,
    pulled: &[(AccountId, RoomOperationId)],
    released: &[(AccountId, Vec<RoomOperationId>)],
) -> WindowCounters {
    // Per device and operation: whether a graft of it was sent in the
    // window, and whether an admission answered one since the last sent.
    let mut grafts: HashMap<(AccountId, RoomOperationId), (bool, bool)> = HashMap::new();
    let mut counters = WindowCounters::default();
    let mut repair_asks = HashMap::new();
    for record in &records {
        match record {
            LabCounterEvent::GraftSent {
                device, operation, ..
            } => {
                counters.grafts_sent += 1;
                grafts.insert((*device, *operation), (true, false));
            }
            LabCounterEvent::GraftAnswered {
                operations,
                skipped_lookup_miss,
                ..
            } => {
                counters.graft_lookup_misses += u64::from(*skipped_lookup_miss);
                counters.grafts_answered += u64::from(*operations > 0);
                counters.graft_answered_operations += u64::from(*operations);
                counters.graft_empty_answers += u64::from(*operations == 0);
            }
            LabCounterEvent::GraftAnswerAdmitted {
                device,
                operation,
                latency,
                admitted,
                dropped,
                drop_reason,
                ..
            } => {
                counters.grafts_admitted += u64::from(*admitted);
                counters.grafts_dropped += u64::from(*dropped);
                if let Some(reason) = drop_reason {
                    *counters.graft_drop_reasons.entry(reason).or_default() += u64::from(*dropped);
                }
                counters.graft_answer_latencies.push(*latency);
                match grafts.entry((*device, *operation)) {
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        entry.get_mut().1 = true;
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert((false, true));
                    }
                }
            }
            LabCounterEvent::RepairAsked {
                device,
                room,
                peer,
                operation,
                from,
                to,
                ..
            } => {
                counters.repair_asks += 1;
                repair_asks.insert((*device, *room, *peer, *operation), (*from, *to));
            }
            LabCounterEvent::RepairAnswered {
                device,
                room,
                peer,
                operation,
                class,
                ..
            } => {
                if let Some((from, to)) = repair_asks.remove(&(*device, *room, *peer, *operation)) {
                    if matches!(class, hub_app::lab_support::LabRepairAnswer::NotHeldFloor)
                        && to > from
                    {
                        counters.repair_asks_below_answerer_floor += 1;
                    }
                }
                *counters.repair_answers.entry(class.name()).or_default() += 1;
            }
            LabCounterEvent::GraftLost { reason, .. } => {
                *counters.graft_lost_reasons.entry(reason).or_default() += 1;
            }
            LabCounterEvent::ForwardHeldBack { .. }
            | LabCounterEvent::RepairServed { .. }
            | LabCounterEvent::OperationIngress { .. }
            | LabCounterEvent::PendingBuffered { .. }
            | LabCounterEvent::OperationCommitted { .. } => {}
            LabCounterEvent::Rotation {
                side,
                reason,
                carried_live_traffic,
                ..
            } => {
                *counters
                    .rotations
                    .entry((side.name(), reason.name()))
                    .or_default() += 1;
                if *carried_live_traffic
                    && matches!(
                        reason,
                        LabRotationReason::RotateSessions | LabRotationReason::EndedByPeer
                    )
                {
                    *counters
                        .rotations_under_live_traffic
                        .entry((side.name(), reason.name()))
                        .or_default() += 1;
                }
            }
        }
    }
    for (device, operation) in pulled {
        counters.pulled_deliveries += 1;
        if grafts
            .get(&(*device, *operation))
            .is_some_and(|(sent, answered)| *sent && !*answered)
        {
            counters.pulled_with_graft_unanswered += 1;
        }
    }
    for (device, missing) in released {
        // The last answer naming what the delivery missed is the class its
        // wait ended on; records keep their order.
        let class = records
            .iter()
            .rev()
            .find_map(|record| match record {
                LabCounterEvent::RepairAnswered {
                    device: answered_device,
                    operation,
                    class,
                    ..
                } if answered_device == device && missing.contains(operation) => Some(class.name()),
                _ => None,
            })
            .unwrap_or("no repair");
        *counters.released_waits.entry(class).or_default() += 1;
    }
    counters
}

const TAIL_ROWS: [&str; 7] = [
    "H1-scope: pulled, zero accepted frames, scope skip",
    "H1-lost: graft without answer",
    "H1-transit: accepted frames without push admission",
    "H2-chain: missing kind-7 operation itself waited",
    "H2-heldback: missing operation held back",
    "H2-answer: held requested operation, zero accepted operations",
    "H3-rotation: matched closes under live traffic",
];

/// Joins immutable observations. Each graft attempt and rotation close is matched
/// at most once; account/peer/operation and time prevent unrelated node joins.
fn count_tail(
    counters: &mut WindowCounters,
    records: &[LabCounterEvent],
    pulled: &[(AccountId, RoomOperationId)],
    released: &[(AccountId, Vec<RoomOperationId>)],
    link_delay: Duration,
    admissions: &[(AccountId, RoomOperationId, &'static str, std::time::Instant)],
    chains: &BTreeSet<(AccountId, RoomOperationId)>,
) {
    for row in TAIL_ROWS {
        counters.tail_verdict.insert(row, 0);
    }
    let mut used_answers = BTreeSet::new();
    let mut attempts = BTreeSet::new();
    for record in records {
        let LabCounterEvent::GraftSent {
            device,
            to,
            operation,
            at,
            ..
        } = record
        else {
            continue;
        };
        if !attempts.insert((*device, *to, *operation, *at)) {
            continue;
        }
        let answer = records.iter().enumerate().find(|(index, record)| {
            !used_answers.contains(index)
                && matches!(
                    record,
                    LabCounterEvent::GraftAnswered {
                        device: responder,
                        to: asker,
                        operation: Some(id),
                        at: answered,
                        ..
                    } if responder == to
                        && asker == device
                        && id == operation
                        && answered >= at
                )
        });
        if let Some((
            index,
            LabCounterEvent::GraftAnswered {
                frames,
                skipped_no_scope,
                at: answered,
                ..
            },
        )) = answer
        {
            used_answers.insert(index);
            if *frames == 0 && *skipped_no_scope > 0 && pulled.contains(&(*device, *operation)) {
                *counters.tail_verdict.get_mut(TAIL_ROWS[0]).unwrap() += 1;
            }
            if *frames > 0
                && !records.iter().any(|event| {
                    matches!(
                        event,
                        LabCounterEvent::GraftAnswerAdmitted {
                            device: receiver,
                            from,
                            operation: id,
                            admitted,
                            at,
                            ..
                        } if receiver == device
                            && from == to
                            && id == operation
                            && *admitted > 0
                            && at >= answered
                    )
                })
            {
                *counters.tail_verdict.get_mut(TAIL_ROWS[2]).unwrap() += 1;
            }
        } else {
            *counters.tail_verdict.get_mut(TAIL_ROWS[1]).unwrap() += 1;
        }
    }
    for (device, missing) in released {
        if missing.iter().any(|id| chains.contains(&(*device, *id))) {
            *counters.tail_verdict.get_mut(TAIL_ROWS[3]).unwrap() += 1;
        }
        if records.iter().any(|event| {
            matches!(
                event,
                LabCounterEvent::ForwardHeldBack { operation, .. } if missing.contains(operation)
            )
        }) {
            *counters.tail_verdict.get_mut(TAIL_ROWS[4]).unwrap() += 1;
        }
    }
    for record in records {
        if let LabCounterEvent::RepairServed {
            asked, held, sent, ..
        } = record
        {
            if sent.is_empty() && asked.iter().any(|id| held.contains(id)) {
                *counters.tail_verdict.get_mut(TAIL_ROWS[5]).unwrap() += 1;
            }
        }
    }
    let mut used_peers = BTreeSet::new();
    let mut matched = Vec::new();
    for record in records {
        let LabCounterEvent::Rotation {
            device,
            peer: Some(peer),
            room,
            side: LabRotationSide::Local,
            reason: LabRotationReason::RotateSessions,
            carried_live_traffic,
            at,
        } = record
        else {
            continue;
        };
        if let Some((index, _)) = records.iter().enumerate().find(|(index, record)| {
            !used_peers.contains(index)
                && matches!(
                    record,
                    LabCounterEvent::Rotation {
                        device: remote,
                        peer: Some(local),
                        room: other_room,
                        side: LabRotationSide::Peer,
                        reason: LabRotationReason::EndedByPeer,
                        at: ended,
                        ..
                    } if remote == peer
                        && local == device
                        && other_room == room
                        && ended >= at
                        && ended.duration_since(*at) <= link_delay.saturating_mul(2)
                )
        }) {
            used_peers.insert(index);
            if *carried_live_traffic {
                *counters.tail_verdict.get_mut(TAIL_ROWS[6]).unwrap() += 1;
                matched.push((*device, *peer, *at));
            }
        }
    }
    let affected: BTreeSet<_> = admissions
        .iter()
        .filter(|(device, _, _, observed)| {
            matched.iter().any(|(local, peer, at)| {
                (device == local || device == peer)
                    && observed >= at
                    && observed.duration_since(*at) <= Duration::from_millis(1500)
            })
        })
        .map(|(device, id, _, _)| (*device, *id))
        .collect();
    counters.deliveries_near_matched_rotations = affected.len() as u64;
}

fn shown(sample: Option<Duration>) -> String {
    sample.map_or_else(
        || "missing".to_owned(),
        |duration| format!("{:.0} ms", duration.as_secs_f64() * 1_000.0),
    )
}

/// Runs `spec` once: builds the stores, starts every device's runtime, and
/// measures. The runtimes are stopped, whatever happened, before the
/// stores close; only then is an error returned.
pub async fn liveness(label: &str, spec: NetworkSpec) -> LabResult<LivenessRun> {
    liveness_inner(label, spec, false).await
}

/// The same real multi-device network, with one deliberate nonempty graft request.
pub async fn liveness_counter_probe(label: &str, spec: NetworkSpec) -> LabResult<LivenessRun> {
    liveness_inner(label, spec, true).await
}

async fn liveness_inner(
    label: &str,
    spec: NetworkSpec,
    graft_probe: bool,
) -> LabResult<LivenessRun> {
    if spec.online < 2 || spec.members < spec.online || spec.spaces < 2 || spec.channels < 1 {
        return Err(LabError::new(
            "a network run needs 2 devices, 2 Spaces and a channel",
        ));
    }
    let build_start = std::time::Instant::now();
    let clock = LabClock::following_wall();
    let nodes = build_nodes(label, spec.online)?;
    let spaces = (0..spec.spaces)
        .map(|index| build_space(&clock, &nodes, spec, index))
        .collect::<LabResult<Vec<_>>>()?;
    let build_time = build_start.elapsed();
    disk::sample_peak();

    let wire = WireCount::default();
    wire.begin_presence_trace(spaces[0].room_id);
    let network = MemoryNetwork::new()
        .with_link_delay(spec.link_delay)
        .with_write_tap(wire.tap());
    let mut runtimes = Vec::with_capacity(nodes.len());
    for node in &nodes {
        let endpoint = node.identity.iroh_endpoint_id();
        runtimes.push(LabSessionRuntime::spawn(
            Arc::clone(node.app()?),
            node.identity,
            Arc::clone(node.device.signing()),
            network.dialer(endpoint) as Arc<dyn ScopedDialer>,
            network.listen(endpoint, ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        ));
    }
    let run = Run {
        link_delay: spec.link_delay,
        clock: &clock,
        nodes: &nodes,
        spaces: &spaces,
        runtimes: &runtimes,
        wire: &wire,
    };
    let measured = run.measure(graft_probe).await;
    let mut clean = true;
    for runtime in runtimes {
        clean &= runtime.shutdown().await;
    }
    drop(network);
    let measured = measured?;
    if !clean {
        return Err(LabError::new("a session runtime did not stop cleanly"));
    }
    Ok(LivenessRun {
        label: label.to_owned(),
        spec,
        build_time,
        measured,
    })
}

/// Creates the online devices, each with a profile: a device without one
/// has no member card to send.
fn build_nodes(label: &str, online: usize) -> LabResult<Vec<NetNode>> {
    (0..online)
        .map(|index| {
            let device = LabDevice::create(&format!("{label}-node{index}"))?;
            let app = device.app()?;
            let display_name =
                ProfileDisplayName::new(format!("Lab node {index}")).lab("a lab display name")?;
            app.profile_authoring()
                .set(
                    device.signing(),
                    ProfileUpdate {
                        display_name,
                        about: None,
                        status: None,
                        avatar: ProfileAvatarUpdate::Keep,
                        banner: ProfileBannerUpdate::Keep,
                    },
                    PROFILE_SET_AT_MS,
                )
                .lab("set a lab device's profile")?;
            app.rebuild_account_view(device.account_id())
                .lab("rebuild a lab device's account view")?;
            let identity = app
                .store()
                .local_identity()
                .lab("read a device's identity")?
                .ok_or_else(|| LabError::new("a lab device without an identity"))?;
            Ok(NetNode { device, identity })
        })
        .collect()
}

/// Space `index` of the run: the first device creates it, every other
/// device joins it, then the generated members; the first device authors
/// the channels and their history, and every device imports it all.
fn build_space(
    clock: &LabClock,
    nodes: &[NetNode],
    spec: NetworkSpec,
    index: usize,
) -> LabResult<NetSpace> {
    let owner = &nodes[0].device;
    let (room_id, mut authorities) =
        space::create_space(clock, owner, &format!("Lab Space {index}"))?;
    for node in &nodes[1..] {
        space::join_device(clock, owner, &node.device, room_id, &mut authorities)?;
    }
    let generated = member::pool(spec.members - spec.online)?;
    space::join_generated(clock, owner, room_id, &generated, &mut authorities)?;
    let channels = space::author_channels(
        clock,
        owner,
        room_id,
        spec.channels,
        spec.messages_per_channel,
    )?;
    for node in &nodes[1..] {
        node.device.register(&authorities)?;
        let app = node.app()?;
        space::import(app, room_id, space::missing(owner.app()?, app, room_id)?)?;
    }
    Ok(NetSpace {
        room_id,
        channel_id: channels[0],
    })
}

/// A started run's parts.
struct Run<'run> {
    link_delay: Duration,
    clock: &'run LabClock,
    nodes: &'run [NetNode],
    spaces: &'run [NetSpace],
    runtimes: &'run [LabSessionRuntime],
    wire: &'run WireCount,
}

impl Run<'_> {
    /// Every measurement, in the order the module doc lists them.
    async fn measure(&self, graft_probe: bool) -> LabResult<Measured> {
        let on_screen = &self.spaces[0];
        for node in self.nodes {
            node.app()?
                .scoped_rooms()
                .set_on_screen(Some(on_screen.room_id), Some(on_screen.channel_id))
                .lab("put the first Space on screen")?;
        }
        let started = Instant::now();
        for space in self.spaces {
            let (_, deliveries) = self.deliver(space, 0, "warm-up", SETTLE_BOUND).await?;
            if deliveries.iter().any(Option::is_none) {
                return Err(LabError::new(format!(
                    "the session graph did not reach every device within {SETTLE_BOUND:?}"
                )));
            }
        }
        let settled_after = started.elapsed();
        let presence_after = self.presence(on_screen.room_id).await?;
        self.wire.end_presence_trace();

        self.wire.start();
        tokio::time::sleep(IDLE_WINDOW).await;
        let idle_bytes = per_device(
            self.wire.stop(),
            self.nodes.len(),
            IDLE_WINDOW.as_secs_f64(),
        );

        let mut watches = self
            .nodes
            .iter()
            .map(|node| Ok(LabAdmissionPaths::watch(node.app()?, on_screen.room_id)))
            .collect::<LabResult<Vec<_>>>()?;
        let events_before = session_events();
        // The liveness-tail counters' baseline: everything before this window
        // is not the window's.
        let counter_devices = self.nodes.iter().map(|node| node.account_id()).collect();
        drain_counters_for(&counter_devices);
        self.wire.start();
        let mut open_channel = Vec::new();
        let mut sent = Vec::new();
        for index in 0..OPEN_MESSAGES {
            let sender = 1 + index % (self.nodes.len() - 1);
            let text = format!("open channel {index}");
            let (operation_id, deliveries) = self
                .deliver(on_screen, sender, &text, DELIVERY_BOUND)
                .await?;
            open_channel.extend(deliveries);
            sent.push((sender, operation_id));
        }
        let message_size = match sent.first() {
            Some((sender, operation_id)) => {
                wire_size(self.nodes[*sender].app()?, on_screen, *operation_id)?
            }
            None => 0,
        };
        let message_bytes = per_device(self.wire.stop(), self.nodes.len(), OPEN_MESSAGES as f64);
        let frame_traces = self.wire.frame_traces();
        let message_session_events: BTreeMap<String, u64> = session_events()
            .into_iter()
            .map(|(name, count)| {
                let before = events_before.get(&name).copied().unwrap_or(0);
                (name, count.saturating_sub(before))
            })
            .filter(|(_, count)| *count > 0)
            .collect();
        let mut probe_records = Vec::new();
        if graft_probe {
            // The warm-up predates presence/idle/measurement and can leave the
            // 90-second duplicate-verdict window. Such an already-held push is
            // intentionally silent. Probe the newest measured signed operation
            // so the fixture requires a real nonempty answer and verdict.
            let (author_index, operation) = sent
                .last()
                .copied()
                .ok_or_else(|| LabError::new("missing measured probe operation"))?;
            // Ask the actual author, which necessarily holds the signed body and its object.
            let peer = self.nodes[author_index].account_id();
            let mut selected = None;
            for (index, node) in self
                .nodes
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != author_index)
            {
                let app = node.app()?;
                let scope = scope_of(app, on_screen.room_id, operation)?;
                let signed = app
                    .store()
                    .room_scoped_durable_operation(scope, operation)
                    .lab("read the probe's actual signed operation")?
                    .ok_or_else(|| LabError::new("probe operation not held"))?;
                let topic = hub_core::room_scoped_session::derive_room_scoped_gossip_topic(
                    &signed.unsigned.id_body.scope,
                )
                .lab("derive probe topic")?
                .ok_or_else(|| LabError::new("probe topic unavailable"))?;
                if hub_app::lab_support::graft_probe_peers(app, on_screen.room_id, topic)
                    .lab("find probe peer")?
                    .contains(&peer)
                    && hub_app::lab_support::request_graft_probe_confirmed(
                        app,
                        on_screen.room_id,
                        topic,
                        peer,
                        operation,
                    )
                    .await
                    .lab("confirm actual graft writer")?
                {
                    selected = Some((index, topic));
                    break;
                }
            }
            let (asker_index, _topic) =
                selected.ok_or_else(|| LabError::new("no readable session to probe author"))?;
            // The selected candidate already queued one real control frame.
            // A rotating/closed writer is tried on another node before this
            // verdict timer begins; no synthetic answer or verdict is recorded.
            let until = Instant::now() + DELIVERY_BOUND;
            loop {
                probe_records.extend(drain_counters_for(&counter_devices));
                if probe_records.iter().any(|event| {
                    matches!(
                        event,
                        LabCounterEvent::GraftAnswerAdmitted {
                            device,
                            operation: found,
                            admitted,
                            dropped,
                            ..
                        } if *device == self.nodes[asker_index].account_id()
                            && *found == operation
                            && admitted + dropped > 0
                    )
                }) {
                    break;
                }
                if Instant::now() >= until {
                    let relevant: Vec<_> = probe_records
                        .iter()
                        .filter(|event| match event {
                            LabCounterEvent::GraftSent {
                                operation: found, ..
                            }
                            | LabCounterEvent::GraftAnswerAdmitted {
                                operation: found, ..
                            } => *found == operation,
                            LabCounterEvent::GraftAnswered {
                                operation: found, ..
                            }
                            | LabCounterEvent::GraftLost {
                                operation: found, ..
                            } => *found == Some(operation),
                            _ => false,
                        })
                        .rev()
                        .take(16)
                        .collect();
                    return Err(LabError::new(format!(
                        "nonempty graft probe received no verdict; bounded actual trace: {relevant:?}"
                    )));
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        if graft_probe {
            self.controlled_repair_probe(&mut probe_records, &counter_devices)
                .await?;
        }
        let mut window_records = probe_records;
        window_records.extend(drain_counters_for(&counter_devices));
        // In the order of `open_channel`: by message, then by receiving device.
        let paths: Vec<HashMap<RoomOperationId, (&'static str, std::time::Instant)>> = watches
            .iter_mut()
            .map(|watch| {
                watch
                    .drain()
                    .into_iter()
                    .map(|(id, path, at)| (id, (path, at)))
                    .collect()
            })
            .collect();
        let mut open_channel_paths = Vec::with_capacity(open_channel.len());
        let mut released_frame_traces = Vec::new();
        for (sender, operation_id) in &sent {
            for (node, held) in paths.iter().enumerate() {
                if node == *sender {
                    continue;
                }
                let app = self.nodes[node].app()?;
                if let Some(("released", observed)) = held.get(operation_id) {
                    let sender_app = self.nodes[*sender].app()?;
                    let previous = scope_of(sender_app, on_screen.room_id, *operation_id)
                        .ok()
                        .and_then(|scope| {
                            sender_app
                                .store()
                                .room_scoped_durable_operation(scope, *operation_id)
                                .ok()
                                .flatten()
                        })
                        .and_then(|op| op.unsigned.id_body.previous_operation_id);
                    released_frame_traces.push(dependency_frame_trace(
                        &frame_traces,
                        self.nodes[node].identity.iroh_endpoint_id(),
                        *operation_id,
                        previous,
                        *observed,
                        &window_records,
                        self.nodes[node].account_id(),
                    ));
                }
                let path = match held.get(operation_id).map(|(path, _)| *path) {
                    Some("released") => Some(format!(
                        "released ({})",
                        self.waited_for(app, on_screen, *sender, *operation_id, held)?
                    )),
                    path => path.map(str::to_owned),
                };
                open_channel_paths.push(path);
            }
        }
        // The liveness-tail counters' joins: which device pulled or released
        // which message, and what each released one was missing.
        let mut pulled = Vec::new();
        let mut released = Vec::new();
        for (sender, operation_id) in &sent {
            for (node, held) in paths.iter().enumerate() {
                if node == *sender {
                    continue;
                }
                let account = self.nodes[node].account_id();
                match held.get(operation_id).map(|(path, _)| *path) {
                    Some("pulled") => pulled.push((account, *operation_id)),
                    Some("released") => {
                        let app = self.nodes[node].app()?;
                        let missing = LabAdmissionPaths::pending_reason(app, *operation_id)
                            .map(|(_, missing)| missing)
                            .unwrap_or_default();
                        released.push((account, missing));
                    }
                    _ => {}
                }
            }
        }
        let mut message_counters = count_window(window_records.clone(), &pulled, &released);
        let sent_window = &sent;
        let observations: Vec<_> = paths
            .iter()
            .enumerate()
            .flat_map(|(node, held)| {
                let device = self.nodes[node].account_id();
                held.iter()
                    .filter(move |(id, _)| {
                        sent_window
                            .iter()
                            .any(|(sender, operation)| *sender != node && operation == *id)
                    })
                    .map(move |(id, (path, at))| (device, *id, *path, *at))
            })
            .collect();
        let mut chains = BTreeSet::new();
        for (device, missing) in &released {
            let Some(node) = self.nodes.iter().find(|node| node.account_id() == *device) else {
                continue;
            };
            let app = node.app()?;
            for id in missing {
                let kind = scope_of(app, on_screen.room_id, *id)
                    .ok()
                    .and_then(|scope| {
                        app.store()
                            .room_scoped_durable_operation(scope, *id)
                            .ok()
                            .flatten()
                    })
                    .map(|op| op.unsigned.id_body.operation_kind.code());
                if kind == Some(7) && LabAdmissionPaths::pending_reason(app, *id).is_some() {
                    chains.insert((*device, *id));
                }
            }
        }
        count_tail(
            &mut message_counters,
            &window_records,
            &pulled,
            &released,
            self.link_delay,
            &observations,
            &chains,
        );

        let mut any_space = Vec::new();
        for (index, space) in self.spaces.iter().enumerate().skip(1) {
            let sender = index % self.nodes.len();
            let text = format!("off screen {index}");
            self.wire.start();
            let (operation, deliveries) =
                self.deliver(space, sender, &text, DELIVERY_BOUND).await?;
            let _unmeasured_bytes = self.wire.stop();
            if deliveries
                .iter()
                .any(|delivery| delivery.is_none_or(|latency| latency > ANY_SPACE_GATE))
            {
                // Only diagnose after the immutable measured result is fixed.
                // Neither this query nor late arrivals extend or repair its gate.
                self.diagnose_offscreen_failure(space, sender, operation, &deliveries)
                    .await?;
            }
            any_space.extend(deliveries);
        }

        let mut mentions = Vec::new();
        for index in 0..MENTIONS {
            let target = self.nodes.len() - 1 - index % (self.nodes.len() - 1);
            mentions.push(self.mention(&self.spaces[1], 0, target).await?);
        }

        let (cards_held, cards_asked) = self.cards(on_screen.room_id).await?;
        Ok(Measured {
            settled_after,
            presence_after,
            open_channel,
            open_channel_paths,
            released_frame_traces,
            any_space,
            mentions,
            cards_held,
            cards_asked,
            idle_bytes,
            message_bytes,
            message_size,
            message_session_events,
            message_counters,
        })
    }

    async fn diagnose_offscreen_failure(
        &self,
        space: &NetSpace,
        sender: usize,
        operation: RoomOperationId,
        deliveries: &[Option<Duration>],
    ) -> LabResult<()> {
        let receivers: Vec<_> = (0..self.nodes.len())
            .filter(|index| *index != sender)
            .collect();
        let failed: Vec<_> = receivers
            .into_iter()
            .zip(deliveries)
            .filter(|(_, latency)| latency.is_none_or(|latency| latency > ANY_SPACE_GATE))
            .map(|(index, latency)| (index, *latency))
            .collect();
        let traces: Vec<_> = self
            .wire
            .frame_traces()
            .into_iter()
            .filter(|trace| trace.operation == operation)
            .take(32)
            .collect();
        eprintln!(
            "offscreen failure: room={:?}, operation={operation:?}, sender={sender}, failed={failed:?}; written frames (not received/admitted)={traces:?}",
            space.room_id
        );
        for index in std::iter::once(sender)
            .chain(failed.iter().map(|(index, _)| *index))
            .take(16)
        {
            let node = &self.nodes[index];
            let pending = LabAdmissionPaths::pending_reason(node.app()?, operation);
            let runtime = &self.runtimes[index];
            let state = tokio::time::timeout(Duration::from_millis(100), async {
                (
                    runtime.connected_peers(space.room_id).await,
                    runtime.session_budget_snapshot().await,
                    runtime.room_session_priority(space.room_id).await,
                )
            })
            .await;
            eprintln!(
                "offscreen endpoint: index={index}, account={:?}, endpoint={:?}, pending={pending:?}, actual runtime state={state:?}",
                node.account_id(),
                node.identity.iroh_endpoint_id()
            );
        }
        Ok(())
    }

    /// A two-device old-cache control fixture after measured deliveries. Frames
    /// and repair admissions are real; only this room emulates a pre-F1 build.
    async fn controlled_repair_probe(
        &self,
        records: &mut Vec<LabCounterEvent>,
        devices: &BTreeSet<AccountId>,
    ) -> LabResult<()> {
        let receiver = &self.nodes[0];
        let responder = &self.nodes[1];
        let (room, mut authorities) =
            space::create_space(self.clock, &receiver.device, "Controlled repair probe")?;
        space::join_device(
            self.clock,
            &receiver.device,
            &responder.device,
            room,
            &mut authorities,
        )?;
        let channels = space::author_channels(self.clock, &receiver.device, room, 1, 1)?;
        let channel = channels[0];
        responder.device.register(&authorities)?;
        space::import(
            responder.app()?,
            room,
            space::missing(receiver.app()?, responder.app()?, room)?,
        )?;
        let topic = derive_room_scope_id(&hub_core::room_scope::RoomScopeIdBody {
            version: hub_core::wire::WireVersion::new(),
            kind: hub_core::room_scope::RoomScopeKind::CHANNEL_AUTHORITY,
            room_id: room,
            channel_id: Some(channel),
            subject_account_id: None,
            authority_grant_id: None,
        })
        .lab("repair probe topic")?;
        let until = Instant::now() + DELIVERY_BOUND;
        loop {
            if hub_app::lab_support::graft_probe_peers(receiver.app()?, room, topic)
                .lab("probe receiver routes")?
                .contains(&responder.account_id())
                && hub_app::lab_support::graft_probe_peers(responder.app()?, room, topic)
                    .lab("probe responder routes")?
                    .contains(&receiver.account_id())
            {
                break;
            }
            if Instant::now() >= until {
                return Err(LabError::new("controlled repair sessions did not register"));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        hub_app::lab_support::configure_old_cache_repair_probe(responder.app()?, room)
            .lab("configure controlled old cache")?;
        if !hub_app::lab_support::request_prune_probe(
            receiver.app()?,
            room,
            topic,
            responder.account_id(),
        )
        .lab("send real probe prune")?
        {
            return Err(LabError::new("controlled prune queue full"));
        }
        while !hub_app::lab_support::repair_probe_received_prune(
            responder.app()?,
            room,
            topic,
            receiver.account_id(),
        )
        .lab("observe actual remote prune")?
        {
            if Instant::now() >= until {
                return Err(LabError::new("controlled peer never received prune"));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let message = responder
            .app()?
            .scoped_rooms()
            .send_text(
                responder.device.signing(),
                room,
                channel,
                "controlled missing-operation repair",
                self.clock.now(),
            )
            .lab("author actual repair probe")?
            .operation_id;
        let scope = scope_of(responder.app()?, room, message)?;
        loop {
            records.extend(drain_counters_for(devices));
            let asked = records.iter().any(|event| {
                matches!(
                    event,
                    LabCounterEvent::RepairAsked {
                        device,
                        room: asked_room,
                        operation,
                        ..
                    } if *device == receiver.account_id()
                        && *asked_room == room
                        && *operation == message
                )
            });
            let answered = records.iter().any(|event| {
                matches!(
                    event,
                    LabCounterEvent::RepairAnswered {
                        device,
                        room: answered_room,
                        class: hub_app::lab_support::LabRepairAnswer::IdsReturned,
                        ..
                    } if *device == receiver.account_id() && *answered_room == room
                )
            });
            if asked && answered && holds(receiver.app()?, scope, message)? {
                break;
            }
            if Instant::now() >= until {
                return Err(LabError::new(
                    "controlled missing-operation repair did not finish",
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(())
    }

    /// What `operation_id`, which `sender` sent in `space`, waited for on
    /// `app` before its release: each operation it was missing, by its kind
    /// on the sender and whether it is the message's previous one, or the
    /// pending reason when it missed none.
    fn waited_for(
        &self,
        app: &HubApp,
        space: &NetSpace,
        sender: usize,
        operation_id: RoomOperationId,
        observations: &HashMap<RoomOperationId, (&'static str, std::time::Instant)>,
    ) -> LabResult<String> {
        let Some((reason, missing)) = LabAdmissionPaths::pending_reason(app, operation_id) else {
            return Ok("reason unseen".to_owned());
        };
        if missing.is_empty() {
            return Ok(reason);
        }
        let sender_app = self.nodes[sender].app()?;
        let message = scope_of(sender_app, space.room_id, operation_id)
            .ok()
            .and_then(|scope_id| {
                sender_app
                    .store()
                    .room_scoped_durable_operation(scope_id, operation_id)
                    .ok()
                    .flatten()
            });
        let previous = message
            .as_ref()
            .and_then(|message| message.unsigned.id_body.previous_operation_id);
        let mut parts = Vec::with_capacity(missing.len());
        for missing_id in missing {
            let kind = scope_of(sender_app, space.room_id, missing_id)
                .ok()
                .and_then(|scope_id| {
                    sender_app
                        .store()
                        .room_scoped_durable_operation(scope_id, missing_id)
                        .ok()
                        .flatten()
                })
                .map_or_else(
                    || "not held by the sender".to_owned(),
                    |operation| format!("{:?}", operation.unsigned.id_body.operation_kind),
                );
            let relation = if Some(missing_id) == previous {
                "its previous"
            } else {
                "a reference"
            };
            let own_pending = LabAdmissionPaths::pending_reason(app, missing_id)
                .map(|(reason, ids)| format!("{reason}, missing {ids:?}"))
                .unwrap_or_else(|| "none observed".to_owned());
            let own_path = observations
                .get(&missing_id)
                .map(|(path, at)| {
                    let relative = observations
                        .get(&operation_id)
                        .map(|(_, delivered)| delivered.saturating_duration_since(*at));
                    format!("{path}, observed {:?} before release", relative)
                })
                .unwrap_or_else(|| "admission unobserved".to_owned());
            parts.push(format!(
                "missing {relation}, {kind}; own admission {own_path}; own pending {own_pending}"
            ));
        }
        Ok(parts.join("; "))
    }

    /// Device `sender` sends `text` in `space`'s first channel; returns the
    /// message's operation and its delivery to every other device, in device
    /// order, `None` past `bound`.
    async fn deliver(
        &self,
        space: &NetSpace,
        sender: usize,
        text: &str,
        bound: Duration,
    ) -> LabResult<(RoomOperationId, Vec<Option<Duration>>)> {
        let (scope_id, operation_id, sent_at) = self.send(space, sender, text)?;
        let receivers: Vec<usize> = (0..self.nodes.len())
            .filter(|node| *node != sender)
            .collect();
        let deliveries = self
            .arrivals(&receivers, scope_id, operation_id, sent_at, bound)
            .await?;
        Ok((operation_id, deliveries))
    }

    /// Device `sender` mentions device `target` in a message in `space`'s
    /// first channel; returns the message's delivery to `target`.
    async fn mention(
        &self,
        space: &NetSpace,
        sender: usize,
        target: usize,
    ) -> LabResult<Option<Duration>> {
        let (scope_id, operation_id, sent_at) = self.send(space, sender, "a mention")?;
        self.nodes[sender]
            .app()?
            .scoped_rooms()
            .notify_mentions(
                space.room_id,
                space.channel_id,
                operation_id,
                &[self.nodes[target].account_id()],
            )
            .lab("send mention notices")?;
        let arrivals = self
            .arrivals(&[target], scope_id, operation_id, sent_at, DELIVERY_BOUND)
            .await?;
        Ok(arrivals.into_iter().next().flatten())
    }

    /// Sends `text`; returns the message's scope, its operation and when
    /// the send returned.
    fn send(
        &self,
        space: &NetSpace,
        sender: usize,
        text: &str,
    ) -> LabResult<(RoomScopeId, RoomOperationId, Instant)> {
        let node = &self.nodes[sender];
        let app = node.app()?;
        let sent = app
            .scoped_rooms()
            .send_text(
                node.device.signing(),
                space.room_id,
                space.channel_id,
                text,
                self.clock.now(),
            )
            .lab("send a measured message")?;
        let sent_at = Instant::now();
        let scope_id = scope_of(app, space.room_id, sent.operation_id)?;
        Ok((scope_id, sent.operation_id, sent_at))
    }

    /// When each device of `receivers` came to hold `operation_id`, from
    /// `sent_at`, checked every [`DELIVERY_POLL`] until `bound`.
    async fn arrivals(
        &self,
        receivers: &[usize],
        scope_id: RoomScopeId,
        operation_id: RoomOperationId,
        sent_at: Instant,
        bound: Duration,
    ) -> LabResult<Vec<Option<Duration>>> {
        let mut arrived: Vec<Option<Duration>> = vec![None; receivers.len()];
        loop {
            for (slot, receiver) in arrived.iter_mut().zip(receivers) {
                if slot.is_none() && holds(self.nodes[*receiver].app()?, scope_id, operation_id)? {
                    *slot = Some(sent_at.elapsed());
                }
            }
            if arrived.iter().all(Option::is_some) || sent_at.elapsed() >= bound {
                return Ok(arrived);
            }
            tokio::time::sleep(DELIVERY_POLL).await;
        }
    }

    /// How long until every device sees every other device online in
    /// `room_id`; `None` past [`DELIVERY_BOUND`].
    async fn presence(&self, room_id: RoomId) -> LabResult<Option<Duration>> {
        let start = Instant::now();
        let accounts: BTreeSet<AccountId> = self.nodes.iter().map(NetNode::account_id).collect();
        loop {
            let mut all = true;
            for node in self.nodes {
                let online: BTreeSet<AccountId> = node
                    .app()?
                    .scoped_rooms()
                    .space_presence(room_id)
                    .lab("read a Space's presence")?
                    .into_iter()
                    .filter(|member| member.online)
                    .map(|member| member.account_id)
                    .collect();
                let own = node.account_id();
                if !accounts
                    .iter()
                    .all(|account| *account == own || online.contains(account))
                {
                    all = false;
                    break;
                }
            }
            if all {
                return Ok(Some(start.elapsed()));
            }
            if start.elapsed() >= DELIVERY_BOUND {
                self.diagnose_presence_failure(room_id, start.elapsed())
                    .await;
                return Ok(None);
            }
            tokio::time::sleep(VIEW_POLL).await;
        }
    }

    async fn diagnose_presence_failure(&self, room_id: RoomId, elapsed: Duration) {
        let accounts: BTreeSet<_> = self.nodes.iter().map(NetNode::account_id).collect();
        let mut missing = Vec::new();
        for (receiver, node) in self.nodes.iter().enumerate() {
            if missing.len() == 16 {
                break;
            }
            let rows = match node.app().and_then(|app| {
                app.scoped_rooms()
                    .space_presence(room_id)
                    .lab("presence failure rows")
            }) {
                Ok(rows) => rows,
                Err(error) => {
                    eprintln!(
                        "presence diagnostic query failed: receiver={receiver}, error={error}"
                    );
                    continue;
                }
            };
            for peer in &accounts {
                if *peer == node.account_id() {
                    continue;
                }
                let row = rows.iter().find(|row| row.account_id == *peer).copied();
                if row.is_none_or(|row| !row.online) && missing.len() < 16 {
                    missing.push((receiver, *peer, row));
                }
            }
        }
        let (traces, evictions) = self.wire.presence_traces();
        eprintln!(
            "presence-window process-wide event delta (parallel tests may contribute; diagnostic only)={:?}",
            self.wire.presence_event_delta()
        );
        eprintln!(
            "presence failure: room={room_id:?}, immutable measured result=None, elapsed={elapsed:?}; actual missing-pair rows={missing:?}; signed wire retention evictions={evictions}"
        );
        for (receiver, peer, row) in missing {
            let node = &self.nodes[receiver];
            eprintln!(
                "presence cumulative pair: receiver={receiver}, author={peer:?}; {}",
                self.wire
                    .presence_pair_summary(node.identity.iroh_endpoint_id(), peer)
            );
            let written: Vec<_> = traces
                .iter()
                .filter(|trace| {
                    trace.reader == node.identity.iroh_endpoint_id() && trace.account == peer
                })
                .map(PresenceWireTrace::summary)
                .collect();
            let connected = tokio::time::timeout(
                Duration::from_millis(100),
                self.runtimes[receiver].connected_peers(room_id),
            )
            .await;
            eprintln!(
                "presence pair: receiver={receiver}, peer={peer:?}, projected current member={}, actual online={}, actual last_seen_ms={:?}, actual connected peers={connected:?}; signed wire writes (not accepted/online evidence)={written:?}",
                row.is_some(),
                row.is_some_and(|row| row.online),
                row.and_then(|row| row.last_seen_ms)
            );
        }
    }

    /// The first device asks the cards of every other device in `room_id`;
    /// returns how many it holds within [`DELIVERY_BOUND`], and how many it
    /// asked.
    async fn cards(&self, room_id: RoomId) -> LabResult<(usize, usize)> {
        let asker = self.nodes[0].app()?;
        let accounts: Vec<AccountId> = self.nodes[1..].iter().map(NetNode::account_id).collect();
        asker
            .scoped_rooms()
            .request_member_cards(room_id, &accounts)
            .lab("ask for member cards")?;
        let start = Instant::now();
        loop {
            let held = asker
                .store()
                .room_scoped_member_cards(room_id, &accounts)
                .lab("read member cards")?
                .len();
            if held >= accounts.len() || start.elapsed() >= DELIVERY_BOUND {
                return Ok((held, accounts.len()));
            }
            tokio::time::sleep(VIEW_POLL).await;
        }
    }
}

/// Every session event the process counted so far, by name.
fn session_events() -> BTreeMap<String, u64> {
    LabAdmissionPaths::session_events()
        .split(' ')
        .filter_map(|pair| {
            let (name, count) = pair.split_once('=')?;
            Some((name.to_owned(), count.parse().ok()?))
        })
        .collect()
}

/// `operation_id`'s encoded size in `space` on `app`, with its channel
/// object's ciphertext: what one eager copy carries, give or take a frame.
fn wire_size(app: &HubApp, space: &NetSpace, operation_id: RoomOperationId) -> LabResult<usize> {
    let scope_id = scope_of(app, space.room_id, operation_id)?;
    let operation = app
        .store()
        .room_scoped_durable_operation(scope_id, operation_id)
        .lab("read a sent message")?
        .ok_or_else(|| LabError::new("a sent message is gone"))?;
    let mut size = encode_canonical_body(&operation)
        .lab("encode a sent message")?
        .len();
    let publication =
        decode_scoped_channel_publication(&operation).lab("decode a message publication")?;
    let object_id = derive_channel_object_commitment_digest(&publication.commitment)
        .lab("derive a message object id")?;
    if let Some(object) = app
        .store()
        .room_scoped_object(object_id)
        .lab("read a message object")?
    {
        size += object.ciphertext.len();
    }
    Ok(size)
}

/// The scope of `room_id` in `app`'s store holding `operation_id`.
fn scope_of(
    app: &HubApp,
    room_id: RoomId,
    operation_id: RoomOperationId,
) -> LabResult<RoomScopeId> {
    for scope in app
        .store()
        .room_scoped_known_scopes(room_id)
        .lab("list the room's scopes")?
    {
        let scope_id = derive_room_scope_id(&scope).lab("derive a scope id")?;
        if holds(app, scope_id, operation_id)? {
            return Ok(scope_id);
        }
    }
    Err(LabError::new(
        "a sent message is in none of its room's scopes",
    ))
}

fn holds(app: &HubApp, scope_id: RoomScopeId, operation_id: RoomOperationId) -> LabResult<bool> {
    Ok(app
        .store()
        .room_scoped_durable_operation(scope_id, operation_id)
        .lab("look an operation up")?
        .is_some())
}

/// `bytes` per frame kind, every device's together, as bytes per device
/// and `unit`.
fn per_device(bytes: BTreeMap<String, u64>, devices: usize, unit: f64) -> BTreeMap<String, f64> {
    let divisor = (devices as f64 * unit).max(f64::MIN_POSITIVE);
    bytes
        .into_iter()
        .map(|(kind, total)| (kind, total as f64 / divisor))
        .collect()
}

/// One stream direction's position in its frames: a header naming the
/// body's length, then the body, which decodes as a session frame.
#[derive(Default)]
struct StreamCursor {
    header: Vec<u8>,
    body: Vec<u8>,
    body_left: Option<usize>,
    /// Set once a header does not decode; nothing after it is counted.
    lost: bool,
}

impl StreamCursor {
    /// Feeds the next `bytes` written on the stream, calling `frame` with
    /// every frame they complete: its body and its whole length.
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
                    self.header.clear();
                    self.body.clear();
                    self.body_left = Some(usize::try_from(header.body_len()).unwrap_or(usize::MAX));
                }
                Some(left) => {
                    let take = left.min(bytes.len());
                    self.body.extend_from_slice(&bytes[..take]);
                    bytes = &bytes[take..];
                    self.body_left = Some(left - take);
                }
            }
            if self.body_left == Some(0) {
                frame(&self.body, FRAME_HEADER_LEN + self.body.len());
                self.body_left = None;
            }
        }
    }
}

/// Written-byte completion is observable here; actual recv/decode/admission
/// and pending entry are not. Never label this timestamp received_at.
#[derive(Clone, Debug)]
struct OperationFrameTrace {
    writer: IrohEndpointId,
    reader: IrohEndpointId,
    operation: RoomOperationId,
    previous: Option<RoomOperationId>,
    subtype: &'static str,
    frame: &'static str,
    written_at: std::time::Instant,
}
const OPERATION_FRAME_TRACE_CAP: usize = 65_536;
fn record_operation_frame_traces(
    traces: &mut VecDeque<OperationFrameTrace>,
    frame: &RoomScopedFrame,
    writer: IrohEndpointId,
    reader: IrohEndpointId,
    at: std::time::Instant,
) {
    use hub_core::room_scoped_session::RoomScopedFrameKind;
    let (operations, kind): (Vec<_>, _) = match &frame.kind {
        RoomScopedFrameKind::OpsPush { ops, .. } => (ops.as_slice().iter().collect(), "OpsPush"),
        RoomScopedFrameKind::GossipPush { entries, .. } => (
            entries
                .as_slice()
                .iter()
                .map(|entry| &entry.operation)
                .collect(),
            "GossipPush",
        ),
        _ => return,
    };
    for operation in operations {
        let subtype = hub_core::room_scoped_writer::room_scoped_writer_action_kind(operation)
            .ok()
            .map_or("not-writer-control-or-undecoded", |kind| {
                match kind.code() {
                    1 => "OPENED",
                    2 => "ROLLED",
                    3 => "REPAIRED",
                    4 => "KEYS_SEALED",
                    5 => "ANCHORED",
                    6 => "KEYS_SEALED_V2",
                    _ => "unknown",
                }
            });
        if traces.len() >= OPERATION_FRAME_TRACE_CAP {
            traces.pop_front();
        }
        traces.push_back(OperationFrameTrace {
            writer,
            reader,
            operation: operation.unsigned.operation_id,
            previous: operation.unsigned.id_body.previous_operation_id,
            subtype,
            frame: kind,
            written_at: at,
        });
    }
}
fn short_id(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn short_operation(id: Option<RoomOperationId>) -> String {
    id.map(|id| short_id(id.as_bytes()))
        .unwrap_or_else(|| "none".to_owned())
}
fn dependency_frame_trace(
    traces: &[OperationFrameTrace],
    reader: IrohEndpointId,
    operation: RoomOperationId,
    previous: Option<RoomOperationId>,
    released_observed: std::time::Instant,
    records: &[LabCounterEvent],
    device: AccountId,
) -> String {
    let first = |id| {
        traces
            .iter()
            .filter(|trace| trace.reader == reader && trace.operation == id)
            .min_by_key(|trace| trace.written_at)
    };
    let message = first(operation);
    let predecessor = previous.and_then(first);
    let interval = |trace: &OperationFrameTrace| {
        released_observed
            .checked_duration_since(trace.written_at)
            .map(|time| format!("{} ms", time.as_millis()))
            .unwrap_or_else(|| "invalid observation order".to_owned())
    };
    let show = |trace: Option<&OperationFrameTrace>| {
        trace
            .map(|trace| {
                format!(
                    "{} {}->{}, subtype {}, previous {}, write_complete_to_release_observed {}",
                    trace.frame,
                    short_id(trace.writer.as_bytes()),
                    short_id(trace.reader.as_bytes()),
                    trace.subtype,
                    short_operation(trace.previous),
                    interval(trace)
                )
            })
            .unwrap_or_else(|| "frame not observed".to_owned())
    };
    let relative = match (message, predecessor) {
        (Some(message), Some(predecessor)) => {
            if let Some(after) = predecessor
                .written_at
                .checked_duration_since(message.written_at)
            {
                format!(
                    "predecessor write completed {} ms after message",
                    after.as_millis()
                )
            } else {
                format!(
                    "predecessor write completed {} ms before message",
                    message
                        .written_at
                        .duration_since(predecessor.written_at)
                        .as_millis()
                )
            }
        }
        _ => "write order unobserved".to_owned(),
    };
    format!(
        "op {}, predecessor {}; message [{}]; predecessor [{}]; {}; {}",
        short_id(operation.as_bytes()),
        short_operation(previous),
        show(message),
        show(predecessor),
        relative,
        verified_dependency_trace(records, device, operation, previous)
    )
}

fn verified_dependency_trace(
    records: &[LabCounterEvent],
    device: AccountId,
    operation: RoomOperationId,
    previous: Option<RoomOperationId>,
) -> String {
    let ingress = |id| {
        records
            .iter()
            .filter_map(|event| match event {
                LabCounterEvent::OperationIngress {
                    device: receiver,
                    operation,
                    from,
                    subtype,
                    previous,
                    previous_held,
                    frame,
                    at,
                } if *receiver == device && *operation == id => {
                    Some((*at, *from, *subtype, *previous, *previous_held, *frame))
                }
                _ => None,
            })
            .min_by_key(|record| record.0)
    };
    let committed = |id| {
        records
            .iter()
            .filter_map(|event| match event {
                LabCounterEvent::OperationCommitted {
                    device: receiver,
                    operation,
                    path,
                    at,
                } if *receiver == device && *operation == id => Some((*at, *path)),
                _ => None,
            })
            .min_by_key(|record| record.0)
    };
    let pending = records
        .iter()
        .filter_map(|event| match event {
            LabCounterEvent::PendingBuffered {
                device: receiver,
                operation: id,
                missing,
                at,
            } if *receiver == device && *id == operation => Some((*at, missing)),
            _ => None,
        })
        .min_by_key(|record| record.0);
    let interval = |first: Option<std::time::Instant>, last: Option<std::time::Instant>| {
        first
            .zip(last)
            .and_then(|(first, last)| last.checked_duration_since(first))
            .map(|duration| format!("{} ms", duration.as_millis()))
            .unwrap_or_else(|| "unobserved".to_owned())
    };
    let arrived = ingress(operation);
    let prior_arrived = previous.and_then(ingress);
    let prior_committed = previous.and_then(committed);
    let released = committed(operation);
    let ingress_order = match (arrived, prior_arrived) {
        (Some(message), Some(previous)) => {
            if let Some(after) = previous.0.checked_duration_since(message.0) {
                format!("{} ms after message", after.as_millis())
            } else {
                format!(
                    "{} ms before message",
                    message.0.duration_since(previous.0).as_millis()
                )
            }
        }
        _ => "unobserved".to_owned(),
    };
    let show = |value: Option<(
        std::time::Instant,
        AccountId,
        &'static str,
        Option<RoomOperationId>,
        Option<bool>,
        &'static str,
    )>| {
        value
            .map(|(_, from, subtype, previous, held, frame)| {
                format!(
                    "from {}, {}, {}, previous {}, previous_held {:?}",
                    short_id(from.as_bytes()),
                    frame,
                    subtype,
                    short_operation(previous),
                    held
                )
            })
            .unwrap_or_else(|| "unobserved".to_owned())
    };
    format!(
        "authenticated decoded ingress [{}]; predecessor ingress [{}]; predecessor_ingress_order {}; message_ingress_to_verified_commit {}; ingress_to_pending_buffer {}; pending_to_verified_commit {}; predecessor_ingress_to_verified_commit {}; predecessor_commit_to_message_commit {}; commit paths {:?}/{:?}; pending missing {:?}",
        show(arrived),
        show(prior_arrived),
        ingress_order,
        interval(arrived.map(|value| value.0), released.map(|value| value.0)),
        interval(arrived.map(|value| value.0), pending.map(|value| value.0)),
        interval(pending.map(|value| value.0), released.map(|value| value.0)),
        interval(
            prior_arrived.map(|value| value.0),
            prior_committed.map(|value| value.0)
        ),
        interval(
            prior_committed.map(|value| value.0),
            released.map(|value| value.0)
        ),
        prior_committed.map(|value| value.1),
        released.map(|value| value.1),
        pending.map(|value| value
            .1
            .iter()
            .map(|id| short_id(id.as_bytes()))
            .collect::<Vec<_>>())
    )
}

#[derive(Default)]
struct WireState {
    cursors: HashMap<(u64, u64, IrohEndpointId), StreamCursor>,
    counting: bool,
    bytes: BTreeMap<String, u64>,
    frame_traces: VecDeque<OperationFrameTrace>,
    presence_room: Option<RoomId>,
    presence_traces: VecDeque<PresenceWireTrace>,
    presence_evictions: u64,
    // Cumulative per-reader/author evidence survives frame-ring evictions.
    presence_pairs: BTreeMap<(IrohEndpointId, AccountId), PresencePairSummary>,
    presence_pairs_overflow: u64,
    presence_event_baseline: BTreeMap<String, u64>,
}

#[derive(Clone)]
struct PresencePairSummary {
    count: u64,
    first: PresenceWireTrace,
    last: PresenceWireTrace,
}

#[derive(Clone)]
struct PresenceWireTrace {
    writer: IrohEndpointId,
    reader: IrohEndpointId,
    account: AccountId,
    device: hub_core::ids::DeviceId,
    generation: u32,
    sequence: u64,
    created_at_ms: u64,
    expiry_ms: u64,
    renewal_ms: u64,
    flags: u8,
    written_at: std::time::Instant,
}
impl PresenceWireTrace {
    fn summary(&self) -> String {
        format!(
            "{:?}->{:?}, account={:?}, device={:?}, generation={}, sequence={}, created_at_ms={}, expiry_ms={}, renewal_ms={}, flags={}, write_completed_at={:?}",
            self.writer,
            self.reader,
            self.account,
            self.device,
            self.generation,
            self.sequence,
            self.created_at_ms,
            self.expiry_ms,
            self.renewal_ms,
            self.flags,
            self.written_at
        )
    }
}
fn record_presence_frame(
    traces: &mut VecDeque<PresenceWireTrace>,
    evictions: &mut u64,
    pairs: &mut BTreeMap<(IrohEndpointId, AccountId), PresencePairSummary>,
    overflow: &mut u64,
    room: RoomId,
    frame: &RoomScopedFrame,
    writer: IrohEndpointId,
    reader: IrohEndpointId,
) {
    let mut record = |state: &hub_core::presence_state::SignedPresenceState| {
        let unsigned = &state.unsigned;
        if unsigned.room_id != room {
            return;
        }
        if traces.len() == 128 {
            traces.pop_front();
            *evictions = evictions.saturating_add(1);
        }
        let trace = PresenceWireTrace {
            writer,
            reader,
            account: unsigned.account_id,
            device: unsigned.device_id,
            generation: unsigned.device_generation,
            sequence: unsigned.sequence,
            created_at_ms: unsigned.created_at_ms,
            expiry_ms: unsigned.expiry_ms(),
            renewal_ms: unsigned.renewal_ms(),
            flags: unsigned.flags.bits(),
            written_at: Instant::now().into_std(),
        };
        let key = (reader, unsigned.account_id);
        if let Some(pair) = pairs.get_mut(&key) {
            pair.count = pair.count.saturating_add(1);
            pair.last = trace.clone();
        } else if pairs.len() < 4096 {
            pairs.insert(
                key,
                PresencePairSummary {
                    count: 1,
                    first: trace.clone(),
                    last: trace.clone(),
                },
            );
        } else {
            *overflow = overflow.saturating_add(1);
        }
        traces.push_back(trace);
    };
    match &frame.kind {
        hub_core::room_scoped_session::RoomScopedFrameKind::PresenceState { states, .. } => {
            for state in states.as_slice() {
                record(state);
            }
        }
        hub_core::room_scoped_session::RoomScopedFrameKind::PresencePush { entries, .. } => {
            for entry in entries.as_slice() {
                record(&entry.state);
            }
        }
        _ => {}
    }
}

/// Counts what every device writes over a [`MemoryNetwork`], by frame
/// kind, through its write tap. A link's first stream carries the
/// handshake, every later one a sync loop's session frames.
#[derive(Clone, Default)]
struct WireCount {
    state: Arc<Mutex<WireState>>,
}

impl WireCount {
    fn tap(&self) -> MemoryWriteTap {
        let count = self.clone();
        Arc::new(move |write: MemoryStreamWrite<'_>| count.observe(&write))
    }

    fn observe(&self, write: &MemoryStreamWrite<'_>) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *guard;
        let counting = state.counting;
        let totals = &mut state.bytes;
        let frame_traces = &mut state.frame_traces;
        let presence_room = state.presence_room;
        let presence_traces = &mut state.presence_traces;
        let presence_evictions = &mut state.presence_evictions;
        let presence_pairs = &mut state.presence_pairs;
        let presence_pairs_overflow = &mut state.presence_pairs_overflow;
        let cursor = state
            .cursors
            .entry((write.link, write.stream, write.writer))
            .or_default();
        cursor.feed(write.bytes, |body, frame_len| {
            if !counting && presence_room.is_none() {
                return;
            }
            let kind = if write.stream == 0 {
                "Handshake".to_owned()
            } else {
                frame_kind(body)
            };
            if counting {
                *totals.entry(kind).or_default() += frame_len as u64;
            }
            if write.stream != 0 {
                if let Ok(frame) = decode_canonical_body::<RoomScopedFrame>(body) {
                    if counting {
                        record_operation_frame_traces(
                            frame_traces,
                            &frame,
                            write.writer,
                            write.reader,
                            Instant::now().into_std(),
                        );
                    }
                    if let Some(room) = presence_room {
                        record_presence_frame(
                            presence_traces,
                            presence_evictions,
                            presence_pairs,
                            presence_pairs_overflow,
                            room,
                            &frame,
                            write.writer,
                            write.reader,
                        );
                    }
                }
            }
        });
    }

    fn begin_presence_trace(&self, room: RoomId) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.presence_room = Some(room);
        state.presence_pairs.clear();
        state.presence_pairs_overflow = 0;
        state.presence_traces.clear();
        state.presence_evictions = 0;
        state.presence_event_baseline = session_events();
    }
    fn presence_pair_summary(&self, reader: IrohEndpointId, author: AccountId) -> String {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match state.presence_pairs.get(&(reader, author)) {
            Some(pair) => format!(
                "signed writes={}, first=[{}], last=[{}], inventory overflow={}",
                pair.count,
                pair.first.summary(),
                pair.last.summary(),
                state.presence_pairs_overflow
            ),
            None => format!(
                "no retained cumulative pair entry; inventory overflow={}",
                state.presence_pairs_overflow
            ),
        }
    }

    fn presence_event_delta(&self) -> BTreeMap<String, u64> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        session_events()
            .into_iter()
            .filter_map(|(event, total)| {
                let delta = total.saturating_sub(
                    state
                        .presence_event_baseline
                        .get(&event)
                        .copied()
                        .unwrap_or(0),
                );
                (delta > 0).then_some((event, delta))
            })
            .collect()
    }

    fn end_presence_trace(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .presence_room = None;
    }
    fn presence_traces(&self) -> (Vec<PresenceWireTrace>, u64) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (
            state.presence_traces.iter().cloned().collect(),
            state.presence_evictions,
        )
    }

    fn start(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.bytes.clear();
        state.frame_traces.clear();
        state.counting = true;
    }

    fn frame_traces(&self) -> Vec<OperationFrameTrace> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .frame_traces
            .iter()
            .cloned()
            .collect()
    }

    /// Stops counting; what every device wrote since [`Self::start`].
    fn stop(&self) -> BTreeMap<String, u64> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.counting = false;
        std::mem::take(&mut state.bytes)
    }
}

/// A session frame's kind: its variant's name.
fn frame_kind(body: &[u8]) -> String {
    let Ok(frame) = decode_canonical_body::<RoomScopedFrame>(body) else {
        return "Undecoded".to_owned();
    };
    let mut name = VariantName(String::new());
    let _ = write!(name, "{:?}", frame.kind);
    name.0
}

/// Keeps what a `Debug` output writes up to its first character that no
/// name holds, and stops it there: a variant's name without its fields.
struct VariantName(String);

impl fmt::Write for VariantName {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for character in text.chars() {
            if !(character.is_ascii_alphanumeric() || character == '_') {
                return Err(fmt::Error);
            }
            self.0.push(character);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use hub_app::lab_support::LabRepairAnswer;

    #[test]
    fn a_variant_name_stops_at_its_fields() {
        #[derive(Debug)]
        enum Kind {
            Heads { _count: u8 },
            Ping,
        }
        let mut name = VariantName(String::new());
        let _ = write!(name, "{:?}", Kind::Heads { _count: 3 });
        assert_eq!(name.0, "Heads");
        let mut name = VariantName(String::new());
        let _ = write!(name, "{:?}", Kind::Ping);
        assert_eq!(name.0, "Ping");
    }

    #[test]
    fn a_percentile_ranks_a_missing_delivery_last() {
        let millis = |ms| Some(Duration::from_millis(ms));
        let samples = [millis(30), None, millis(10), millis(20)];
        assert_eq!(percentile(&samples, 0.5), millis(30));
        assert_eq!(percentile(&samples, 0.95), None);
        assert_eq!(worst(&samples), None);
        assert_eq!(worst(&samples[2..]), millis(20));
    }

    /// One device of a graft's record set, with its ids: any bytes do.
    fn lab_ids() -> (AccountId, AccountId, RoomOperationId) {
        (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            RoomOperationId::from_bytes([3; 32]),
        )
    }

    #[test]
    fn a_pulled_delivery_counts_unanswered_only_without_an_admission() {
        let (device, peer, operation) = lab_ids();
        let sent = |answered: bool| {
            let mut records = vec![LabCounterEvent::GraftSent {
                device,
                to: peer,
                topic: RoomScopeId::from_bytes([4; 32]),
                operation,
                at: std::time::Instant::now(),
            }];
            if answered {
                records.push(LabCounterEvent::GraftAnswerAdmitted {
                    device,
                    from: peer,
                    operation,
                    admitted: 1,
                    dropped: 0,
                    drop_reason: None,
                    latency: Duration::from_millis(120),
                    at: std::time::Instant::now(),
                });
            }
            records
        };
        let unanswered = count_window(sent(false), &[(device, operation)], &[]);
        assert_eq!(unanswered.pulled_deliveries, 1);
        assert_eq!(unanswered.pulled_with_graft_unanswered, 1);
        assert_eq!(unanswered.grafts_admitted, 0);
        let answered = count_window(sent(true), &[(device, operation)], &[]);
        assert_eq!(answered.pulled_with_graft_unanswered, 0);
        assert_eq!(answered.grafts_admitted, 1);
        assert_eq!(
            answered.graft_answer_latencies,
            [Duration::from_millis(120)]
        );
        // A delivery no graft asked for is not one with the graft unanswered.
        let ungrafted = count_window(Vec::new(), &[(device, operation)], &[]);
        assert_eq!(ungrafted.pulled_with_graft_unanswered, 0);
    }

    #[test]
    fn a_released_wait_ends_on_the_class_that_last_answered_it() {
        let (_, peer, missing) = lab_ids();
        let answers = |class: LabRepairAnswer| {
            vec![LabCounterEvent::RepairAnswered {
                device: peer,
                room: RoomId::from_bytes([44; 32]),
                peer,
                operation: missing,
                class,
                ids: 3,
                at: std::time::Instant::now(),
            }]
        };
        // An answer that came back without the wanted operation classifies
        // `empty`, and that is the class the released wait ended on.
        let empty = count_window(
            answers(LabRepairAnswer::Empty),
            &[],
            &[(peer, vec![missing])],
        );
        assert_eq!(empty.repair_answers.get("empty"), Some(&1));
        assert_eq!(empty.released_waits.get("empty"), Some(&1));
        // A later answer of another class is the one the wait ended on.
        let mut records = answers(LabRepairAnswer::Empty);
        records.push(LabCounterEvent::RepairAnswered {
            device: peer,
            room: RoomId::from_bytes([44; 32]),
            peer,
            operation: missing,
            class: LabRepairAnswer::IdsReturned,
            ids: 1,
            at: std::time::Instant::now(),
        });
        let recovered = count_window(records, &[], &[(peer, vec![missing])]);
        assert_eq!(recovered.released_waits.get("ids-returned"), Some(&1));
        // Nothing asked for what it missed: no repair.
        let none = count_window(Vec::new(), &[], &[(peer, vec![missing])]);
        assert_eq!(none.released_waits.get("no repair"), Some(&1));
    }

    #[test]
    fn rotations_split_by_side_and_reason_under_live_traffic() {
        let (device, peer, _) = lab_ids();
        let close = |reason, carried| LabCounterEvent::Rotation {
            device,
            peer: Some(peer),
            side: if matches!(reason, LabRotationReason::EndedByPeer) {
                LabRotationSide::Peer
            } else {
                LabRotationSide::Local
            },
            reason,
            room: RoomId::from_bytes([5; 32]),
            carried_live_traffic: carried,
            at: std::time::Instant::now(),
        };
        let records = vec![
            close(LabRotationReason::RotateSessions, true),
            close(LabRotationReason::RotateSessions, false),
            close(LabRotationReason::EndedByPeer, true),
            close(LabRotationReason::Idle, false),
            close(LabRotationReason::Other, false),
        ];
        let counters = count_window(records, &[], &[]);
        assert_eq!(
            counters.rotations.get(&("local", "rotate_sessions")),
            Some(&2)
        );
        assert_eq!(
            counters
                .rotations_under_live_traffic
                .get(&("local", "rotate_sessions")),
            Some(&1)
        );
        assert_eq!(counters.rotations.get(&("peer", "ended_by_peer")), Some(&1));
        assert_eq!(
            counters
                .rotations_under_live_traffic
                .get(&("peer", "ended_by_peer")),
            Some(&1)
        );
        assert_eq!(counters.rotations.get(&("local", "idle")), Some(&1));
        assert_eq!(
            counters
                .rotations_under_live_traffic
                .get(&("local", "idle")),
            None
        );
        assert_eq!(counters.rotations.get(&("local", "other")), Some(&1));
    }
    #[test]
    fn only_matching_device_and_range_asks_count_below_answerer_floor() {
        let (device, peer, operation) = lab_ids();
        let room = RoomId::from_bytes([46; 32]);
        let at = std::time::Instant::now();
        let asked = LabCounterEvent::RepairAsked {
            device,
            room,
            peer,
            operation,
            from: 3,
            to: 9,
            at,
        };
        let answer = |device| LabCounterEvent::RepairAnswered {
            device,
            room,
            peer,
            operation,
            class: LabRepairAnswer::NotHeldFloor,
            ids: 0,
            at,
        };
        let matched = count_window(vec![asked.clone(), answer(device)], &[], &[]);
        assert_eq!(matched.repair_asks, 1);
        assert_eq!(matched.repair_asks_below_answerer_floor, 1);
        let other = count_window(
            vec![asked.clone(), answer(peer)],
            &[],
            &[(device, vec![operation])],
        );
        assert_eq!(other.repair_asks_below_answerer_floor, 0);
        assert_eq!(other.released_waits.get("no repair"), Some(&1));
        let unsolicited = count_window(vec![answer(device)], &[], &[]);
        assert_eq!(unsolicited.repair_asks_below_answerer_floor, 0);
    }
    #[test]
    fn empty_graft_attempts_do_not_claim_payload_answers_or_verdicts() {
        let (device, peer, _) = lab_ids();
        let event = |operations| LabCounterEvent::GraftAnswered {
            device,
            to: peer,
            topic: RoomScopeId::from_bytes([47; 32]),
            operations,
            operation: None,
            frames: u32::from(operations > 0),
            skipped_no_scope: 0,
            skipped_lookup_miss: 0,
            skipped_object: 0,
            refused: 0,
            at: std::time::Instant::now(),
        };
        let counted = count_window(vec![event(0), event(2)], &[], &[]);
        assert_eq!(counted.grafts_answered, 1);
        assert_eq!(counted.graft_empty_answers, 1);
        assert_eq!(counted.graft_answered_operations, 2);
        assert_eq!(counted.grafts_admitted + counted.grafts_dropped, 0);
    }
}

#[cfg(test)]
mod tail_counter_tests {
    use super::*;
    use hub_app::lab_support::LabRepairAnswer;
    fn ids() -> (AccountId, AccountId, RoomOperationId, RoomId, RoomScopeId) {
        (
            AccountId::from_bytes([211; 32]),
            AccountId::from_bytes([212; 32]),
            RoomOperationId::from_bytes([213; 32]),
            RoomId::from_bytes([214; 32]),
            RoomScopeId::from_bytes([215; 32]),
        )
    }
    fn sent(at: std::time::Instant) -> LabCounterEvent {
        let (device, to, operation, _, topic) = ids();
        LabCounterEvent::GraftSent {
            device,
            to,
            operation,
            topic,
            at,
        }
    }
    fn answered(at: std::time::Instant, frames: u32, skipped: u32) -> LabCounterEvent {
        let (to, device, operation, _, topic) = ids();
        LabCounterEvent::GraftAnswered {
            device,
            to,
            topic,
            operation: Some(operation),
            operations: frames,
            frames,
            skipped_no_scope: skipped,
            skipped_lookup_miss: 0,
            skipped_object: 0,
            refused: 0,
            at,
        }
    }
    fn count(
        records: Vec<LabCounterEvent>,
        pulled: bool,
        missing: bool,
        chains: bool,
        observations: Vec<(AccountId, RoomOperationId, &'static str, std::time::Instant)>,
    ) -> WindowCounters {
        let (device, _, operation, _, _) = ids();
        let p = if pulled {
            vec![(device, operation)]
        } else {
            vec![]
        };
        let r = if missing {
            vec![(device, vec![operation])]
        } else {
            vec![]
        };
        let chain = if chains {
            BTreeSet::from([(device, operation)])
        } else {
            BTreeSet::new()
        };
        let mut counters = count_window(records.clone(), &p, &r);
        count_tail(
            &mut counters,
            &records,
            &p,
            &r,
            Duration::from_millis(20),
            &observations,
            &chain,
        );
        counters
    }
    #[test]
    fn tail_scope_requires_pulled_zero_accepted_frames_and_scope_skip() {
        let at = std::time::Instant::now();
        assert_eq!(
            count(
                vec![sent(at), answered(at, 0, 1)],
                true,
                false,
                false,
                vec![]
            )
            .tail_verdict[TAIL_ROWS[0]],
            1
        );
        for (frames, skip, pulled) in [(1, 1, true), (0, 0, true), (0, 1, false)] {
            assert_eq!(
                count(
                    vec![sent(at), answered(at, frames, skip)],
                    pulled,
                    false,
                    false,
                    vec![]
                )
                .tail_verdict[TAIL_ROWS[0]],
                0
            );
        }
    }
    #[test]
    fn tail_unheld_lookup_miss_is_not_a_proven_scope_skip() {
        let at = std::time::Instant::now();
        let mut miss = answered(at, 0, 0);
        if let LabCounterEvent::GraftAnswered {
            skipped_lookup_miss,
            ..
        } = &mut miss
        {
            *skipped_lookup_miss = 1;
        }
        let counters = count(vec![sent(at), miss], true, false, false, vec![]);
        assert_eq!(counters.graft_lookup_misses, 1);
        assert_eq!(counters.tail_verdict[TAIL_ROWS[0]], 0);
        assert_eq!(
            count(
                vec![sent(at), answered(at, 0, 1)],
                true,
                false,
                false,
                vec![]
            )
            .tail_verdict[TAIL_ROWS[0]],
            1
        );
    }
    #[test]
    fn tail_lost_distinguishes_missing_answer_and_duplicate_samples() {
        let at = std::time::Instant::now();
        let (device, peer, operation, _, _) = ids();
        for reason in ["inbox-full", "non-neighbour", "no-writer"] {
            let lost = LabCounterEvent::GraftLost {
                device: peer,
                from: device,
                operation: Some(operation),
                reason,
                at,
            };
            let c = count(vec![sent(at), sent(at), lost], false, false, false, vec![]);
            assert_eq!(c.tail_verdict[TAIL_ROWS[1]], 1);
            assert_eq!(c.graft_lost_reasons[reason], 1);
        }
        assert_eq!(
            count(
                vec![sent(at), answered(at, 0, 0)],
                false,
                false,
                false,
                vec![]
            )
            .tail_verdict[TAIL_ROWS[1]],
            0
        );
    }
    #[test]
    fn tail_transit_requires_accepted_frames_without_authenticated_admission_verdict() {
        let at = std::time::Instant::now();
        let (device, from, operation, _, _) = ids();
        assert_eq!(
            count(
                vec![sent(at), answered(at, 1, 0)],
                false,
                false,
                false,
                vec![]
            )
            .tail_verdict[TAIL_ROWS[2]],
            1
        );
        let admitted = LabCounterEvent::GraftAnswerAdmitted {
            device,
            from,
            operation,
            latency: Duration::ZERO,
            admitted: 1,
            dropped: 0,
            drop_reason: None,
            at,
        };
        assert_eq!(
            count(
                vec![sent(at), answered(at, 1, 0), admitted],
                false,
                false,
                false,
                vec![]
            )
            .tail_verdict[TAIL_ROWS[2]],
            0
        );
        assert_eq!(
            count(
                vec![sent(at), answered(at, 0, 0)],
                false,
                false,
                false,
                vec![]
            )
            .tail_verdict[TAIL_ROWS[2]],
            0
        );
    }
    #[test]
    fn tail_chain_and_holdback_join_only_released_missing_operations() {
        let at = std::time::Instant::now();
        let (_, device, operation, _, _) = ids();
        let held = LabCounterEvent::ForwardHeldBack {
            device,
            operation,
            kind: 7,
            at,
        };
        let c = count(vec![held.clone(), held.clone()], false, true, true, vec![]);
        assert_eq!(c.tail_verdict[TAIL_ROWS[3]], 1);
        assert_eq!(c.tail_verdict[TAIL_ROWS[4]], 1);
        let c = count(vec![held], false, false, false, vec![]);
        assert_eq!(c.tail_verdict[TAIL_ROWS[3]], 0);
        assert_eq!(c.tail_verdict[TAIL_ROWS[4]], 0);
    }
    #[test]
    fn tail_repair_zero_payload_requires_server_custody_of_an_asked_operation() {
        let at = std::time::Instant::now();
        let (asker, device, operation, _, _) = ids();
        let event = |held: Vec<_>, sent: Vec<_>| LabCounterEvent::RepairServed {
            device,
            asker,
            asked: vec![operation],
            held,
            sent,
            not_held: 1,
            at,
        };
        assert_eq!(
            count(
                vec![event(vec![operation], vec![])],
                false,
                false,
                false,
                vec![]
            )
            .tail_verdict[TAIL_ROWS[5]],
            1
        );
        for (held, sent) in [(vec![], vec![]), (vec![operation], vec![operation])] {
            assert_eq!(
                count(vec![event(held, sent)], false, false, false, vec![]).tail_verdict
                    [TAIL_ROWS[5]],
                0
            );
        }
        // Preserve the existing repair answer class contract alongside serve evidence.
        assert_eq!(LabRepairAnswer::NotHeldFloor.name(), "not-held-floor");
    }
    #[test]
    fn tail_rotations_match_reverse_pair_once_within_two_link_delays() {
        let at = std::time::Instant::now();
        let (device, peer, operation, room, _) = ids();
        let local = LabCounterEvent::Rotation {
            device,
            peer: Some(peer),
            room,
            side: LabRotationSide::Local,
            reason: LabRotationReason::RotateSessions,
            carried_live_traffic: true,
            at,
        };
        let remote = |delay| LabCounterEvent::Rotation {
            device: peer,
            peer: Some(device),
            room,
            side: LabRotationSide::Peer,
            reason: LabRotationReason::EndedByPeer,
            carried_live_traffic: true,
            at: at + delay,
        };
        let c = count(
            vec![
                local.clone(),
                local.clone(),
                remote(Duration::from_millis(40)),
            ],
            false,
            false,
            false,
            vec![(peer, operation, "pulled", at + Duration::from_millis(500))],
        );
        assert_eq!(c.tail_verdict[TAIL_ROWS[6]], 1);
        assert_eq!(c.deliveries_near_matched_rotations, 1);
        let c = count(
            vec![local, remote(Duration::from_millis(41))],
            false,
            false,
            false,
            vec![],
        );
        assert_eq!(c.tail_verdict[TAIL_ROWS[6]], 0);
    }
}

#[cfg(test)]
mod dependency_frame_trace_tests {
    use super::*;
    #[test]
    fn joins_receiver_operation_previous_and_subtype_without_inventing_missing_times() {
        let at = std::time::Instant::now();
        let writer = IrohEndpointId::from_bytes([171; 32]);
        let reader = IrohEndpointId::from_bytes([172; 32]);
        let operation = RoomOperationId::from_bytes([173; 32]);
        let previous = RoomOperationId::from_bytes([174; 32]);
        let message = OperationFrameTrace {
            writer,
            reader,
            operation,
            previous: Some(previous),
            subtype: "not-writer-control-or-undecoded",
            frame: "GossipPush",
            written_at: at,
        };
        let predecessor = OperationFrameTrace {
            writer,
            reader,
            operation: previous,
            previous: None,
            subtype: "KEYS_SEALED_V2",
            frame: "GossipPush",
            written_at: at + Duration::from_millis(400),
        };
        let shown = dependency_frame_trace(
            &[message.clone(), predecessor.clone()],
            reader,
            operation,
            Some(previous),
            at + Duration::from_millis(505),
            &[],
            AccountId::from_bytes([176; 32]),
        );
        assert!(shown.contains("KEYS_SEALED_V2"));
        assert!(shown.contains("predecessor write completed 400 ms after message"));
        assert!(shown.contains("write_complete_to_release_observed 105 ms"));
        let wrong_reader = IrohEndpointId::from_bytes([175; 32]);
        let missing = dependency_frame_trace(
            &[message, predecessor],
            wrong_reader,
            operation,
            Some(previous),
            at,
            &[],
            AccountId::from_bytes([176; 32]),
        );
        assert!(missing.contains("frame not observed"));
        assert!(missing.contains("write order unobserved"));
        assert!(!missing.contains("0 ms"));
        assert!(missing.contains("pending_to_verified_commit unobserved"));
    }
    #[test]
    fn exact_ingress_pending_and_verified_release_are_joined_without_watcher_timestamps() {
        let at = std::time::Instant::now();
        let device = AccountId::from_bytes([180; 32]);
        let from = AccountId::from_bytes([181; 32]);
        let message = RoomOperationId::from_bytes([182; 32]);
        let previous = RoomOperationId::from_bytes([183; 32]);
        let ingress = |operation, prior, subtype, held, offset| LabCounterEvent::OperationIngress {
            device,
            from,
            operation,
            previous: prior,
            subtype,
            previous_held: held,
            frame: "GossipPush",
            at: at + offset,
        };
        let events = vec![
            ingress(
                message,
                Some(previous),
                "not-writer-control-or-undecoded",
                Some(false),
                Duration::ZERO,
            ),
            LabCounterEvent::PendingBuffered {
                device,
                operation: message,
                missing: vec![previous],
                at: at + Duration::from_millis(5),
            },
            ingress(previous, None, "OPENED", None, Duration::from_millis(400)),
            LabCounterEvent::OperationCommitted {
                device,
                operation: previous,
                path: "pushed",
                at: at + Duration::from_millis(405),
            },
            LabCounterEvent::OperationCommitted {
                device,
                operation: message,
                path: "released",
                at: at + Duration::from_millis(405),
            },
        ];
        let shown = verified_dependency_trace(&events, device, message, Some(previous));
        assert!(shown.contains("OPENED"));
        assert!(shown.contains("previous_held Some(false)"));
        assert!(shown.contains("predecessor_ingress_order 400 ms after message"));
        assert!(shown.contains("message_ingress_to_verified_commit 405 ms"));
        assert!(shown.contains("pending_to_verified_commit 400 ms"));
        assert!(shown.contains("predecessor_commit_to_message_commit 0 ms"));
        let other = verified_dependency_trace(
            &events,
            AccountId::from_bytes([184; 32]),
            message,
            Some(previous),
        );
        assert!(other.contains("pending_to_verified_commit unobserved"));
        assert!(!other.contains("0 ms"));
    }
}

#[cfg(test)]
mod compact_dependency_metadata_tests {
    use super::*;
    #[test]
    fn metadata_ids_are_eight_hex_characters() {
        assert_eq!(short_id(&[0x01, 0x23, 0x45, 0x67, 0x89]), "01234567");
        assert_eq!(
            short_operation(Some(RoomOperationId::from_bytes([0xab; 32]))),
            "abababab"
        );
        assert_eq!(short_operation(None), "none");
    }
}

#[cfg(test)]
mod presence_pair_retention_tests {
    use super::*;
    #[test]
    fn cumulative_presence_counts_survive_ring_eviction() {
        use hub_core::{
            ids::DeviceId,
            presence_state::*,
            room_scoped_session::RoomScopedFrameKind,
            wire::{Ed25519Signature, WireVersion},
        };
        let room = RoomId::from_bytes([41; 32]);
        let writer = IrohEndpointId::from_bytes([42; 32]);
        let reader = IrohEndpointId::from_bytes([43; 32]);
        let author = AccountId::from_bytes([44; 32]);
        let mut traces = VecDeque::new();
        let mut evictions = 0;
        let mut pairs = BTreeMap::new();
        let mut overflow = 0;
        for sequence in 1..=200 {
            let state = SignedPresenceState {
                version: WireVersion::new(),
                unsigned: PresenceStateUnsigned {
                    version: WireVersion::new(),
                    room_id: room,
                    account_id: author,
                    device_id: DeviceId::from_bytes([45; 32]),
                    device_generation: 1,
                    incarnation: PresenceIncarnation::from_bytes([46; 16]),
                    sequence,
                    flags: PresenceFlags::NONE,
                    created_at_ms: 1_000,
                    ext: PresenceStateExt::default(),
                },
                device_signature: Ed25519Signature::from_bytes([47; 64]),
            };
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::PresenceState {
                    topic: hub_core::room_scope::derive_room_scope_id(
                        &hub_core::room_scope::RoomScopeIdBody {
                            version: WireVersion::new(),
                            kind: hub_core::room_scope::RoomScopeKind::SPACE_GOVERNANCE,
                            room_id: room,
                            channel_id: None,
                            subject_account_id: None,
                            authority_grant_id: None,
                        },
                    )
                    .unwrap(),
                    states: hub_core::room_scoped_session::RoomScopedPresenceStates::new(vec![
                        state,
                    ])
                    .unwrap(),
                },
            };
            record_presence_frame(
                &mut traces,
                &mut evictions,
                &mut pairs,
                &mut overflow,
                room,
                &frame,
                writer,
                reader,
            );
        }
        assert_eq!(traces.len(), 128);
        assert_eq!(evictions, 72);
        let summary = &pairs[&(reader, author)];
        assert_eq!(
            (summary.count, summary.first.sequence, summary.last.sequence),
            (200, 1, 200)
        );
        assert_eq!(overflow, 0);
    }
}

#[cfg(test)]
mod offscreen_liveness_tests;

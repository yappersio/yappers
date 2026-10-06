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
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::{self, Write as _},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_app::{
    HubApp, ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate,
    lab_support::{LabAdmissionPaths, LabSessionRuntime},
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
        clock: &clock,
        nodes: &nodes,
        spaces: &spaces,
        wire: &wire,
    };
    let measured = run.measure().await;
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
    clock: &'run LabClock,
    nodes: &'run [NetNode],
    spaces: &'run [NetSpace],
    wire: &'run WireCount,
}

impl Run<'_> {
    /// Every measurement, in the order the module doc lists them.
    async fn measure(&self) -> LabResult<Measured> {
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
        let message_session_events: BTreeMap<String, u64> = session_events()
            .into_iter()
            .map(|(name, count)| {
                let before = events_before.get(&name).copied().unwrap_or(0);
                (name, count.saturating_sub(before))
            })
            .filter(|(_, count)| *count > 0)
            .collect();
        // In the order of `open_channel`: by message, then by receiving device.
        let paths: Vec<HashMap<RoomOperationId, &'static str>> = watches
            .iter_mut()
            .map(|watch| watch.drain().into_iter().collect())
            .collect();
        let mut open_channel_paths = Vec::with_capacity(open_channel.len());
        for (sender, operation_id) in &sent {
            for (node, held) in paths.iter().enumerate() {
                if node == *sender {
                    continue;
                }
                let app = self.nodes[node].app()?;
                let path = match held.get(operation_id).copied() {
                    Some("released") => Some(format!(
                        "released ({})",
                        self.waited_for(app, on_screen, *sender, *operation_id)?
                    )),
                    path => path.map(str::to_owned),
                };
                open_channel_paths.push(path);
            }
        }

        let mut any_space = Vec::new();
        for (index, space) in self.spaces.iter().enumerate().skip(1) {
            let sender = index % self.nodes.len();
            let text = format!("off screen {index}");
            let (_, deliveries) = self.deliver(space, sender, &text, DELIVERY_BOUND).await?;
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
            any_space,
            mentions,
            cards_held,
            cards_asked,
            idle_bytes,
            message_bytes,
            message_size,
            message_session_events,
        })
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
            parts.push(format!("missing {relation}, {kind}"));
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
                return Ok(None);
            }
            tokio::time::sleep(VIEW_POLL).await;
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

#[derive(Default)]
struct WireState {
    cursors: HashMap<(u64, u64, IrohEndpointId), StreamCursor>,
    counting: bool,
    bytes: BTreeMap<String, u64>,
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
        let cursor = state
            .cursors
            .entry((write.link, write.stream, write.writer))
            .or_default();
        cursor.feed(write.bytes, |body, frame_len| {
            if !counting {
                return;
            }
            let kind = if write.stream == 0 {
                "Handshake".to_owned()
            } else {
                frame_kind(body)
            };
            *totals.entry(kind).or_default() += frame_len as u64;
        });
    }

    fn start(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.bytes.clear();
        state.counting = true;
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
}

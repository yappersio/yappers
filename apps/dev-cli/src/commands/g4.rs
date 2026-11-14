//! The G4 real-network kit (`docs/operations/g4-real-network-kit.md`): a
//! headless node running the product's own account network runtime on a
//! fresh account and data directory, which hosts or joins one Space, runs
//! one scenario for a fixed time and writes what it measured; a local relay
//! for the controllable cases; and the swarm watch, headless bots that
//! watch or share a screen in an existing Space's voice channel, with the
//! report that sums their results up. The per-OS scripts under
//! `scripts/g4/` drive it.

mod node;
mod probe;
mod relay;
mod report;
mod scenario;
mod stats;
mod swarm;
mod swarm_probe;
mod swarm_report;
mod swarm_share;
mod swarm_watch;
mod text;
mod voice;

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use clap::{Args, Subcommand};
use hub_app::{ScopedJoinLink, ScopedJoinLinkOptions, ScopedJoinLinkRedemption};
use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId},
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType, RoomScopedJoinPolicy,
    },
};
use hub_net::HubTransportPath;
use serde::Serialize;
use tokio::{
    sync::watch,
    time::{Instant, MissedTickBehavior, interval},
};

use self::{
    node::G4Node,
    report::{Check, RESULT_FORMAT_VERSION, Verdict, result_stem, utc_stamp, valid_label},
    scenario::{
        AddressCheck, G4ArgsError, NetworkArg, NetworksArg, ResultKind, RunPlan, Scenario,
        check_addresses,
    },
    stats::{Outage, PathTimeline, PeerState, RttSummary, StateSeconds, Transition},
    swarm_probe::ProbeArgs,
    swarm_share::ShareArgs,
    swarm_watch::WatchArgs,
    text::{G4Space, HostText, JoinerText, QUIESCENCE_TIMEOUT},
    voice::{VoiceOutcome, VoiceRole},
};

use crate::commands::hub_key::current_time_ms;

pub type G4Error = Box<dyn std::error::Error + Send + Sync>;

/// Written to the results directory while the measurement runs, so a run
/// script knows when to apply its disturbance; removed at the end.
const MEASURING_FLAG: &str = "measuring.flag";
/// The host writes its join link here.
const INVITE_FILE: &str = "invite.txt";
const SPACE_NAME: &str = "G4";
const TEXT_CHANNEL_NAME: &str = "g4-text";
const VOICE_CHANNEL_NAME: &str = "g4-voice";
/// Bound on one join link redemption, and the pause between attempts.
const REDEEM_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(60);
const REDEEM_RETRY_PAUSE: Duration = Duration::from_secs(5);
/// Bound on the joined Space's channels arriving.
const CHANNELS_TIMEOUT: Duration = Duration::from_secs(120);
const SETUP_POLL: Duration = Duration::from_millis(500);
/// The joiner's slack past the host's end, on top of the quiescence bound.
const JOINER_END_SLACK: Duration = Duration::from_secs(90);
/// Longest a `g4 relay` runs.
const MAX_RELAY_SECS: u64 = 86_400;
/// Longest a join may take, and a run stays in the setup phase.
const MAX_JOIN_TIMEOUT_SECS: u64 = 3_600;
/// Most relay status and address changes a result keeps.
const MAX_CHANGES: usize = 200;
/// Most voice frames lost, in percent of those due, for a voice pass.
const VOICE_LOSS_PASS_PERCENT: u64 = 5;

#[derive(Debug, Subcommand)]
pub enum G4Command {
    /// Create a fresh account and a Space with a text and a voice channel,
    /// print its join link, wait for the peer and measure.
    Host(G4NodeArgs),
    /// Create a fresh account, join the host's Space and measure.
    Join {
        #[command(flatten)]
        node: G4NodeArgs,
        /// The host's join link.
        #[arg(long, conflicts_with = "invite_file")]
        invite: Option<String>,
        /// A file holding the host's join link, such as its invite.txt.
        #[arg(long)]
        invite_file: Option<PathBuf>,
    },
    /// Run a plain HTTP relay for the controllable cases until Ctrl+C.
    Relay {
        /// Address to listen on, such as 0.0.0.0:3340.
        #[arg(long)]
        bind: SocketAddr,
        /// Seconds before the relay stops by itself.
        #[arg(long, default_value_t = MAX_RELAY_SECS)]
        duration: u64,
    },
    /// Join an existing Space's voice channel as a muted bot on a fresh
    /// account, watch a screen share and measure what arrives.
    Watch(WatchArgs),
    /// Join an existing Space's voice channel as a muted bot on a fresh
    /// account and share a synthetic screen stream.
    Share(ShareArgs),
    /// Join an existing Space on a fresh account, without voice, and report
    /// every few seconds which channels this member is shown, how many of
    /// their messages it can read and which channels' operations reached it.
    Probe(ProbeArgs),
    /// Sum up every swarm bot's result under a results root.
    SwarmReport {
        /// The results root the bots wrote into, or a folder holding the
        /// roots copied from several machines.
        results_root: PathBuf,
    },
}

#[derive(Debug, Args)]
pub struct G4NodeArgs {
    /// The G4 scenario this run measures.
    #[arg(long, value_enum)]
    scenario: Scenario,
    /// public (direct paths with relay help) or relay-only.
    #[arg(long, value_enum, default_value = "public")]
    network: NetworkArg,
    /// `default`, or one to three relay URLs separated by commas.
    #[arg(long, default_value = "default")]
    relays: String,
    /// The LAN address and port of a `g4 relay` on another machine, reached
    /// through a loopback forwarder.
    #[arg(long)]
    relay_via: Option<SocketAddr>,
    /// Whether the two machines are on the same network or on different
    /// ones (for example home Wi-Fi and a phone hotspot).
    #[arg(long, value_enum)]
    networks: NetworksArg,
    /// Seconds the measurement runs.
    #[arg(long, default_value_t = 120)]
    duration: u64,
    /// A new or empty directory for this run's account; defaults to a new
    /// one under the system's temporary directory.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Where result files go.
    #[arg(long, default_value = "g4-results")]
    results: PathBuf,
    /// This machine's name in result file names (letters, digits, - and _).
    #[arg(long)]
    label: String,
    /// A hub-mailbox route file (its --write-client-config) to use instead
    /// of an embedded mailbox.
    #[arg(long)]
    mailbox_config: Option<PathBuf>,
    /// Seconds to wait for the peer to join.
    #[arg(long, default_value_t = 600)]
    join_timeout: u64,
}

pub async fn run(command: G4Command) -> Result<(), G4Error> {
    match command {
        G4Command::Host(args) => run_node(args, Role::Host).await,
        G4Command::Join {
            node,
            invite,
            invite_file,
        } => {
            let link = read_invite(invite.as_deref(), invite_file.as_deref())?;
            run_node(node, Role::Join(Box::new(link))).await
        }
        G4Command::Relay { bind, duration } => {
            relay::run_relay(bind, Duration::from_secs(duration.clamp(1, MAX_RELAY_SECS))).await
        }
        G4Command::Watch(args) => Box::pin(swarm_watch::run_watch(args)).await,
        G4Command::Share(args) => Box::pin(swarm_share::run_share(args)).await,
        G4Command::Probe(args) => Box::pin(swarm_probe::run_probe(args)).await,
        G4Command::SwarmReport { results_root } => swarm_report::run_swarm_report(&results_root),
    }
}

enum Role {
    Host,
    Join(Box<ScopedJoinLink>),
}

impl Role {
    const fn name(&self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Join(_) => "join",
        }
    }
}

fn read_invite(
    invite: Option<&str>,
    invite_file: Option<&Path>,
) -> Result<ScopedJoinLink, G4Error> {
    let text = match (invite, invite_file) {
        (Some(text), None) => text.to_owned(),
        (None, Some(path)) => fs::read_to_string(path)?,
        _ => return Err(G4ArgsError::Invite.into()),
    };
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or("the invite is empty")?;
    Ok(ScopedJoinLink::parse(line)?)
}

/// Resolves once the run is told to stop, or once nobody can tell it any
/// more.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

fn ms_since(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

async fn run_node(args: G4NodeArgs, role: Role) -> Result<(), G4Error> {
    if !valid_label(&args.label) {
        return Err(G4ArgsError::Label.into());
    }
    let plan = RunPlan::new(
        args.scenario,
        args.network,
        &args.relays,
        args.relay_via,
        args.networks,
        args.duration,
    )?;
    let stamp = utc_stamp(current_time_ms()? / 1_000);
    let stem = result_stem(&args.label, role.name(), plan.scenario.name(), &stamp);
    let data_dir = args
        .data_dir
        .clone()
        .unwrap_or_else(|| node::default_data_dir(&stem));
    fs::create_dir_all(&args.results)?;
    let flag = args.results.join(MEASURING_FLAG);
    let _ = fs::remove_file(&flag);
    println!(
        "g4: {} {} network={} relays={} kind={}",
        role.name(),
        plan.scenario.name(),
        plan.network.name(),
        relays_name(&plan),
        plan.kind.name()
    );
    println!("g4: fresh account in {}", data_dir.display());
    let node = G4Node::start(&plan, &data_dir, args.mailbox_config.as_deref()).await?;
    let local_account = node.account_id;
    let stop = Arc::new(watch::Sender::new(false));
    let interrupter = {
        let stop = Arc::clone(&stop);
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                eprintln!("g4: interrupted; stopping and writing what was measured");
                stop.send_replace(true);
            }
        })
    };
    let measured = Box::pin(measure(&node, &plan, &role, &args, &stop)).await;
    interrupter.abort();
    node.shutdown().await;
    let _ = fs::remove_file(&flag);

    let checks = match &measured {
        Ok(run) => run_checks(&plan, run),
        Err(error) => vec![Check::new(Verdict::Fail, "setup", error.to_string())],
    };
    let result = G4Result::new(
        &args.label,
        role.name(),
        &plan,
        stamp,
        local_account,
        measured.as_ref().ok(),
        &checks,
    );
    report::write_result(&args.results, &stem, &result, &checks)?;
    println!("g4: results in {}", args.results.join(&stem).display());
    for check in &checks {
        println!("{}", check.line());
    }
    let failed = checks
        .iter()
        .filter(|check| check.verdict == Verdict::Fail)
        .count();
    if failed > 0 {
        return Err(format!("{failed} G4 check(s) failed").into());
    }
    Ok(())
}

fn relays_name(plan: &RunPlan) -> String {
    match plan.relay_count() {
        0 => "default".to_owned(),
        count if plan.relay_via.is_some() => format!("custom:{count}:via-forwarder"),
        count => format!("custom:{count}"),
    }
}

/// Everything one run measured.
struct Measured {
    peer_account: Option<AccountId>,
    room_id: RoomId,
    join_ms: u64,
    address_check: Option<AddressCheck>,
    measured_ms: u64,
    /// Stopped by Ctrl+C before the scenario ended.
    interrupted: bool,
    samples: Samples,
    host_text: Option<HostText>,
    joiner_text: Option<JoinerText>,
    voice: Option<VoiceOutcome>,
}

async fn measure(
    node: &G4Node,
    plan: &RunPlan,
    role: &Role,
    args: &G4NodeArgs,
    stop: &watch::Sender<bool>,
) -> Result<Measured, G4Error> {
    let mut setup_stop = stop.subscribe();
    let join_timeout = Duration::from_secs(args.join_timeout.clamp(1, MAX_JOIN_TIMEOUT_SECS));
    let setup_started = Instant::now();
    let (space, address_check) = match role {
        Role::Host => {
            let space = host_setup(node, &args.results, join_timeout, &mut setup_stop).await?;
            (space, None)
        }
        Role::Join(link) => {
            let peer: Vec<SocketAddr> = link
                .issuer_endpoint_hint()
                .endpoint_addr()
                .map(|address| address.ip_addrs().copied().collect())
                .unwrap_or_default();
            let check = check_addresses(&node.direct_addresses(), &peer);
            let space = join_setup(node, link, join_timeout, &mut setup_stop).await?;
            (space, Some(check))
        }
    };
    let join_ms = ms_since(setup_started);

    fs::write(args.results.join(MEASURING_FLAG), b"measuring\n")?;
    println!("g4: measuring for {} s", plan.duration.as_secs());
    let start = Instant::now();
    let text = async {
        let texts = match role {
            Role::Host => {
                let (host, tally) =
                    text::run_host(&space, stop.subscribe(), start, plan.duration).await;
                (Some((host, tally)), None)
            }
            Role::Join(_) => {
                let deadline = start + plan.duration + QUIESCENCE_TIMEOUT + JOINER_END_SLACK;
                (
                    None,
                    Some(text::run_joiner(&space, stop.subscribe(), deadline).await),
                )
            }
        };
        let interrupted = *stop.borrow();
        stop.send_replace(true);
        (texts, interrupted)
    };
    let voice = async {
        if !plan.scenario.runs_voice() {
            return None;
        }
        let voice_role = match role {
            Role::Host => VoiceRole::Marker,
            Role::Join(_) => VoiceRole::Echo,
        };
        Some(voice::run_voice(&space, voice_role, stop.subscribe(), start).await)
    };
    let samples = sample(node, &space, stop.subscribe(), start);
    let (((host, joiner_text), interrupted), voice, samples) = tokio::join!(text, voice, samples);
    let host_text = host.map(|(mut host, tally)| {
        host.summary = tally.summary(samples.timeline.outages());
        host
    });
    Ok(Measured {
        peer_account: samples.peer,
        room_id: space.room_id,
        join_ms,
        address_check,
        measured_ms: ms_since(start),
        interrupted,
        samples,
        host_text,
        joiner_text,
        voice,
    })
}

/// Creates the Space, opens it to join links, writes the link and waits
/// for the peer to become a member.
async fn host_setup(
    node: &G4Node,
    results: &Path,
    join_timeout: Duration,
    stop: &mut watch::Receiver<bool>,
) -> Result<G4Space, G4Error> {
    let rooms = node.app.scoped_rooms();
    let device = &node.device;
    let now = current_time_ms()?;
    let room_id = rooms.create_space(device, SPACE_NAME, now)?.room_id;
    let text_channel = rooms.create_channel(device, room_id, TEXT_CHANNEL_NAME, now + 1)?;
    rooms.ensure_writer_lane(device, room_id, text_channel, now + 2)?;
    let everyone = [(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
    )];
    let voice_channel =
        rooms.create_voice_channel(device, room_id, VOICE_CHANNEL_NAME, &everyone, now + 3)?;
    rooms.set_join_policy(device, room_id, RoomScopedJoinPolicy::OPEN, now + 4)?;
    let options = ScopedJoinLinkOptions {
        expires_in_ms: None,
        max_uses: None,
        requires_approval: false,
    };
    let hint = node.supervisor.scoped_endpoint_hint()??;
    let link = rooms
        .create_join_link(device, room_id, options, hint, now + 5)?
        .into_text()?;
    let invite_path = results.join(INVITE_FILE);
    fs::write(&invite_path, format!("{link}\n"))?;
    println!("g4: join link written to {}", invite_path.display());
    println!("INVITE {link}");
    println!(
        "g4: waiting up to {} s for the peer to join",
        join_timeout.as_secs()
    );
    let deadline = Instant::now() + join_timeout;
    loop {
        let joined = rooms
            .space_members(room_id)?
            .iter()
            .any(|member| !member.is_local);
        if joined {
            break;
        }
        if Instant::now() >= deadline {
            return Err("the peer did not join within --join-timeout".into());
        }
        tokio::select! {
            () = stopped(stop) => return Err("interrupted before the peer joined".into()),
            () = tokio::time::sleep(SETUP_POLL) => {}
        }
    }
    Ok(G4Space {
        app: Arc::clone(&node.app),
        device: Arc::clone(&node.device),
        local: node.account_id,
        room_id,
        text_channel,
        voice_channel,
    })
}

/// Redeems the host's join link, retrying until `join_timeout`, and waits
/// for the Space's two channels.
async fn join_setup(
    node: &G4Node,
    link: &ScopedJoinLink,
    join_timeout: Duration,
    stop: &mut watch::Receiver<bool>,
) -> Result<G4Space, G4Error> {
    let deadline = Instant::now() + join_timeout;
    let room_id = loop {
        let attempt = tokio::time::timeout(
            REDEEM_ATTEMPT_TIMEOUT,
            node.supervisor
                .redeem_scoped_join_link(link.clone(), None, None),
        );
        let outcome = tokio::select! {
            () = stopped(stop) => return Err("interrupted before joining".into()),
            outcome = attempt => outcome,
        };
        match outcome {
            Ok(Ok(Ok(ScopedJoinLinkRedemption::Joined(room_id)))) => break room_id,
            Ok(Ok(Ok(ScopedJoinLinkRedemption::RequestPending(_)))) => {
                return Err("the Space asks for approval; use the link a g4 host printed".into());
            }
            Ok(Ok(Ok(ScopedJoinLinkRedemption::Queued(_)))) => {
                eprintln!("g4: no member answered the link; retrying");
            }
            Ok(Ok(Err(error))) => eprintln!("g4: joining failed ({error}); retrying"),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => eprintln!("g4: joining timed out; retrying"),
        }
        if Instant::now() >= deadline {
            return Err("could not join within --join-timeout".into());
        }
        tokio::select! {
            () = stopped(stop) => return Err("interrupted before joining".into()),
            () = tokio::time::sleep(REDEEM_RETRY_PAUSE) => {}
        }
    };
    println!("g4: joined; waiting for the Space's channels");
    let deadline = Instant::now() + CHANNELS_TIMEOUT;
    let (text_channel, voice_channel) = loop {
        if let Some(channels) = space_channels(node, room_id) {
            break channels;
        }
        if Instant::now() >= deadline {
            return Err("the Space's channels did not arrive in time".into());
        }
        tokio::select! {
            () = stopped(stop) => return Err("interrupted before the channels arrived".into()),
            () = tokio::time::sleep(SETUP_POLL) => {}
        }
    };
    node.app.scoped_rooms().ensure_writer_lane(
        &node.device,
        room_id,
        text_channel,
        current_time_ms()?,
    )?;
    Ok(G4Space {
        app: Arc::clone(&node.app),
        device: Arc::clone(&node.device),
        local: node.account_id,
        room_id,
        text_channel,
        voice_channel,
    })
}

/// The Space's text channel and a voice channel this account may join,
/// once both are known here.
fn space_channels(node: &G4Node, room_id: RoomId) -> Option<(RoomChannelId, RoomChannelId)> {
    let channels = node.app.scoped_rooms().channels(room_id).ok()?;
    let text = channels
        .iter()
        .find(|channel| channel.channel_type == RoomChannelType::TEXT)?;
    let voice = channels.iter().find(|channel| {
        channel.channel_type == RoomChannelType::VOICE && channel.voice_standing.is_some()
    })?;
    Some((text.channel_id, voice.channel_id))
}

#[derive(Clone, Copy, Debug, Serialize)]
struct NamedChange {
    at_ms: u64,
    status: &'static str,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct AddressChange {
    at_ms: u64,
    direct_addresses: usize,
    relay_urls: usize,
}

/// The per-second samples of one run.
#[derive(Default)]
struct Samples {
    peer: Option<AccountId>,
    timeline: PathTimeline,
    link_rtts: Vec<u64>,
    relay_changes: Vec<NamedChange>,
    address_changes: Vec<AddressChange>,
}

/// Samples, once a second until stopped, the peer's link, this node's
/// relay status and the shape of its own address.
async fn sample(
    node: &G4Node,
    space: &G4Space,
    mut stop: watch::Receiver<bool>,
    start: Instant,
) -> Samples {
    let mut samples = Samples::default();
    let mut tick = interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_relay = "";
    let mut last_shape = None;
    loop {
        tokio::select! {
            biased;
            () = stopped(&mut stop) => break,
            _ = tick.tick() => {}
        }
        let at_ms = ms_since(start);
        let (state, rtt_ms) = peer_link(space, &mut samples.peer);
        samples.timeline.observe(at_ms, state);
        samples.link_rtts.extend(rtt_ms.map(u64::from));
        let relay = node.relay_status();
        if relay != last_relay && samples.relay_changes.len() < MAX_CHANGES {
            samples.relay_changes.push(NamedChange {
                at_ms,
                status: relay,
            });
        }
        last_relay = relay;
        let shape = node.address_shape();
        if last_shape != Some(shape) && samples.address_changes.len() < MAX_CHANGES {
            samples.address_changes.push(AddressChange {
                at_ms,
                direct_addresses: shape.0,
                relay_urls: shape.1,
            });
        }
        last_shape = Some(shape);
    }
    samples
}

/// The link of this node's live session with the other member, if any,
/// and its round-trip time.
fn peer_link(space: &G4Space, peer: &mut Option<AccountId>) -> (PeerState, Option<u32>) {
    let Ok(members) = space.app.scoped_rooms().space_presence(space.room_id) else {
        return (PeerState::Disconnected, None);
    };
    let Some(member) = members
        .into_iter()
        .find(|member| member.account_id != space.local)
    else {
        return (PeerState::Disconnected, None);
    };
    *peer = Some(member.account_id);
    match member.link {
        None => (PeerState::Disconnected, None),
        Some(link) => {
            let state = match link.path {
                HubTransportPath::Direct => PeerState::Direct,
                HubTransportPath::Relay => PeerState::Relay,
                HubTransportPath::Unknown => PeerState::Unknown,
            };
            (state, link.rtt_ms)
        }
    }
}

/// The run's result kind: a declared different-networks run whose two
/// endpoints report the same public address was on one network after all.
fn effective_kind(plan: &RunPlan, run: &Measured) -> ResultKind {
    if plan.kind == ResultKind::DifferentNetworks
        && run.address_check == Some(AddressCheck::SamePublicAddress)
    {
        ResultKind::SameNetwork
    } else {
        plan.kind
    }
}

fn ms_text(value: Option<u64>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
}

fn rtt_text(rtt: &RttSummary) -> String {
    format!(
        "p50={} p95={} max={} ms over {}",
        ms_text(rtt.p50_ms),
        ms_text(rtt.p95_ms),
        ms_text(rtt.max_ms),
        rtt.count
    )
}

const fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// The checks one run's measurements come to.
fn run_checks(plan: &RunPlan, run: &Measured) -> Vec<Check> {
    let mut checks = Vec::new();
    let kind = effective_kind(plan, run);
    checks.push(Check::new(
        Verdict::Info,
        "result_kind",
        format!(
            "{} (counts as a public-network pass: {})",
            kind.name(),
            yes_no(kind.counts_as_public_pass())
        ),
    ));
    if let Some(address_check) = run.address_check {
        let contradicts = plan.declared_networks == NetworksArg::Different
            && address_check == AddressCheck::SamePublicAddress;
        let check = if contradicts {
            Check::new(
                Verdict::Fail,
                "network_setup",
                "declared different networks, but both machines share a public address",
            )
        } else {
            Check::new(Verdict::Info, "network_setup", address_check.name())
        };
        checks.push(check);
    }
    checks.push(Check::new(
        Verdict::Pass,
        "join",
        format!("{} ms", run.join_ms),
    ));
    path_checks(plan, run, &mut checks);
    if let Some(host) = &run.host_text {
        host_text_checks(host, &mut checks);
    }
    if let Some(joiner) = &run.joiner_text {
        joiner_text_checks(joiner, &mut checks);
    }
    if let Some(voice) = &run.voice {
        voice_checks(voice, run.host_text.is_some(), &mut checks);
    }
    if run.interrupted {
        checks.push(Check::new(
            Verdict::Fail,
            "interrupted",
            "stopped by Ctrl+C before the scenario ended",
        ));
    }
    checks
}

fn path_checks(plan: &RunPlan, run: &Measured, checks: &mut Vec<Check>) {
    let timeline = &run.samples.timeline;
    let seconds = timeline.seconds();
    checks.push(Check::new(
        Verdict::of(timeline.first_connected_ms().is_some()),
        "peer_connected",
        format!(
            "{} ms after the start",
            ms_text(timeline.first_connected_ms())
        ),
    ));
    checks.push(Check::new(
        Verdict::Info,
        "path_seconds",
        format!(
            "direct={} relay={} unknown={} disconnected={}",
            seconds.direct, seconds.relay, seconds.unknown, seconds.disconnected
        ),
    ));
    checks.push(Check::new(
        Verdict::Info,
        "path_changes",
        timeline.path_changes().to_string(),
    ));
    match plan.scenario {
        Scenario::Direct => checks.push(Check::new(
            Verdict::of(seconds.direct > 0),
            "path_direct",
            format!("{} s on a direct path", seconds.direct),
        )),
        Scenario::ForcedRelay => checks.push(Check::new(
            Verdict::of(seconds.direct == 0 && seconds.relay > 0),
            "path_relay_only",
            format!("direct={} relay={}", seconds.direct, seconds.relay),
        )),
        Scenario::UdpBlocked => checks.push(Check::new(
            Verdict::of(seconds.relay > 0),
            "path_relay_while_blocked",
            format!("{} s on a relayed path", seconds.relay),
        )),
        _ => {}
    }
    checks.push(Check::new(
        Verdict::Info,
        "link_rtt",
        rtt_text(&RttSummary::from_samples(run.samples.link_rtts.clone())),
    ));
    // Once the exchange finished, the peer leaves: an outage still open at the end is its
    // departure, not a disturbance.
    let peer_finished = run
        .host_text
        .as_ref()
        .is_some_and(|host| host.end_ack.is_some())
        || run
            .joiner_text
            .as_ref()
            .is_some_and(|joiner| joiner.done_seen);
    let outages = match timeline.outages().split_last() {
        Some((last, earlier)) if peer_finished && last.end_ms.is_none() => earlier,
        _ => timeline.outages(),
    };
    if outages.is_empty() {
        if plan.scenario.disturbs_connectivity() {
            checks.push(Check::new(
                Verdict::Info,
                "recovery",
                "no outage observed: the link rode through, or the disturbance missed it",
            ));
        }
        return;
    }
    let recovered = outages.iter().all(|outage| outage.end_ms.is_some());
    let longest = outages.iter().filter_map(Outage::reconnect_ms).max();
    checks.push(Check::new(
        Verdict::of(recovered),
        "recovery",
        format!(
            "{} outage(s), all reconnected: {}, longest reconnect {} ms",
            outages.len(),
            yes_no(recovered),
            ms_text(longest)
        ),
    ));
}

fn host_text_checks(host: &HostText, checks: &mut Vec<Check>) {
    let summary = &host.summary;
    checks.push(Check::new(
        Verdict::of(summary.rtt.count > 0),
        "text_round_trip",
        rtt_text(&summary.rtt),
    ));
    checks.push(Check::new(
        Verdict::of(summary.pings_sent > 0 && summary.lost == 0),
        "text_loss",
        format!(
            "{} of {} pings unanswered",
            summary.lost, summary.pings_sent
        ),
    ));
    if summary.sent_during_outages > 0 {
        checks.push(Check::new(
            Verdict::of(summary.delivered_after_outages == summary.sent_during_outages),
            "outage_messages",
            format!(
                "{} of {} pings sent during outages answered after them",
                summary.delivered_after_outages, summary.sent_during_outages
            ),
        ));
    }
    checks.push(Check::new(
        Verdict::of(host.end_ack.is_some() && host.pings.holds() && host.pongs.holds()),
        "text_exactly_once",
        format!(
            "end acknowledged: {}; pings missing={} duplicated={}; pongs missing={} \
             duplicated={} unexpected={}",
            yes_no(host.end_ack.is_some()),
            host.pings.missing,
            host.pings.duplicated,
            host.pongs.missing,
            host.pongs.duplicated,
            host.pongs.unexpected
        ),
    ));
    checks.push(Check::new(
        Verdict::Info,
        "text_quiescence",
        format!("{} ms after the last ping", ms_text(host.quiescence_ms)),
    ));
    errors_check(host.send_errors, host.read_errors, checks);
}

fn joiner_text_checks(joiner: &JoinerText, checks: &mut Vec<Check>) {
    let end = match joiner.end {
        Some(count) => format!("{} of {count} pings answered", joiner.pings_answered),
        None => "the host's end marker never arrived".to_owned(),
    };
    checks.push(Check::new(
        Verdict::of(joiner.end.is_some()),
        "text_end_seen",
        end,
    ));
    checks.push(Check::new(
        Verdict::of(joiner.end.is_some() && joiner.pings.holds() && joiner.pongs.holds()),
        "text_exactly_once",
        format!(
            "pings missing={} duplicated={}; pongs duplicated={} unexpected={}",
            joiner.pings.missing,
            joiner.pings.duplicated,
            joiner.pongs.duplicated,
            joiner.pongs.unexpected
        ),
    ));
    checks.push(Check::new(
        Verdict::Info,
        "text_done_seen",
        yes_no(joiner.done_seen),
    ));
    errors_check(joiner.send_errors, joiner.read_errors, checks);
}

fn errors_check(send_errors: u32, read_errors: u32, checks: &mut Vec<Check>) {
    if send_errors > 0 || read_errors > 0 {
        checks.push(Check::new(
            Verdict::Info,
            "text_errors",
            format!("send={send_errors} read={read_errors}"),
        ));
    }
}

fn voice_checks(voice: &VoiceOutcome, host: bool, checks: &mut Vec<Check>) {
    checks.push(Check::new(
        Verdict::of(voice.joined && voice.link_connected_ms.is_some()),
        "voice_connected",
        format!("{} ms after the start", ms_text(voice.link_connected_ms)),
    ));
    if let Some(last) = voice.link_transitions.last() {
        checks.push(Check::new(Verdict::Info, "voice_link", last.state));
    }
    checks.push(Check::new(
        Verdict::Info,
        "voice_frames",
        format!(
            "submitted={} not_queued={} played={} received={} late={}",
            voice.frames_submitted,
            voice.frames_not_queued,
            voice.frames_played,
            voice.received_frames,
            voice.late_frames
        ),
    ));
    let due = voice.received_frames + voice.lost_frames;
    checks.push(Check::new(
        Verdict::of(loss_within(voice.lost_frames, due, VOICE_LOSS_PASS_PERCENT)),
        "voice_loss",
        format!("{} of {due} frames lost", voice.lost_frames),
    ));
    checks.push(Check::new(
        Verdict::Info,
        "voice_jitter",
        format!("max {} ms", voice.max_jitter_ms),
    ));
    let exchange = if host {
        Check::new(
            Verdict::of(voice.marker_rtt.count > 0),
            "voice_marker_round_trip",
            format!(
                "{}; {} bursts sent",
                rtt_text(&voice.marker_rtt),
                voice.bursts_sent
            ),
        )
    } else {
        Check::new(
            Verdict::Info,
            "voice_answers",
            format!(
                "{} bursts answered, {} onsets heard",
                voice.bursts_sent, voice.onsets_heard
            ),
        )
    };
    checks.push(exchange);
    if let Some(error) = &voice.error {
        checks.push(Check::new(Verdict::Fail, "voice_error", error.clone()));
    }
}

/// Whether some frames were due and at most `percent` of them were lost.
const fn loss_within(lost: u64, due: u64, percent: u64) -> bool {
    due > 0 && lost.saturating_mul(100) <= due.saturating_mul(percent)
}

#[derive(Serialize)]
struct PathReport<'a> {
    seconds: StateSeconds,
    first_connected_ms: Option<u64>,
    final_state: Option<&'static str>,
    path_changes: u64,
    transitions: &'a [Transition],
    dropped_transitions: u64,
    link_rtt: RttSummary,
}

#[derive(Serialize)]
struct OutageReport {
    start_ms: u64,
    end_ms: Option<u64>,
    reconnect_ms: Option<u64>,
}

#[derive(Serialize)]
struct MeasuredReport<'a> {
    peer_account_id: Option<String>,
    room_id: String,
    join_ms: u64,
    address_check: Option<&'static str>,
    measured_ms: u64,
    interrupted: bool,
    path: PathReport<'a>,
    outages: Vec<OutageReport>,
    relay_status_changes: &'a [NamedChange],
    local_address_changes: &'a [AddressChange],
    host_text: Option<&'a HostText>,
    joiner_text: Option<&'a JoinerText>,
    voice: Option<&'a VoiceOutcome>,
}

impl<'a> MeasuredReport<'a> {
    fn new(run: &'a Measured) -> Self {
        let timeline = &run.samples.timeline;
        Self {
            peer_account_id: run
                .peer_account
                .map(|account| super::encode_id(account.as_bytes())),
            room_id: super::encode_id(run.room_id.as_bytes()),
            join_ms: run.join_ms,
            address_check: run.address_check.map(AddressCheck::name),
            measured_ms: run.measured_ms,
            interrupted: run.interrupted,
            path: PathReport {
                seconds: timeline.seconds(),
                first_connected_ms: timeline.first_connected_ms(),
                final_state: timeline.last_state().map(PeerState::name),
                path_changes: timeline.path_changes(),
                transitions: timeline.transitions(),
                dropped_transitions: timeline.dropped_transitions(),
                link_rtt: RttSummary::from_samples(run.samples.link_rtts.clone()),
            },
            outages: timeline
                .outages()
                .iter()
                .map(|outage| OutageReport {
                    start_ms: outage.start_ms,
                    end_ms: outage.end_ms,
                    reconnect_ms: outage.reconnect_ms(),
                })
                .collect(),
            relay_status_changes: &run.samples.relay_changes,
            local_address_changes: &run.samples.address_changes,
            host_text: run.host_text.as_ref(),
            joiner_text: run.joiner_text.as_ref(),
            voice: run.voice.as_ref(),
        }
    }
}

/// The result file's content.
#[derive(Serialize)]
struct G4Result<'a> {
    format_version: u32,
    label: &'a str,
    role: &'static str,
    scenario: &'static str,
    result_kind: &'static str,
    counts_as_public_pass: bool,
    network: &'static str,
    relays: String,
    declared_networks: &'static str,
    planned_duration_s: u64,
    started_at_utc: String,
    local_account_id: String,
    measured: Option<MeasuredReport<'a>>,
    checks: &'a [Check],
}

impl<'a> G4Result<'a> {
    fn new(
        label: &'a str,
        role: &'static str,
        plan: &RunPlan,
        started_at_utc: String,
        local_account: AccountId,
        run: Option<&'a Measured>,
        checks: &'a [Check],
    ) -> Self {
        let kind = run.map_or(plan.kind, |run| effective_kind(plan, run));
        Self {
            format_version: RESULT_FORMAT_VERSION,
            label,
            role,
            scenario: plan.scenario.name(),
            result_kind: kind.name(),
            counts_as_public_pass: kind.counts_as_public_pass(),
            network: plan.network.name(),
            relays: relays_name(plan),
            declared_networks: match plan.declared_networks {
                NetworksArg::Same => "same",
                NetworksArg::Different => "different",
            },
            planned_duration_s: plan.duration.as_secs(),
            started_at_utc,
            local_account_id: super::encode_id(local_account.as_bytes()),
            measured: run.map(MeasuredReport::new),
            checks,
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: G4Command,
    }

    #[test]
    fn g4_cli_parses_host_join_and_relay() {
        let host = TestCli::try_parse_from([
            "g4",
            "host",
            "--scenario",
            "forced-relay",
            "--network",
            "relay-only",
            "--networks",
            "different",
            "--label",
            "win10",
        ])
        .unwrap();
        let G4Command::Host(args) = host.command else {
            panic!("host parses as host");
        };
        assert_eq!(args.scenario, Scenario::ForcedRelay);
        assert_eq!(args.network, NetworkArg::RelayOnly);
        assert_eq!(args.duration, 120);
        assert_eq!(args.relays, "default");

        let join = TestCli::try_parse_from([
            "g4",
            "join",
            "--scenario",
            "voice",
            "--networks",
            "same",
            "--label",
            "mac",
            "--invite-file",
            "invite.txt",
        ])
        .unwrap();
        assert!(matches!(
            join.command,
            G4Command::Join {
                invite: None,
                invite_file: Some(_),
                ..
            }
        ));

        let relay = TestCli::try_parse_from(["g4", "relay", "--bind", "0.0.0.0:3340"]).unwrap();
        assert!(matches!(
            relay.command,
            G4Command::Relay {
                duration: MAX_RELAY_SECS,
                ..
            }
        ));
    }

    #[test]
    fn g4_cli_parses_the_swarm_commands() {
        let watch = TestCli::try_parse_from([
            "g4",
            "watch",
            "--code",
            "ABCD-EFGH",
            "--label",
            "bot-01",
            "--help-relay",
            "false",
            "--upload-mbps",
            "2.5",
            "--trace",
        ])
        .unwrap();
        let G4Command::Watch(args) = watch.command else {
            panic!("watch parses as watch");
        };
        assert!(args.trace);
        assert_eq!(args.swarm.network, NetworkArg::Public);
        let relay = args.swarm.relay_settings();
        assert!(!relay.help_relay && !relay.privacy_mode);
        assert_eq!(relay.upload_estimate_bps, 2_500_000);
        assert!(args.swarm.plan().is_ok());

        let share = TestCli::try_parse_from([
            "g4",
            "share",
            "--join-link",
            "yapjoin1:x",
            "--label",
            "sharer",
            "--quality",
            "720p30",
        ])
        .unwrap();
        let G4Command::Share(args) = share.command else {
            panic!("share parses as share");
        };
        assert!(args.swarm.help_relay, "relaying is on by default");

        let both = TestCli::try_parse_from([
            "g4",
            "watch",
            "--code",
            "x",
            "--join-link",
            "y",
            "--label",
            "bot",
        ]);
        assert!(both.is_err());
        let neither = TestCli::try_parse_from(["g4", "watch", "--label", "bot"]).unwrap();
        let G4Command::Watch(args) = neither.command else {
            panic!("watch parses as watch");
        };
        assert!(args.swarm.plan().is_err(), "a bot needs a link or a code");

        let report = TestCli::try_parse_from(["g4", "swarm-report", "results"]).unwrap();
        assert!(matches!(report.command, G4Command::SwarmReport { .. }));
    }

    #[test]
    fn g4_cli_refuses_both_invite_forms() {
        let both = TestCli::try_parse_from([
            "g4",
            "join",
            "--scenario",
            "direct",
            "--networks",
            "different",
            "--label",
            "linux",
            "--invite",
            "x",
            "--invite-file",
            "y",
        ]);
        assert!(both.is_err());
        assert!(matches!(
            read_invite(None, None),
            Err(error) if error.to_string() == G4ArgsError::Invite.to_string()
        ));
    }

    #[test]
    fn g4_voice_loss_passes_within_the_bound_only() {
        assert!(loss_within(5, 100, 5));
        assert!(!loss_within(6, 100, 5));
        assert!(loss_within(0, 1, 5));
        assert!(!loss_within(0, 0, 5), "nothing received is no pass");
    }
}

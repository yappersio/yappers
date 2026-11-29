//! What `g4 watch` and `g4 share` share (`docs/operations/g4-real-network-kit.md`,
//! "Swarm watch"): the command line of one swarm bot, joining an existing
//! Space by a join link or a Space code, finding its voice channel, sitting
//! in it muted with the product's own voice engine, and the bot's results
//! directory. Unlike `g4 host|join`, a bot joins a Space somebody else
//! runs: a person in the desktop app, or a `g4 share` bot.

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use clap::{ArgAction, Args};
use hub_app::{
    LiveAudioMediaHandle, RelaySettings, ResolvedShortCode, ScopedJoinLink,
    ScopedJoinLinkRedemption, live_audio_media_channel,
};
use hub_core::{
    ids::{RoomChannelId, RoomId},
    room_scoped_control::RoomChannelType,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{Instant, Interval, MissedTickBehavior, interval_at},
};

use super::{
    CHANNELS_TIMEOUT, G4Error, MAX_JOIN_TIMEOUT_SECS, REDEEM_ATTEMPT_TIMEOUT, REDEEM_RETRY_PAUSE,
    SETUP_POLL,
    node::{G4Node, default_data_dir},
    relays_name,
    report::{utc_stamp, valid_label},
    scenario::{G4ArgsError, NetworkArg, NetworksArg, RunPlan, Scenario},
    stats::percentile,
    stopped,
};
use crate::commands::{encode_id, hub_key::current_time_ms};

/// Bumped whenever a bot's result file changes shape.
pub const SWARM_FORMAT_VERSION: u32 = 1;
/// Each bot's result file, inside its own directory.
pub const RESULT_FILE: &str = "result.json";
/// The most a bot's upload may be declared, in Mbit/s.
const MAX_UPLOAD_MBPS: f64 = 10_000.0;

/// The command line every swarm bot takes.
#[derive(Debug, Args)]
pub struct SwarmArgs {
    /// The Space's join link (`yapjoin1:...`).
    #[arg(long, conflicts_with = "code")]
    pub join_link: Option<String>,
    /// A Space code standing for the Space's join link.
    #[arg(long)]
    pub code: Option<String>,
    /// The voice channel, by name or by id; the first one this account may
    /// join when left out.
    #[arg(long)]
    pub channel: Option<String>,
    /// public (direct paths with relay help) or relay-only.
    #[arg(long, value_enum, default_value = "public")]
    pub network: NetworkArg,
    /// `default`, or one to three relay URLs separated by commas.
    #[arg(long, default_value = "default")]
    pub relays: String,
    /// The LAN address and port of a `g4 relay` on another machine, reached
    /// through a loopback forwarder.
    #[arg(long)]
    pub relay_via: Option<SocketAddr>,
    /// Seconds the bot stays in the channel once it joined it.
    #[arg(long, default_value_t = 120)]
    pub duration: u64,
    /// A new or empty directory for this bot's account; defaults to a new
    /// one under the system's temporary directory.
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
    /// The results root: this bot writes into its own `<results>/<label>`.
    #[arg(long, default_value = "g4-results")]
    pub results: PathBuf,
    /// This bot's name, unique in the swarm (letters, digits, - and _).
    #[arg(long)]
    pub label: String,
    /// A hub-mailbox route file (its --write-client-config) to use instead
    /// of an embedded mailbox.
    #[arg(long)]
    pub mailbox_config: Option<PathBuf>,
    /// Seconds to wait for the join, approval included.
    #[arg(long, default_value_t = 600)]
    pub join_timeout: u64,
    /// Whether this bot relays the stream to other viewers, as Settings >
    /// Voice > "Help relay streams" does.
    #[arg(long, default_value_t = true, action = ArgAction::Set)]
    pub help_relay: bool,
    /// What this bot's upload carries, in Mbit/s; the desktop's 10 when
    /// left out.
    #[arg(long)]
    pub upload_mbps: Option<f64>,
}

impl SwarmArgs {
    /// Checks the command line, returning the run's transport plan.
    pub fn plan(&self) -> Result<RunPlan, G4Error> {
        if !valid_label(&self.label) {
            return Err(G4ArgsError::Label.into());
        }
        if self.join_link.is_none() && self.code.is_none() {
            return Err("give one of --join-link and --code".into());
        }
        if let Some(mbps) = self.upload_mbps
            && !(mbps > 0.0 && mbps <= MAX_UPLOAD_MBPS)
        {
            return Err(
                format!("--upload-mbps must be above 0 and at most {MAX_UPLOAD_MBPS}").into(),
            );
        }
        // A bot's transport follows the voice scenario's rules.
        Ok(RunPlan::new(
            Scenario::Voice,
            self.network,
            &self.relays,
            self.relay_via,
            NetworksArg::Same,
            self.duration,
        )?)
    }

    /// The relay settings the flags ask for; privacy mode stays off.
    pub fn relay_settings(&self) -> RelaySettings {
        let defaults = RelaySettings::default();
        RelaySettings {
            help_relay: self.help_relay,
            privacy_mode: false,
            upload_estimate_bps: self
                .upload_mbps
                .map_or(defaults.upload_estimate_bps, |mbps| {
                    (mbps * 1_000_000.0) as u64
                }),
        }
    }

    /// This bot's results directory, made empty of an earlier run's result.
    pub fn bot_dir(&self) -> Result<PathBuf, G4Error> {
        let dir = self.results.join(&self.label);
        fs::create_dir_all(&dir)?;
        let _ = fs::remove_file(dir.join(RESULT_FILE));
        Ok(dir)
    }

    pub fn join_timeout(&self) -> Duration {
        Duration::from_secs(self.join_timeout.clamp(1, MAX_JOIN_TIMEOUT_SECS))
    }
}

/// What every bot's result file starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotHeader {
    pub format_version: u32,
    /// `watch` or `share`.
    pub role: String,
    pub label: String,
    pub started_at_utc: String,
    pub local_account_id: String,
    pub network: String,
    pub relays: String,
    pub help_relay: bool,
    pub upload_estimate_bps: u64,
    pub planned_duration_s: u64,
}

/// One bot, started: its account's node, its directory and its result
/// file's header.
pub struct Bot {
    pub node: G4Node,
    pub dir: PathBuf,
    pub header: BotHeader,
}

impl Bot {
    /// Checks `args`, then starts a fresh account for a `role` bot with the
    /// relay settings the flags ask for.
    pub async fn start(args: &SwarmArgs, role: &str) -> Result<Self, G4Error> {
        let plan = args.plan()?;
        let stamp = utc_stamp(current_time_ms()? / 1_000);
        let dir = args.bot_dir()?;
        let data_dir = args
            .data_dir
            .clone()
            .unwrap_or_else(|| default_data_dir(&format!("{}-{role}-{stamp}", args.label)));
        println!(
            "g4: {role} bot {} network={} relays={}",
            args.label,
            plan.network.name(),
            relays_name(&plan)
        );
        println!("g4: fresh account in {}", data_dir.display());
        let node = G4Node::start(&plan, &data_dir, args.mailbox_config.as_deref()).await?;
        let relay = args.relay_settings();
        node.app.screen_share().set_relay_settings(relay);
        let header = BotHeader {
            format_version: SWARM_FORMAT_VERSION,
            role: role.to_owned(),
            label: args.label.clone(),
            started_at_utc: stamp,
            local_account_id: encode_id(node.account_id.as_bytes()),
            network: plan.network.name().to_owned(),
            relays: relays_name(&plan),
            help_relay: relay.help_relay,
            upload_estimate_bps: relay.upload_estimate_bps,
            planned_duration_s: plan.duration.as_secs(),
        };
        Ok(Self { node, dir, header })
    }
}

/// Tells `stop` once Ctrl+C is pressed.
pub fn stop_on_ctrl_c(stop: &Arc<watch::Sender<bool>>) -> JoinHandle<()> {
    let stop = Arc::clone(stop);
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!("g4: interrupted; stopping and writing what was measured");
            stop.send_replace(true);
        }
    })
}

/// A tick once a second, the first a second from now; a late one delays
/// the rest.
pub fn every_second() -> Interval {
    let second = Duration::from_secs(1);
    let mut ticks = interval_at(Instant::now() + second, second);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticks
}

/// Microseconds since the Unix epoch on this machine's clock.
pub fn unix_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
        })
}

/// A bot's place in the voice channel, and how long getting there took.
pub struct SwarmSeat {
    pub join_ms: u64,
    /// Keeps the voice session's media alive while the bot sits in the
    /// channel.
    pub media: LiveAudioMediaHandle,
}

impl SwarmSeat {
    /// Leaves the voice channel.
    pub fn leave(self, node: &G4Node) {
        self.media.stop();
        if let Err(error) = node.app.scoped_rooms().leave_voice() {
            eprintln!("g4: leaving the voice channel failed: {error}");
        }
    }
}

/// Joins the Space by the link or code `args` name, waiting for an approval
/// until `--join-timeout`; the Space and how long joining took.
pub async fn join_space(
    node: &mut G4Node,
    args: &SwarmArgs,
    stop: &mut watch::Receiver<bool>,
) -> Result<(RoomId, u64), G4Error> {
    let started = Instant::now();
    let deadline = started + args.join_timeout();
    let link = match (&args.join_link, &args.code) {
        (Some(text), _) => ScopedJoinLink::parse(text.trim())?,
        (None, Some(code)) => resolve_code(node, code, deadline, stop).await?,
        (None, None) => return Err("give one of --join-link and --code".into()),
    };
    let room_id = redeem(node, &link, &args.label, deadline, stop).await?;
    Ok((room_id, super::ms_since(started)))
}

/// Joins the Space, finds its voice channel and sits in it muted.
pub async fn take_seat(
    node: &mut G4Node,
    args: &SwarmArgs,
    stop: &mut watch::Receiver<bool>,
) -> Result<SwarmSeat, G4Error> {
    let started = Instant::now();
    let (room_id, _) = join_space(node, args, stop).await?;
    println!("g4: joined; waiting for the voice channel");
    let channel_id = voice_channel(node, room_id, args.channel.as_deref(), stop).await?;
    let rooms = node.app.scoped_rooms();
    rooms.join_voice(&node.device, room_id, channel_id)?;
    let (media, io) = live_audio_media_channel();
    if let Err(error) = rooms.attach_voice_media(io) {
        let _ = rooms.leave_voice();
        return Err(error.into());
    }
    rooms.set_voice_flags(true, false)?;
    let join_ms = super::ms_since(started);
    println!("g4: in the voice channel, muted, {join_ms} ms after the start");
    Ok(SwarmSeat { join_ms, media })
}

/// The join link a Space code stands for, retrying until `deadline`.
async fn resolve_code(
    node: &mut G4Node,
    code: &str,
    deadline: Instant,
    stop: &mut watch::Receiver<bool>,
) -> Result<ScopedJoinLink, G4Error> {
    loop {
        let attempt = tokio::time::timeout(
            REDEEM_ATTEMPT_TIMEOUT,
            node.supervisor.resolve_short_code(code, current_time_ms()?),
        );
        let outcome = tokio::select! {
            () = stopped(stop) => return Err("interrupted before the code resolved".into()),
            outcome = attempt => outcome,
        };
        match outcome {
            Ok(Ok(ResolvedShortCode::SpaceJoin { link_text })) => {
                return Ok(ScopedJoinLink::parse(&link_text)?);
            }
            Ok(Ok(ResolvedShortCode::SpaceInvite { .. })) => {
                return Err("the code stands for an invite, which names one account; \
                            use a code of the Space's join link, or --join-link"
                    .into());
            }
            Ok(Ok(ResolvedShortCode::FriendInvite { .. })) => {
                return Err("the code is a friend code, not a Space code".into());
            }
            Ok(Ok(ResolvedShortCode::BotAdd { .. })) => {
                return Err("the code is a bot add code, not a Space code".into());
            }
            Ok(Err(error)) => eprintln!("g4: resolving the code failed ({error}); retrying"),
            Err(_) => eprintln!("g4: resolving the code timed out; retrying"),
        }
        if Instant::now() >= deadline {
            return Err("the code did not resolve within --join-timeout".into());
        }
        tokio::select! {
            () = stopped(stop) => return Err("interrupted before the code resolved".into()),
            () = tokio::time::sleep(REDEEM_RETRY_PAUSE) => {}
        }
    }
}

/// Redeems `link` until the Space admits this account, waiting while it
/// holds the request for approval, until `deadline`.
async fn redeem(
    node: &G4Node,
    link: &ScopedJoinLink,
    label: &str,
    deadline: Instant,
    stop: &mut watch::Receiver<bool>,
) -> Result<RoomId, G4Error> {
    let mut pending = false;
    loop {
        let attempt = tokio::time::timeout(
            REDEEM_ATTEMPT_TIMEOUT,
            node.supervisor
                .redeem_scoped_join_link(link.clone(), Some(label.to_owned()), None),
        );
        let outcome = tokio::select! {
            () = stopped(stop) => return Err("interrupted before joining".into()),
            outcome = attempt => outcome,
        };
        match outcome {
            Ok(Ok(Ok(ScopedJoinLinkRedemption::Joined(room_id)))) => return Ok(room_id),
            Ok(Ok(Ok(ScopedJoinLinkRedemption::RequestPending(_)))) => {
                if !pending {
                    println!(
                        "g4: the Space holds the join for approval; approve \"{label}\" in its \
                         join requests (waiting until --join-timeout)"
                    );
                    pending = true;
                }
            }
            Ok(Ok(Ok(ScopedJoinLinkRedemption::Queued(_)))) => {
                eprintln!("g4: no member answered the link; retrying");
            }
            Ok(Ok(Err(error))) => eprintln!("g4: joining failed ({error}); retrying"),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => eprintln!("g4: joining timed out; retrying"),
        }
        if Instant::now() >= deadline {
            return Err(if pending {
                "the join request was not approved within --join-timeout".into()
            } else {
                "could not join within --join-timeout".into()
            });
        }
        tokio::select! {
            () = stopped(stop) => return Err("interrupted before joining".into()),
            () = tokio::time::sleep(REDEEM_RETRY_PAUSE) => {}
        }
    }
}

/// The voice channel named `wanted` (by name or id), or the first one, that
/// this account may join, once it is known here.
async fn voice_channel(
    node: &G4Node,
    room_id: RoomId,
    wanted: Option<&str>,
    stop: &mut watch::Receiver<bool>,
) -> Result<RoomChannelId, G4Error> {
    let deadline = Instant::now() + CHANNELS_TIMEOUT;
    loop {
        let channels = node
            .app
            .scoped_rooms()
            .channels(room_id)
            .unwrap_or_default();
        let found = channels.iter().find(|channel| {
            channel.channel_type == RoomChannelType::VOICE
                && channel.voice_standing.is_some()
                && wanted.is_none_or(|wanted| {
                    channel.name.as_str() == wanted
                        || encode_id(channel.channel_id.as_bytes()) == wanted.to_ascii_lowercase()
                })
        });
        if let Some(channel) = found {
            return Ok(channel.channel_id);
        }
        if Instant::now() >= deadline {
            return Err(match wanted {
                Some(wanted) => format!("no voice channel \"{wanted}\" this account may join"),
                None => "no voice channel this account may join".to_owned(),
            }
            .into());
        }
        tokio::select! {
            () = stopped(stop) => return Err("interrupted before the channel arrived".into()),
            () = tokio::time::sleep(SETUP_POLL) => {}
        }
    }
}

/// Writes `value` as `<dir>/result.json`, UTF-8 without a byte order mark.
pub fn write_result<T: Serialize>(dir: &Path, value: &T) -> Result<(), G4Error> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    fs::write(dir.join(RESULT_FILE), json)?;
    Ok(())
}

/// Nearest-rank percentiles of a set of samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spread {
    pub count: usize,
    pub min: Option<u64>,
    pub p5: Option<u64>,
    pub p50: Option<u64>,
    pub p95: Option<u64>,
    pub p99: Option<u64>,
    pub max: Option<u64>,
}

impl Spread {
    #[must_use]
    pub fn from_samples(mut samples: Vec<u64>) -> Self {
        samples.sort_unstable();
        Self {
            count: samples.len(),
            min: samples.first().copied(),
            p5: percentile(&samples, 5),
            p50: percentile(&samples, 50),
            p95: percentile(&samples, 95),
            p99: percentile(&samples, 99),
            max: samples.last().copied(),
        }
    }

    /// `p50/p95/p99/max` divided by `divisor`, `-` for none.
    #[must_use]
    pub fn text(&self, divisor: u64) -> String {
        let value = |value: Option<u64>| match value {
            Some(value) => (value / divisor.max(1)).to_string(),
            None => "-".to_owned(),
        };
        format!(
            "{}/{}/{}/{}",
            value(self.p50),
            value(self.p95),
            value(self.p99),
            value(self.max)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g4_spread_takes_nearest_rank_percentiles() {
        let spread = Spread::from_samples((1..=100).rev().collect());
        assert_eq!(spread.count, 100);
        assert_eq!(
            (
                spread.min, spread.p5, spread.p50, spread.p95, spread.p99, spread.max
            ),
            (Some(1), Some(5), Some(50), Some(95), Some(99), Some(100))
        );
        assert_eq!(spread.text(10), "5/9/9/10");
        assert_eq!(Spread::from_samples(Vec::new()).text(1), "-/-/-/-");
    }
}

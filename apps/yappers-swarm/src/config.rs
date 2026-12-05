//! The scenario configuration. Every field has a default (the full run); a
//! JSON file given with `--config` is merged over the preset field by field,
//! so it names only what it changes. `--smoke` starts from [`Config::smoke`].
//! The effective configuration is written to the run directory.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// n0's public EU relay (iroh 1.3 `defaults::prod::EU_RELAY_HOSTNAME`). It is
/// deliberately not one of this build's own `*.relay.yappers.io` relays.
pub const DEFAULT_SPACE_RELAY: &str = "https://euc1-1.relay.n0.iroh.link.";

pub mod bloat;
pub mod busy;
pub mod chaos;
pub mod faults;
pub mod intensive;
pub mod life;
pub mod mirror;
pub mod moderation;
pub mod spam;
pub use bloat::BloatConfig;
pub use busy::BusyConfig;
pub use chaos::ChaosConfig;
pub use faults::FaultsConfig;
pub use intensive::IntensiveConfig;
pub use life::{LifeConfig, LifeWeights};
pub use mirror::MirrorConfig;
pub use moderation::ModerationConfig;
pub use spam::SpamConfig;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Opt-in post-convergence coverage ranks; leaves preset runtimes unchanged.
    pub coverage: Vec<u8>,
    /// The public relay `relay_route` (rank 56) pins in its Space: an n0
    /// relay, not one of this build's own.
    pub space_relay: String,
    /// One same-code approval retry; disable when proving product recovery.
    pub pairing_approval_retry: bool,
    /// The seed of the action plan: the same seed and configuration give the
    /// same plan (`plan.json`).
    pub seed: u64,
    /// Devices pinned to a host name from the `--hosts` file; the rest are
    /// placed by the hosts' weights from the seed.
    #[serde(default)]
    pub host_pins: BTreeMap<String, String>,
    /// The devices across machines suite: every coverage device not pinned in `host_pins`
    /// goes to a host by its account and device number (`orch::hosts::spread_pin`), so one
    /// account's devices, and a restorer and its original, sit on different machines.
    #[serde(default)]
    pub coverage_spread: bool,
    pub people: PeopleConfig,
    pub friends: FriendsConfig,
    pub dms: DmConfig,
    pub spaces: SpaceConfig,
    pub activity: ActivityConfig,
    pub churn: ChurnConfig,
    pub convergence: ConvergenceConfig,
    pub timeouts: TimeoutConfig,
    pub network: NetworkConfig,
    pub verify: VerifyConfig,
    pub resources: ResourceConfig,
    pub voice: VoiceConfig,
    /// The spammer bots (`config::spam`), off unless `--spam-smoke` or a
    /// configuration turns them on.
    pub spam: SpamConfig,
    /// The fault schedule (`config::faults`), off unless `--faults` or a
    /// configuration turns it on.
    pub faults: FaultsConfig,
    /// Random activity and offline/online episodes with catch-up checks
    /// (`config::chaos`), off unless `--chaos` or a configuration turns them
    /// on.
    pub chaos: ChaosConfig,
    /// A Space's word filter and its review queue (`config::moderation`),
    /// on except in `--faults`.
    pub moderation: ModerationConfig,
    /// A Space mirror on dedicated bots (`config::mirror`), on in the full
    /// preset, `--chaos` and `--mirror-smoke`.
    pub mirror: MirrorConfig,
    /// The bloat scenario (`config::bloat`), off unless `--bloat` or
    /// `--bloat-quick` turns it on.
    pub bloat: BloatConfig,
    /// The life scenario (`config::life`), off unless `--life` turns it on.
    pub life: LifeConfig,
    /// The intensive run (`config::intensive`), off unless `--intensive`
    /// turns it on.
    pub intensive: IntensiveConfig,
    /// The busy Space (`config::busy`), off unless `--busy` turns it on.
    pub busy: BusyConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PeopleConfig {
    /// People with one account on several devices, paired through the real
    /// pairing flow.
    pub multi_device: u32,
    /// Devices each multi-device person has (2 or 3).
    pub devices_per_multi: u32,
    /// People with two accounts, each on its own device.
    pub two_accounts: u32,
    /// People with one account on one device.
    pub single: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FriendsConfig {
    /// Mean friends per account in the random graph.
    pub per_account: f64,
    /// Chance that a two-account person's accounts befriend each other.
    pub alt_pair_prob: f64,
    /// How requests are made: shares of short codes (over pkarr), permanent
    /// `YAPPERS:` codes and long friend invites. Normalized.
    pub short_code_share: f64,
    pub permanent_code_share: f64,
    pub invite_share: f64,
    /// Share of friendships formed during the activity window instead of
    /// before it (their requests can meet an offline device).
    pub late_share: f64,
    /// Requests the target declines (ignores).
    pub declines: u32,
    /// One friend blocks another mid-run, unblocks, and they befriend again.
    pub block_unblock: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DmConfig {
    /// DMs sent during the activity window, over all friend pairs.
    pub messages: u32,
    pub attachment_prob: f64,
    /// Chance an attachment DM carries a second file.
    pub second_file_prob: f64,
    pub attachment_min_bytes: u64,
    pub attachment_max_bytes: u64,
    /// Exponent of the log-uniform size draw; larger skews toward small.
    pub attachment_size_skew: f64,
    pub edit_prob: f64,
    pub delete_prob: f64,
    pub react_prob: f64,
    /// Chance that a multi-device sender edits from another of its devices
    /// than the one that sent.
    pub cross_device_edit_prob: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpaceConfig {
    pub count: u32,
    /// Extra text channels beyond the default ones, drawn in this range.
    pub extra_channels_min: u32,
    pub extra_channels_max: u32,
    /// Share of all accounts that join each Space (besides its owner).
    pub member_share: f64,
    /// Share of Spaces whose history policy is `from_grant` (the rest
    /// `all_retained`).
    pub from_grant_share: f64,
    /// Share of members who join during the activity window.
    pub late_join_share: f64,
    /// Share of members who join through a join link (the rest through a
    /// friend's targeted invite); of those, the share whose link asks for
    /// approval.
    pub link_join_share: f64,
    pub approval_link_share: f64,
    /// Channel messages sent during the activity window, over all Spaces.
    pub messages: u32,
    pub attachment_prob: f64,
    pub edit_prob: f64,
    pub delete_prob: f64,
    pub react_prob: f64,
    pub pins_per_space: u32,
    /// Spaces where the owner defines a role and assigns it to a member.
    pub role_changes: u32,
    pub kicks: u32,
    pub leaves: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActivityConfig {
    /// Length of the activity window (DMs, channel traffic, late joins, the
    /// block, churn).
    pub duration_s: u64,
    /// Actions running at once across all bots.
    pub max_concurrent_actions: u32,
    /// Bots spawned at once at startup.
    pub spawn_parallelism: u32,
    /// Pause between two of those spawns (0: all at once); the bloat
    /// preset sets it on the operator's pkarr relay.
    pub spawn_interval_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChurnConfig {
    pub enabled: bool,
    /// Share of devices that go offline at some point of the activity window.
    pub device_share: f64,
    /// Offline periods per churned device.
    pub cycles: u32,
    pub min_offline_s: u64,
    pub max_offline_s: u64,
    /// Share of offline periods that start with a hard kill (TerminateProcess,
    /// kill -9); the rest quit gracefully (network shutdown, then exit).
    pub kill_share: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConvergenceConfig {
    /// How long every device may take to show what it should once traffic
    /// stopped and every bot is back online.
    pub timeout_s: u64,
    /// Pause between verification rounds while waiting.
    pub poll_s: u64,
    /// Settle time after the activity window before the first round.
    pub settle_s: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimeoutConfig {
    /// Any command without a longer timeout below.
    pub command_s: u64,
    /// Sends and fetches that carry files.
    pub attachment_s: u64,
    /// A bot's start until its `ready` event.
    pub startup_s: u64,
    /// A joiner's pairing until its account is ready.
    pub pairing_s: u64,
    /// A friend request until the target device lists it.
    pub request_arrival_s: u64,
    /// The health probe after a command timed out; a bot that misses it too
    /// is killed and restarted as hung.
    pub ping_s: u64,
    /// A full view dump.
    pub dump_s: u64,
    /// How long a failing action is retried before it counts as failed.
    pub action_retry_s: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    /// `public` (the app's production relays and address lookup, on the
    /// pkarr relay `pkarr` names) or `local_only` (loopback only; short
    /// codes are then not used).
    pub mode: String,
    /// The operator mailbox the bots name: `production` (the route file the
    /// app bundles, `operator_mailbox_file`), `local` (a hub-mailbox service
    /// this orchestrator runs in process for the run), or `file:<path>` (any
    /// route file `hub-mailbox --write-client-config` wrote).
    pub mailbox: String,
    /// The pkarr relay the bots publish their address records and short
    /// codes to and look them up on: `local` (a loopback pkarr relay this
    /// orchestrator runs for the run, the default: every bot runs on this
    /// machine, behind its one IP address, and the operator's relay takes
    /// two writes from one address at once, then one every four seconds) or
    /// `public` (the operator's relay, as the app). Unused on `local_only`.
    pub pkarr: String,
    /// The production mailbox catalog; empty means the repository's bundled
    /// `apps/desktop/src-tauri/operator/mailbox-catalog.json` (eu-1 and us-1).
    pub operator_mailbox_file: String,
    /// Tokio worker threads per bot.
    pub bot_worker_threads: u32,
    /// The bots' tracing filter (`RUST_LOG` syntax).
    pub bot_log_filter: String,
    /// Sets `HUB_TRACE_LATENCY` for the bots (latency trace lines in their logs).
    pub trace_latency: bool,
    /// Which paths the bots' connections may take (`hub_net::swarm_hooks::PathMode`):
    /// `default` (the product's), `relay` (every byte through a relay) or `direct` (no relay
    /// at all). Every rank and the base run fail when a byte went the other way.
    pub path_mode: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerifyConfig {
    /// Share of the (attachment, device) pairs that fetch and hash the file;
    /// 1 fetches every expected file on every device.
    pub attachment_share: f64,
    /// An action that still failed after its retries fails the run.
    pub fail_on_action_errors: bool,
}

/// Voice in the activity window: per voice Space, one designated speaker per
/// voice channel in use sends a synthetic burst signal for the whole voice
/// window; listener devices join, stay, mute and unmute, switch channels and
/// leave at random.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceConfig {
    pub enabled: bool,
    /// Spaces with voice traffic.
    pub spaces: u32,
    /// A second voice channel per voice Space, which listeners switch to.
    pub second_channel: bool,
    /// The voice window within the activity window, as shares of it.
    pub start_share: f64,
    pub end_share: f64,
    /// Listener sessions planned per voice channel.
    pub sessions_per_channel: u32,
    pub stay_min_s: u64,
    pub stay_max_s: u64,
    /// Sessions that join and leave within a few seconds.
    pub quick_share: f64,
    /// Sessions that move to the other voice channel halfway.
    pub switch_share: f64,
    /// Sessions that mute and unmute once.
    pub mute_share: f64,
    /// Keep the app's default AI noise suppression on the speakers.
    pub speaker_noise_suppression: bool,
    /// Not counted after a listener or the speaker joins.
    pub join_grace_ms: u64,
    /// Windows shorter than this (after the grace) are not scored.
    pub min_window_s: u64,
    /// A window on a direct path losing more than this fails the run.
    pub max_loss_pct_direct: f64,
    /// The same on a relayed path; it fails the run only with
    /// `fail_on_relay_loss`.
    pub max_loss_pct_relay: f64,
    pub fail_on_relay_loss: bool,
    /// How long after a join or leave every device must list the channel's
    /// participants correctly.
    pub membership_converge_s: u64,
    /// The same for an observer that was down (churned) within
    /// `membership_converge_s` of the change: it missed the live state and
    /// may show a leaver until the state expires (the app's 75 s voice state
    /// expiry, plus a census interval).
    pub missed_change_s: u64,
    /// How often member devices are asked who is in each voice channel.
    pub census_interval_s: u64,
    /// Devices asked per Space each census round.
    pub census_observers: u32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            spaces: 2,
            second_channel: true,
            start_share: 0.15,
            end_share: 0.85,
            sessions_per_channel: 8,
            stay_min_s: 30,
            stay_max_s: 120,
            quick_share: 0.2,
            switch_share: 0.2,
            mute_share: 0.4,
            speaker_noise_suppression: true,
            join_grace_ms: 3_000,
            min_window_s: 10,
            max_loss_pct_direct: 5.0,
            max_loss_pct_relay: 10.0,
            fail_on_relay_loss: false,
            membership_converge_s: 20,
            missed_change_s: 85,
            census_interval_s: 5,
            census_observers: 8,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResourceConfig {
    pub sample_interval_s: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pairing_approval_retry: true,
            seed: 1,
            host_pins: BTreeMap::new(),
            coverage_spread: false,
            people: PeopleConfig::default(),
            friends: FriendsConfig::default(),
            dms: DmConfig::default(),
            spaces: SpaceConfig::default(),
            coverage: Vec::new(),
            space_relay: DEFAULT_SPACE_RELAY.to_owned(),
            activity: ActivityConfig::default(),
            churn: ChurnConfig::default(),
            convergence: ConvergenceConfig::default(),
            timeouts: TimeoutConfig::default(),
            network: NetworkConfig::default(),
            verify: VerifyConfig::default(),
            resources: ResourceConfig::default(),
            voice: VoiceConfig::default(),
            spam: SpamConfig::default(),
            faults: FaultsConfig::default(),
            chaos: ChaosConfig::default(),
            moderation: ModerationConfig::default(),
            mirror: MirrorConfig::default(),
            bloat: BloatConfig::default(),
            life: LifeConfig::default(),
            intensive: IntensiveConfig::default(),
            busy: BusyConfig::default(),
        }
    }
}

impl Default for PeopleConfig {
    fn default() -> Self {
        Self {
            multi_device: 8,
            devices_per_multi: 3,
            two_accounts: 6,
            single: 20,
        }
    }
}

impl Default for FriendsConfig {
    fn default() -> Self {
        Self {
            per_account: 5.0,
            alt_pair_prob: 0.7,
            short_code_share: 0.4,
            permanent_code_share: 0.3,
            invite_share: 0.3,
            late_share: 0.2,
            declines: 3,
            block_unblock: true,
        }
    }
}

impl Default for DmConfig {
    fn default() -> Self {
        Self {
            messages: 600,
            attachment_prob: 0.15,
            second_file_prob: 0.2,
            attachment_min_bytes: 10 * 1024,
            attachment_max_bytes: 20 * 1024 * 1024,
            attachment_size_skew: 3.0,
            edit_prob: 0.1,
            delete_prob: 0.05,
            react_prob: 0.2,
            cross_device_edit_prob: 0.5,
        }
    }
}

impl Default for SpaceConfig {
    fn default() -> Self {
        Self {
            count: 6,
            extra_channels_min: 0,
            extra_channels_max: 2,
            member_share: 0.45,
            from_grant_share: 0.5,
            late_join_share: 0.3,
            link_join_share: 0.4,
            approval_link_share: 0.3,
            messages: 600,
            attachment_prob: 0.1,
            edit_prob: 0.08,
            delete_prob: 0.04,
            react_prob: 0.2,
            pins_per_space: 1,
            role_changes: 2,
            kicks: 1,
            leaves: 1,
        }
    }
}

impl Default for ActivityConfig {
    fn default() -> Self {
        Self {
            duration_s: 900,
            max_concurrent_actions: 16,
            spawn_parallelism: 6,
            spawn_interval_ms: 0,
        }
    }
}

impl Default for ChurnConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            device_share: 0.2,
            cycles: 1,
            min_offline_s: 30,
            max_offline_s: 120,
            kill_share: 0.75,
        }
    }
}

impl Default for ConvergenceConfig {
    fn default() -> Self {
        Self {
            timeout_s: 300,
            poll_s: 20,
            settle_s: 10,
        }
    }
}

impl Default for TimeoutConfig {
    fn default() -> Self {
        Self {
            command_s: 120,
            attachment_s: 600,
            startup_s: 120,
            pairing_s: 240,
            request_arrival_s: 240,
            ping_s: 20,
            dump_s: 300,
            action_retry_s: 240,
        }
    }
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            mode: "public".to_owned(),
            mailbox: "production".to_owned(),
            pkarr: "local".to_owned(),
            operator_mailbox_file: String::new(),
            bot_worker_threads: 4,
            // The app's own "Save logs" filter, plus the latency trace and
            // the harness's lines.
            bot_log_filter: "warn,hub_app=info,hub_desktop_lib=info,hub_latency=info,swarm=info"
                .to_owned()
                + ",mainline=error",
            trace_latency: false,
            path_mode: "default".to_owned(),
        }
    }
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            attachment_share: 1.0,
            fail_on_action_errors: true,
        }
    }
}

impl Default for ResourceConfig {
    fn default() -> Self {
        Self {
            sample_interval_s: 5,
        }
    }
}

impl Config {
    /// About 5 people on 8 processes, done in a few minutes.
    #[must_use]
    pub fn smoke() -> Self {
        let mut config = Self {
            people: PeopleConfig {
                multi_device: 1,
                devices_per_multi: 3,
                two_accounts: 1,
                single: 3,
            },
            ..Self::default()
        };
        config.friends.per_account = 3.0;
        config.friends.declines = 1;
        config.friends.late_share = 0.2;
        config.dms.messages = 40;
        config.dms.attachment_prob = 0.25;
        config.dms.attachment_max_bytes = 4 * 1024 * 1024;
        config.spaces.count = 2;
        config.spaces.member_share = 0.7;
        config.spaces.messages = 40;
        config.spaces.attachment_prob = 0.2;
        config.spaces.role_changes = 1;
        config.activity.duration_s = 150;
        config.activity.max_concurrent_actions = 8;
        config.churn.device_share = 0.25;
        config.churn.min_offline_s = 30;
        config.churn.max_offline_s = 60;
        config.convergence.timeout_s = 240;
        config.convergence.poll_s = 15;
        // One voice channel, its speaker and two listeners for about a minute.
        config.voice.spaces = 1;
        config.voice.second_channel = false;
        config.voice.start_share = 0.2;
        config.voice.end_share = 0.65;
        config.voice.sessions_per_channel = 2;
        config.voice.stay_min_s = 40;
        config.voice.stay_max_s = 55;
        config.voice.quick_share = 0.0;
        config.voice.switch_share = 0.0;
        config.voice.mute_share = 0.5;
        // The mirror step has its own small preset (`--mirror-smoke`); the
        // smoke stays a few minutes.
        config.mirror.enabled = false;
        config
    }

    /// The mirror step alone (`--mirror-smoke`): its six dedicated bots
    /// beside a main plan of two people on two devices with one Space and a
    /// little traffic; churn, voice and moderation off. About 10 to 15
    /// minutes.
    #[must_use]
    pub fn mirror_smoke() -> Self {
        let mut config = Self::smoke();
        config.people = PeopleConfig {
            multi_device: 0,
            devices_per_multi: 2,
            two_accounts: 0,
            single: 2,
        };
        config.friends.per_account = 1.0;
        config.friends.declines = 0;
        config.friends.late_share = 0.0;
        config.friends.block_unblock = false;
        config.dms.messages = 10;
        config.dms.attachment_prob = 0.1;
        config.spaces.count = 1;
        config.spaces.member_share = 1.0;
        config.spaces.late_join_share = 0.0;
        config.spaces.messages = 10;
        config.spaces.pins_per_space = 0;
        config.spaces.role_changes = 0;
        config.spaces.kicks = 0;
        config.spaces.leaves = 0;
        config.activity.duration_s = 120;
        config.churn.enabled = false;
        config.voice.enabled = false;
        config.moderation.enabled = false;
        config.mirror.enabled = true;
        config.convergence.timeout_s = 180;
        config
    }

    /// The smoke preset with the spammer bots on (`--spam-smoke`).
    #[must_use]
    pub fn spam_smoke() -> Self {
        Self {
            spam: SpamConfig::smoke(),
            ..Self::smoke()
        }
    }

    /// The smoke population with the fault schedule (`--faults`): churn and
    /// voice off (the faults take their place), an activity window long
    /// enough for the long-offline fault, the smoke's traffic spread over it.
    #[must_use]
    pub fn faults() -> Self {
        let mut config = Self::smoke();
        config.faults.enabled = true;
        // The fault schedule moves the main plan's actions out of its
        // faults' way; the moderation step's are not moved, so it stays off.
        config.moderation.enabled = false;
        config.mirror.enabled = false;
        config.churn.enabled = false;
        config.voice.enabled = false;
        config.activity.duration_s = 480;
        config.dms.messages = 60;
        config.spaces.messages = 60;
        config.convergence.timeout_s = 300;
        config
    }

    /// The chaos preset (`--chaos`): 12 people on 24 devices (5 with three
    /// paired devices, 2 with two accounts, 5 on one device), 4 Spaces, a
    /// 35-minute activity window of seeded random actions from every online
    /// device instead of the fixed DM and channel counts, and the episodes
    /// with their catch-up checks in place of churn. Voice and the block
    /// flow are off.
    #[must_use]
    pub fn chaos() -> Self {
        let mut config = Self {
            people: PeopleConfig {
                multi_device: 5,
                devices_per_multi: 3,
                two_accounts: 2,
                single: 5,
            },
            ..Self::default()
        };
        config.chaos.enabled = true;
        config.moderation = ModerationConfig::chaos();
        config.friends.per_account = 4.0;
        config.friends.declines = 1;
        config.friends.late_share = 0.15;
        config.friends.block_unblock = false;
        // The random activity replaces the fixed traffic and governance.
        config.dms.messages = 0;
        config.dms.attachment_max_bytes = 4 * 1024 * 1024;
        config.spaces.count = 4;
        config.spaces.extra_channels_max = 1;
        config.spaces.member_share = 0.6;
        config.spaces.late_join_share = 0.2;
        config.spaces.messages = 0;
        config.spaces.pins_per_space = 0;
        config.spaces.role_changes = 0;
        config.spaces.kicks = 0;
        config.spaces.leaves = 0;
        config.activity.duration_s = 2_100;
        config.activity.max_concurrent_actions = 12;
        config.churn.enabled = false;
        config.voice.enabled = false;
        config.convergence.timeout_s = 300;
        config
    }

    /// The life preset (`--life`, profile `life-default`): 40 people on 54
    /// devices over 30 minutes, their seeded social loop in place of the
    /// fixed DM and channel counts. The ordinary setup still creates the
    /// accounts and pairs the devices; the life loop makes the friends,
    /// Spaces and groups.
    #[must_use]
    pub fn life() -> Self {
        let mut config = Self {
            people: PeopleConfig {
                multi_device: 8,
                devices_per_multi: 2,
                two_accounts: 6,
                single: 26,
            },
            ..Self::default()
        };
        config.life.enabled = true;
        config.life.profile = "life-default".to_owned();
        config.verify.fail_on_action_errors = false;
        // A small seed graph so early DMs have partners; the life loop adds
        // the rest.
        config.friends.per_account = 1.0;
        config.friends.late_share = 0.0;
        config.friends.declines = 0;
        config.friends.block_unblock = false;
        config.dms.messages = 0;
        config.spaces.count = 0;
        config.spaces.messages = 0;
        config.churn.enabled = false;
        config.voice.enabled = false;
        config.moderation.enabled = false;
        config.mirror.enabled = false;
        config.activity.duration_s = 1_800;
        config.activity.max_concurrent_actions = 16;
        config.convergence.timeout_s = 300;
        config
    }

    /// The small life preset (`--life --smoke`): 8 people on 11 devices for
    /// five minutes, with short decision, unblock, unban and rejoin delays.
    #[must_use]
    pub fn life_smoke() -> Self {
        let mut config = Self {
            people: PeopleConfig {
                multi_device: 1,
                devices_per_multi: 2,
                two_accounts: 2,
                single: 5,
            },
            ..Self::default()
        };
        config.life = LifeConfig::smoke();
        config.life.enabled = true;
        config.verify.fail_on_action_errors = false;
        config.friends.per_account = 1.0;
        config.friends.late_share = 0.0;
        config.friends.declines = 0;
        config.friends.block_unblock = false;
        config.dms.messages = 0;
        config.spaces.count = 0;
        config.spaces.messages = 0;
        config.churn.enabled = false;
        config.voice.enabled = false;
        config.moderation.enabled = false;
        config.mirror.enabled = false;
        config.activity.duration_s = 300;
        config.activity.max_concurrent_actions = 8;
        config.convergence.timeout_s = 240;
        config.convergence.poll_s = 15;
        // A five-minute run cannot wait out a four-minute retry budget.
        config.timeouts.command_s = 45;
        config.timeouts.attachment_s = 120;
        config.timeouts.action_retry_s = 60;
        config.timeouts.request_arrival_s = 90;
        config.timeouts.pairing_s = 120;
        config.timeouts.startup_s = 90;
        config
    }

    /// The intensive preset (`--intensive [--duration D]`): the life loop
    /// with longer voice stays, seeded DMs with files over the whole window,
    /// and the intensive step (`orch::intensive`) beside them. Two hours on
    /// 17 people (21 accounts, about 26 devices with the life spares); under
    /// 30 minutes the small life population and the compressed waves.
    #[must_use]
    pub fn intensive(duration_s: u64) -> Self {
        let short = duration_s < 1_800;
        let mut config = if short {
            Self::life_smoke()
        } else {
            let mut config = Self::life();
            config.people = PeopleConfig {
                multi_device: 4,
                devices_per_multi: 2,
                two_accounts: 3,
                single: 10,
            };
            config.life.profile = "intensive".to_owned();
            config.life.actions_per_person_hour = 40.0;
            config.life.space_count = 3;
            config.life.group_count = 2;
            config.convergence.timeout_s = 600;
            config
        };
        if short {
            config.life.profile = "intensive-smoke".to_owned();
        }
        config.activity.duration_s = duration_s;
        // Voice stays long enough to span a wave and its calm.
        config.life.weights.voice_join = 4.0;
        config.life.voice_min_s = if short { 20 } else { 60 };
        config.life.voice_max_s = if short { 60 } else { 300 };
        // Seeded DMs between the seed friends, files included, over the
        // whole window: every one is judged exactly once on every device.
        config.friends.per_account = 1.5;
        config.dms.messages = u32::try_from(duration_s / 12).unwrap_or(600);
        config.dms.attachment_prob = 0.15;
        config.dms.attachment_max_bytes = 4 * 1024 * 1024;
        config.intensive = IntensiveConfig::for_duration(duration_s);
        config
    }

    /// The busy preset (`--busy [--duration D]`): the busy Space's own
    /// people, Spaces and traffic (`orch::busy`) and nothing else of the
    /// seeded scenario -- no other accounts, Spaces, churn or main-plan
    /// voice.
    #[must_use]
    pub fn busy(duration_s: u64) -> Self {
        let mut config = Self {
            people: PeopleConfig {
                multi_device: 0,
                devices_per_multi: 2,
                two_accounts: 0,
                single: 0,
            },
            ..Self::default()
        };
        config.friends.declines = 0;
        config.friends.block_unblock = false;
        config.dms.messages = 0;
        config.spaces.count = 0;
        config.spaces.messages = 0;
        config.churn.enabled = false;
        config.voice.enabled = false;
        config.moderation.enabled = false;
        config.mirror.enabled = false;
        config.activity.duration_s = duration_s;
        config.convergence.timeout_s = if duration_s < 1_800 { 360 } else { 600 };
        config.with_busy(duration_s);
        config
    }

    /// Adds the busy Space to this preset (`--busy` beside `--intensive`):
    /// its people come on top of the preset's, and the bots' command
    /// concurrency grows with them.
    pub fn with_busy(&mut self, duration_s: u64) {
        self.busy = BusyConfig::for_duration(duration_s);
        self.activity.max_concurrent_actions = self.activity.max_concurrent_actions.max(32);
        self.activity.spawn_parallelism = self.activity.spawn_parallelism.max(8);
        // A crowd's sends, polls and reactions compete for the same bots.
        self.timeouts.command_s = self.timeouts.command_s.max(60);
    }

    /// The bloat preset (`--bloat`, `--bloat-quick`) for `bloat`: its own
    /// population and traffic (`orch::bloat::plan`), so the main plan's
    /// counts, churn, voice and moderation are off; the run's own mailbox
    /// (whose queue the report shows) and pkarr relay; action failures are
    /// judged by the bloat section, not one by one.
    #[must_use]
    pub fn bloat(bloat: BloatConfig) -> Self {
        let mut config = Self {
            people: PeopleConfig {
                multi_device: 0,
                devices_per_multi: 2,
                two_accounts: 0,
                single: 0,
            },
            ..Self::default()
        };
        config.friends.per_account = bloat.friends_per_account;
        config.friends.short_code_share = 0.0;
        config.friends.permanent_code_share = 0.5;
        config.friends.invite_share = 0.5;
        config.friends.late_share = 0.0;
        config.friends.declines = 0;
        config.friends.block_unblock = false;
        config.dms.messages = 0;
        config.spaces.count = 0;
        config.spaces.messages = 0;
        config.activity.duration_s = bloat.duration_s;
        config.activity.max_concurrent_actions = 64;
        config.activity.spawn_parallelism = 6;
        config.churn.enabled = false;
        config.voice.enabled = false;
        config.moderation.enabled = false;
        config.mirror.enabled = false;
        config.network.mailbox = "local".to_owned();
        config.verify.fail_on_action_errors = false;
        config.convergence.timeout_s = bloat.digest_timeout_s;
        config.convergence.poll_s = bloat.digest_poll_s;
        config.resources.sample_interval_s = 10;
        config.bloat = bloat;
        config
    }

    /// The preset (`smoke` or the default), with `overrides` merged over it.
    pub fn load(smoke: bool, overrides: Option<Value>) -> Result<Self, String> {
        let base = if smoke {
            Self::smoke()
        } else {
            Self::default()
        };
        Self::merged(base, overrides)
    }

    /// `base` with `overrides` merged over it.
    pub fn merged(base: Self, overrides: Option<Value>) -> Result<Self, String> {
        let Some(overrides) = overrides else {
            return Ok(base);
        };
        let mut merged = serde_json::to_value(&base).map_err(|error| error.to_string())?;
        merge(&mut merged, overrides);
        serde_json::from_value(merged).map_err(|error| format!("invalid configuration: {error}"))
    }

    #[must_use]
    pub fn local_only(&self) -> bool {
        self.network.mode == "local_only"
    }

    /// Whether the run's own pkarr relay stands in for the operator's
    /// (`network.pkarr`); refused for a value other than `local` or
    /// `public`.
    pub fn local_pkarr(&self) -> Result<bool, String> {
        match self.network.pkarr.as_str() {
            "local" => Ok(true),
            "public" => Ok(false),
            other => Err(format!(
                "unknown network.pkarr `{other}` (`local` or `public`)"
            )),
        }
    }
}

fn merge(base: &mut Value, overrides: Value) {
    match (base, overrides) {
        (Value::Object(base), Value::Object(overrides)) => {
            for (key, value) in overrides {
                match base.get_mut(&key) {
                    Some(slot) => merge(slot, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (slot, value) => *slot = value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runs_own_pkarr_relay_is_the_default() {
        for config in [Config::default(), Config::smoke(), Config::chaos()] {
            assert_eq!(config.network.pkarr, "local");
            assert_eq!(config.local_pkarr(), Ok(true));
        }
        let public = Config::load(
            true,
            Some(serde_json::json!({ "network": { "pkarr": "public" } })),
        )
        .unwrap();
        assert_eq!(public.local_pkarr(), Ok(false));
        assert_eq!(public.network.mailbox, Config::smoke().network.mailbox);
        let unknown = Config::load(
            true,
            Some(serde_json::json!({ "network": { "pkarr": "n0" } })),
        )
        .unwrap();
        assert!(unknown.local_pkarr().is_err());
    }

    #[test]
    fn overrides_merge_field_by_field() {
        assert!(
            Config::default()
                .network
                .bot_log_filter
                .contains("mainline=error")
        );
        let explicit = Config::load(
            true,
            Some(serde_json::json!({
                "network": { "bot_log_filter": "mainline=trace" }
            })),
        )
        .unwrap();
        assert_eq!(explicit.network.bot_log_filter, "mainline=trace");
        let config = Config::load(
            true,
            Some(serde_json::json!({ "seed": 9, "churn": { "enabled": false } })),
        )
        .unwrap();
        assert_eq!(config.seed, 9);
        assert!(!config.churn.enabled);
        assert_eq!(
            config.churn.min_offline_s,
            Config::smoke().churn.min_offline_s
        );
        assert!(Config::load(false, Some(serde_json::json!({ "nope": 1 }))).is_err());
    }

    #[test]
    fn spam_is_off_in_the_full_preset_and_on_in_spam_smoke() {
        assert!(!Config::default().spam.enabled);
        assert!(!Config::smoke().spam.enabled);
        let spam = Config::spam_smoke();
        assert!(spam.spam.enabled);
        assert_eq!(spam.people.single, Config::smoke().people.single);
        // The raid passes the surge trigger: more than ten link joins.
        assert!(spam.spam.spammers > 11);
        let merged = Config::merged(
            Config::spam_smoke(),
            Some(serde_json::json!({ "spam": { "raid": { "ban_after": 5 } } })),
        )
        .unwrap();
        assert_eq!(merged.spam.raid.ban_after, 5);
        assert!(merged.spam.enabled);
    }

    #[test]
    fn the_mirror_step_is_on_in_the_full_chaos_and_mirror_presets_only() {
        assert!(Config::default().mirror.enabled);
        assert!(Config::chaos().mirror.enabled);
        assert!(!Config::smoke().mirror.enabled);
        assert!(!Config::spam_smoke().mirror.enabled);
        assert!(!Config::faults().mirror.enabled);
        assert!(!Config::bloat(BloatConfig::quick()).mirror.enabled);
        let mirror = Config::mirror_smoke();
        assert!(mirror.mirror.enabled);
        assert!(!mirror.moderation.enabled);
        assert!(!mirror.churn.enabled);
        let people = &mirror.people;
        assert_eq!(
            people.multi_device * people.devices_per_multi
                + people.two_accounts * 2
                + people.single,
            2
        );
        let merged = Config::merged(
            Config::mirror_smoke(),
            Some(serde_json::json!({ "mirror": { "files": 2 } })),
        )
        .unwrap();
        assert_eq!(merged.mirror.files, 2);
        assert_eq!(
            merged.mirror.offline_files,
            MirrorConfig::default().offline_files
        );
        assert!(Config::load(false, Some(serde_json::json!({ "mirror": { "nope": 1 } }))).is_err());
    }

    #[test]
    fn life_is_off_except_in_its_presets() {
        assert!(!Config::default().life.enabled);
        assert!(!Config::smoke().life.enabled);
        let life = Config::life();
        assert!(life.life.enabled);
        assert_eq!(life.life.profile, "life-default");
        assert_eq!(life.activity.duration_s, 1_800);
        assert_eq!(life.spaces.count, 0);
        assert_eq!(life.dms.messages, 0);
        let smoke = Config::life_smoke();
        assert!(smoke.life.enabled);
        assert_eq!(smoke.life.profile, "life-smoke");
        assert_eq!(smoke.activity.duration_s, 300);
        assert_eq!(
            smoke.people.multi_device + smoke.people.two_accounts + smoke.people.single,
            8
        );
        let merged = Config::merged(
            Config::life(),
            Some(serde_json::json!({ "life": { "actions_per_person_hour": 12 } })),
        )
        .unwrap();
        assert_eq!(merged.life.actions_per_person_hour, 12.0);
        assert!(Config::load(false, Some(serde_json::json!({ "life": { "nope": 1 } }))).is_err());
    }

    #[test]
    fn chaos_is_off_except_in_its_preset() {
        assert!(!Config::default().chaos.enabled);
        assert!(!Config::smoke().chaos.enabled);
        assert!(!Config::faults().chaos.enabled);
        let chaos = Config::chaos();
        assert!(chaos.chaos.enabled);
        assert!(!chaos.churn.enabled);
        let people = &chaos.people;
        let devices = people.multi_device * people.devices_per_multi
            + people.two_accounts * 2
            + people.single;
        assert_eq!(devices, 24);
        let merged = Config::merged(
            Config::chaos(),
            Some(serde_json::json!({ "chaos": { "catch_up_deadline_s": 60 } })),
        )
        .unwrap();
        assert_eq!(merged.chaos.catch_up_deadline_s, 60);
        assert!(merged.chaos.enabled);
    }
}

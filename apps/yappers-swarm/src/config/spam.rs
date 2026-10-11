//! The spam vectors' configuration (P-SPAM-DEFENSE-2 section 5): adversary
//! personas that run among the honest bots, off in the full preset and on
//! in `--spam-smoke` ([`super::Config::spam_smoke`]).

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpamConfig {
    pub enabled: bool,
    /// Spammer accounts, one device each: they send the Sybil requests,
    /// raid the Space, run the wave and (the first) flood DMs.
    pub spammers: u32,
    /// The window before the first vector whose honest latency, CPU and RAM
    /// every vector is compared with.
    pub baseline_s: u64,
    /// One honest probe message (a channel message in the raid Space and a
    /// DM to the DM-flood target) every this many milliseconds, from the
    /// baseline to the end of the DM flood.
    pub probe_interval_ms: u64,
    /// How often honest devices' views and processes are sampled.
    pub sample_interval_ms: u64,
    pub sybil: SybilConfig,
    pub raid: RaidConfig,
    pub wave: WaveConfig,
    pub dm_flood: DmFloodConfig,
    pub mailbox_flood: MailboxFloodConfig,
    pub thresholds: SpamThresholds,
}

/// Vector 1: fresh accounts send friend requests to honest targets, each
/// target with its own request-source setting.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SybilConfig {
    pub enabled: bool,
    /// One honest target per entry, with that setting: `both` (the
    /// default), `code_only`, `spaces_only` or `none`.
    pub targets: Vec<String>,
    /// The code the spammers are handed: `permanent`, `short` or `invite`
    /// (`local_only` always uses `invite`).
    pub code_kind: String,
    /// How long a target is watched for a request to arrive.
    pub arrival_wait_s: u64,
}

/// Vector 2: a burst of joins through the Space's public join link, then
/// spam (links, mentions, files) under a new-member wait and slow mode,
/// cleaned by a moderator bot.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RaidConfig {
    pub enabled: bool,
    /// The Space's new-member wait (it also turns newcomer probation on).
    pub new_member_wait_minutes: u16,
    /// Slow mode on the first channel; the second has none, only the rate
    /// limit.
    pub slow_mode_seconds: u16,
    /// How long each spammer posts.
    pub duration_s: u64,
    /// A spammer's posting tick: one post to the slow-mode channel, and
    /// every fourth tick a burst to the other one instead.
    pub tick_ms: u64,
    /// Posts in a burst (the rate limit shows past 5 in 5 s).
    pub burst: u32,
    /// Every n-th post carries a file.
    pub attachment_every: u32,
    pub attachment_bytes: u64,
    /// Mentions in each post (probation allows 3).
    pub mentions: u32,
    /// The moderator purges and bans a spammer once it shows this many of
    /// its posts.
    pub ban_after: u32,
    /// How long after the posting ends the raid waits for the views to clean.
    pub clean_wait_s: u64,
}

/// Vector 5: the same text to every Space the spammers reach.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WaveConfig {
    pub enabled: bool,
    /// Extra open Spaces (honest members, public join links, no moderation).
    pub spaces: u32,
    /// Spammers that join them (they also send the Sybil requests from a
    /// shared Space without probation).
    pub spammers: u32,
    /// How long the copies are watched.
    pub watch_s: u64,
}

/// Vector 3: an accepted contact floods DMs, is blocked, keeps sending, is
/// unblocked and befriended again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DmFloodConfig {
    pub enabled: bool,
    /// DMs sent back to back before the block.
    pub flood: u32,
    /// DMs sent while blocked, one a second.
    pub while_blocked: u32,
    /// The unblock comes this long after the block.
    pub unblock_after_s: u64,
    /// DMs sent once befriended again.
    pub after_unblock: u32,
    /// How long the final check waits for the post-unblock DMs.
    pub arrival_wait_s: u64,
}

/// Vector 4: spammers flood an offline target's mailbox while an honest
/// friend writes to it too.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MailboxFloodConfig {
    pub enabled: bool,
    /// DMs the accepted flooder sends while the target is offline.
    pub messages: u32,
    /// Sends in flight at once.
    pub concurrency: u32,
    /// DMs the honest friend sends meanwhile.
    pub honest_messages: u32,
    /// How long the target stays offline.
    pub offline_s: u64,
    /// How long the target is watched for the honest DMs once back.
    pub arrival_wait_s: u64,
}

/// PASS/FAIL per vector.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpamThresholds {
    /// Any request or item that passed a gate its receiver closed fails.
    pub fail_on_closed_gate: bool,
    /// An honest bot's crash, panic, hang or failed start fails the vector
    /// running then.
    pub fail_on_honest_crash: bool,
    /// Honest send-to-seen p95 in a gated vector's window fails above this
    /// factor of the baseline p95 (never below `latency_floor_ms`) ...
    pub latency_factor: f64,
    pub latency_floor_ms: u64,
    /// ... or above this.
    pub latency_max_ms: u64,
    /// The vectors the latency rule gates (`raid`, `sybil`, `dm_flood`,
    /// `mailbox_flood`, `wave`).
    pub latency_gated: Vec<String>,
    /// The most items one sender may hold in one inbox of the mailbox
    /// (`hub_mailbox`'s `MAX_QUEUE_ITEMS_PER_SENDER_INBOX`).
    pub mailbox_items_per_sender: u64,
    /// A target's `contacts` read slower than this during the Sybil farm
    /// counts as unresponsive.
    pub responsive_max_ms: u64,
}

impl Default for SpamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            spammers: 24,
            baseline_s: 45,
            probe_interval_ms: 1_500,
            sample_interval_ms: 2_000,
            sybil: SybilConfig::default(),
            raid: RaidConfig::default(),
            wave: WaveConfig::default(),
            dm_flood: DmFloodConfig::default(),
            mailbox_flood: MailboxFloodConfig::default(),
            thresholds: SpamThresholds::default(),
        }
    }
}

impl Default for SybilConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            targets: ["both", "code_only", "spaces_only", "none"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            code_kind: "permanent".to_owned(),
            arrival_wait_s: 60,
        }
    }
}

impl Default for RaidConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            new_member_wait_minutes: 1,
            slow_mode_seconds: 10,
            duration_s: 120,
            tick_ms: 2_500,
            burst: 7,
            attachment_every: 4,
            attachment_bytes: 24 * 1024,
            mentions: 5,
            ban_after: 3,
            clean_wait_s: 60,
        }
    }
}

impl Default for WaveConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            spaces: 2,
            spammers: 8,
            watch_s: 30,
        }
    }
}

impl Default for DmFloodConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            flood: 60,
            while_blocked: 15,
            unblock_after_s: 25,
            after_unblock: 5,
            arrival_wait_s: 120,
        }
    }
}

impl Default for MailboxFloodConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            messages: 90,
            concurrency: 4,
            honest_messages: 3,
            offline_s: 90,
            arrival_wait_s: 180,
        }
    }
}

impl Default for SpamThresholds {
    fn default() -> Self {
        Self {
            fail_on_closed_gate: true,
            fail_on_honest_crash: true,
            latency_factor: 3.0,
            latency_floor_ms: 1_000,
            latency_max_ms: 10_000,
            latency_gated: vec!["raid".to_owned()],
            mailbox_items_per_sender: 64,
            responsive_max_ms: 10_000,
        }
    }
}

impl SpamConfig {
    /// The `--spam-smoke` sizes: enough spammers for the raid to pass the
    /// surge trigger (more than 10 link joins in ten minutes), a few minutes
    /// per vector.
    #[must_use]
    pub fn smoke() -> Self {
        let mut spam = Self {
            enabled: true,
            spammers: 12,
            baseline_s: 30,
            ..Self::default()
        };
        spam.raid.duration_s = 90;
        spam.raid.clean_wait_s = 45;
        spam.wave.spammers = 6;
        spam.dm_flood.flood = 40;
        spam.dm_flood.while_blocked = 12;
        spam.dm_flood.unblock_after_s = 20;
        spam.mailbox_flood.messages = 80;
        spam.mailbox_flood.offline_s = 75;
        spam
    }
}

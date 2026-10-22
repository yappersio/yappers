//! The mirror step's configuration: a Space mirror (the `mirror_space`
//! permission, its file fetch, its serving to a newcomer while every
//! uploader is offline, its revocation) on dedicated bots of its own, beside
//! the activity window. On in the full preset, `--chaos` and
//! `--mirror-smoke`; off in `--smoke`, `--spam-smoke`, `--faults` and the
//! bloat presets. Which files, who uploads them and where come from the
//! seed; every bound is a hard limit unless named soft.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MirrorConfig {
    pub enabled: bool,
    /// Files the two uploaders send before the mirror turns on, and while
    /// the mirror device is offline. The first two of the first wave are
    /// `max_file_bytes` and half of it; the rest are drawn between the
    /// bounds, skewed small.
    pub files: u32,
    pub offline_files: u32,
    pub min_file_bytes: u64,
    pub max_file_bytes: u64,
    /// Share of the files sent to the Space's second text channel.
    pub second_channel_share: f64,
    /// Text messages written before the mirror turns on: the history the
    /// newcomer must read.
    pub history_messages: u32,
    /// The pause between two chatter messages while the mirror works.
    pub chatter_interval_ms: u64,
    /// How long the permitted mirror may take to hold every file once it is
    /// on, and after the mirror device came back; past `slow_s` it is a soft
    /// finding.
    pub fetch_bound_s: u64,
    pub slow_s: u64,
    /// How long a role change (the grant, its removal) may take to reach the
    /// mirror device and the other members' member lists.
    pub role_bound_s: u64,
    /// How long the newcomer may take to show the whole history once it
    /// joined through the mirror alone.
    pub serve_bound_s: u64,
    /// Protocol-error session ends on one bot while the mirror turns on and
    /// off above which it is a soft finding; this many for the same session
    /// pair is a teardown loop, hard.
    pub protocol_end_soft: u32,
    pub protocol_end_repeat: u32,
    /// Live presence samples, 10 s apart, while every member is online.
    pub presence_rounds: u32,
}

impl Default for MirrorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            files: 6,
            offline_files: 3,
            min_file_bytes: 32 * 1024,
            max_file_bytes: 4 * 1024 * 1024,
            second_channel_share: 0.35,
            history_messages: 12,
            chatter_interval_ms: 3_000,
            fetch_bound_s: 300,
            slow_s: 120,
            role_bound_s: 180,
            serve_bound_s: 300,
            protocol_end_soft: 3,
            protocol_end_repeat: 3,
            presence_rounds: 3,
        }
    }
}

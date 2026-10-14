//! The chaos scenario's configuration (`--chaos`): seeded random activity
//! from every online device, and targeted offline/online episodes after
//! which each returning device must catch up within a deadline. Off in the
//! other presets, on in [`super::Config::chaos`]. Times are seconds unless
//! named otherwise; which account takes which episode, and when, comes from
//! the seed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChaosConfig {
    pub enabled: bool,
    /// Random actions per minute over every online device together (the
    /// episodes' own actions come on top). `activity.max_concurrent_actions`
    /// still bounds how many run at once.
    pub actions_per_minute: f64,
    /// How likely each kind of random action is.
    pub weights: ChaosWeights,
    /// Episodes of each kind.
    pub episodes: ChaosEpisodes,
    /// Episodes start after this share of the activity window and end
    /// (last return plus the catch-up deadline) before `end_share`.
    pub start_share: f64,
    pub end_share: f64,
    /// How long a device stays offline in an episode.
    pub min_offline_s: u64,
    pub max_offline_s: u64,
    /// Share of devices taken down by a hard kill (TerminateProcess, kill -9);
    /// the rest quit gracefully.
    pub kill_share: f64,
    /// Episodes whose offline spans overlap in time, at most.
    pub max_parallel_episodes: u32,
    /// Quiet time on an account between one episode's catch-up deadline and
    /// the next episode's first departure.
    pub episode_gap_s: u64,
    /// DMs the account's friends send it while it is away, per episode.
    pub episode_dms: u32,
    /// Channel messages its Spaces get while it is away, per episode.
    pub episode_space_messages: u32,
    /// How long a returning device may take, from its ready event, to show
    /// everything that changed while it was away.
    pub catch_up_deadline_s: u64,
    /// Pause between two reads of a returning device's view.
    pub catch_up_poll_s: u64,
    /// Share of the devices that run the app's relay-only transport
    /// (`EndpointMode::RelayOnly`: no IP transports, every connection through
    /// a relay), chosen from the seed: at least one device of every
    /// multi-device account and of one single-device person. On one machine
    /// the others reach each other directly. Ignored on `local_only`.
    pub relay_only_share: f64,
}

/// Relative weights of the random actions an online device picks from.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChaosWeights {
    pub dm: f64,
    pub dm_edit: f64,
    pub dm_delete: f64,
    pub dm_react: f64,
    pub space_message: f64,
    pub space_edit: f64,
    pub space_delete: f64,
    pub space_react: f64,
    /// Only a Space owner pins.
    pub space_pin: f64,
    /// A member of a Space with a word filter writes a probe message: clean,
    /// or with a filtered word in a plain or evasive form
    /// (`orch::moderation`); a moderator may approve it later, its author
    /// edit it.
    pub moderation: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChaosEpisodes {
    /// k of a multi-device account's n devices (1 <= k < n) go offline.
    pub sibling_offline: u32,
    /// A 3-device account: A goes offline, then B, then C; A and B return
    /// while C stays away; C returns once A and B were checked.
    pub sibling_pair_rejoin: u32,
    /// Every device of an account goes offline.
    pub account_dark: u32,
    /// A member's devices go offline while its Space changes: messages,
    /// edits, deletes, a pin, a role, a new channel, a kick or a leave.
    pub space_member_away: u32,
}

impl Default for ChaosConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            actions_per_minute: 30.0,
            weights: ChaosWeights::default(),
            episodes: ChaosEpisodes::default(),
            start_share: 0.06,
            end_share: 0.9,
            min_offline_s: 60,
            max_offline_s: 240,
            kill_share: 0.5,
            max_parallel_episodes: 4,
            episode_gap_s: 20,
            episode_dms: 4,
            episode_space_messages: 3,
            catch_up_deadline_s: 90,
            catch_up_poll_s: 3,
            relay_only_share: 0.3,
        }
    }
}

impl Default for ChaosWeights {
    fn default() -> Self {
        Self {
            dm: 30.0,
            dm_edit: 5.0,
            dm_delete: 3.0,
            dm_react: 8.0,
            space_message: 30.0,
            space_edit: 5.0,
            space_delete: 3.0,
            space_react: 10.0,
            space_pin: 2.0,
            moderation: 4.0,
        }
    }
}

impl Default for ChaosEpisodes {
    fn default() -> Self {
        Self {
            sibling_offline: 4,
            sibling_pair_rejoin: 3,
            account_dark: 4,
            space_member_away: 4,
        }
    }
}

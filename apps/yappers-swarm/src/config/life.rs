//! The life scenario's configuration (`--life`): after the ordinary setup,
//! every person keeps making seeded social decisions for the activity
//! window -- friend requests through codes and links found in chats, Space
//! links shared in messages, groups, blocks and unbans, moderation, polls,
//! voice and device churn. Off in the other presets, on in
//! [`super::Config::life`] and [`super::Config::life_smoke`]. Times are
//! seconds unless named otherwise.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LifeConfig {
    pub enabled: bool,
    /// The profile's name, for the report (`life-default`, `life-smoke`).
    pub profile: String,
    /// Random actions per person per hour, over every person in the window.
    /// Long quiet periods replace the tail: a person is often idle for
    /// minutes, then acts in a burst.
    pub actions_per_person_hour: f64,
    /// Share of action gaps drawn from the quiet range instead of the busy
    /// one.
    pub quiet_share: f64,
    pub quiet_min_s: u64,
    pub quiet_max_s: u64,
    /// How likely each independently chosen action is.
    pub weights: LifeWeights,
    /// Spaces and groups the scenario creates for the life loop.
    pub space_count: u32,
    pub group_count: u32,
    /// A Space's history policy is `from_grant` with this share; the rest
    /// `all_retained`.
    pub from_grant_share: f64,
    /// Share of Space links that ask the owner for approval.
    pub approval_link_share: f64,
    /// Of approval requests, the share an owner approves (else rejects).
    pub approve_share: f64,
    /// How long a friend request waits for its target's decision.
    pub friend_decision_min_s: u64,
    pub friend_decision_max_s: u64,
    /// Of decided requests, the share accepted; of those not accepted, the
    /// share declined rather than ignored.
    pub accept_share: f64,
    pub decline_share: f64,
    /// How long a Space or group link waits before its recipient tries it.
    pub join_min_s: u64,
    pub join_max_s: u64,
    /// The random delays the oracle relies on.
    pub unblock_min_s: u64,
    pub unblock_max_s: u64,
    pub unban_min_s: u64,
    pub unban_max_s: u64,
    pub rejoin_min_s: u64,
    pub rejoin_max_s: u64,
    /// Share of unblocks after which the pair befriends again.
    pub refriend_share: f64,
    /// How long a voice session stays.
    pub voice_min_s: u64,
    pub voice_max_s: u64,
    /// How long a device stays offline in a churn action, and the shares of
    /// churn actions that are a hard restart (versus an offline period).
    pub device_offline_min_s: u64,
    pub device_offline_max_s: u64,
    pub device_restart_share: f64,
    /// Spare devices the scenario starts unpaired; a life action pairs one
    /// now and then. Each account loses at most one device to removal.
    pub spare_devices: u32,
    pub remove_device_share: f64,
    /// Oracle checkpoint spacing, and how long an online member may take to
    /// converge on a member list, roles and channels.
    pub checkpoint_every_s: u64,
    pub membership_bound_s: u64,
    /// How long the end oracle retries messages and membership that are
    /// still catching up before it reports them.
    pub converge_bound_s: u64,
    /// A single action's wall-clock budget; a hung bot command or link read
    /// is abandoned so the run keeps its window.
    pub action_timeout_s: u64,
    /// How long after a kick or ban the oracle checks that the removed
    /// member reads nothing new.
    pub removal_grace_s: u64,
    /// Resource budgets for the end check (peak RSS and a device's data
    /// directory).
    pub max_rss_bytes: u64,
    pub max_data_bytes: u64,
}

/// Relative weights of the independently chosen life actions. Follow-ups
/// (a friend decision, an unblock, an unban, a voice leave, a rejoin) are
/// scheduled by the action that starts them, not drawn here.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LifeWeights {
    pub dm: f64,
    pub group_message: f64,
    pub friend_request: f64,
    pub share_space_invite: f64,
    pub create_group: f64,
    pub leave_group: f64,
    pub block: f64,
    pub remove_friend: f64,
    pub create_space: f64,
    pub join_space: f64,
    pub post: f64,
    pub reply: f64,
    pub react: f64,
    pub edit: f64,
    pub send_file: f64,
    pub create_poll: f64,
    pub vote: f64,
    pub voice_join: f64,
    pub leave_space: f64,
    pub rejoin_space: f64,
    pub promote: f64,
    pub demote: f64,
    pub kick: f64,
    pub ban: f64,
    pub device_offline: f64,
    pub device_restart: f64,
    pub pair_device: f64,
    pub remove_device: f64,
}

impl Default for LifeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            profile: String::new(),
            actions_per_person_hour: 45.0,
            quiet_share: 0.35,
            quiet_min_s: 120,
            quiet_max_s: 600,
            weights: LifeWeights::default(),
            space_count: 4,
            group_count: 3,
            from_grant_share: 0.4,
            approval_link_share: 0.4,
            approve_share: 0.65,
            friend_decision_min_s: 20,
            friend_decision_max_s: 120,
            accept_share: 0.75,
            decline_share: 0.2,
            join_min_s: 10,
            join_max_s: 45,
            unblock_min_s: 45,
            unblock_max_s: 180,
            unban_min_s: 90,
            unban_max_s: 360,
            rejoin_min_s: 60,
            rejoin_max_s: 240,
            refriend_share: 0.7,
            voice_min_s: 30,
            voice_max_s: 120,
            device_offline_min_s: 30,
            device_offline_max_s: 120,
            device_restart_share: 0.4,
            spare_devices: 2,
            remove_device_share: 0.15,
            checkpoint_every_s: 120,
            membership_bound_s: 30,
            converge_bound_s: 120,
            action_timeout_s: 120,
            removal_grace_s: 15,
            max_rss_bytes: 4 * 1024 * 1024 * 1024,
            max_data_bytes: 8 * 1024 * 1024 * 1024,
        }
    }
}

impl Default for LifeWeights {
    fn default() -> Self {
        Self {
            dm: 30.0,
            group_message: 10.0,
            friend_request: 5.0,
            share_space_invite: 4.0,
            create_group: 0.8,
            leave_group: 0.6,
            block: 0.8,
            remove_friend: 0.8,
            create_space: 0.6,
            join_space: 2.0,
            post: 28.0,
            reply: 7.0,
            react: 9.0,
            edit: 3.0,
            send_file: 6.0,
            create_poll: 1.0,
            vote: 4.0,
            voice_join: 2.0,
            leave_space: 0.7,
            rejoin_space: 0.7,
            promote: 0.9,
            demote: 0.5,
            kick: 0.5,
            ban: 0.4,
            device_offline: 1.0,
            device_restart: 0.6,
            pair_device: 0.4,
            remove_device: 0.2,
        }
    }
}

impl LifeConfig {
    /// The small local preset: 8 people, five minutes, short delays.
    #[must_use]
    pub fn smoke() -> Self {
        Self {
            profile: "life-smoke".to_owned(),
            actions_per_person_hour: 90.0,
            quiet_share: 0.15,
            quiet_min_s: 30,
            quiet_max_s: 90,
            space_count: 1,
            group_count: 1,
            approval_link_share: 0.5,
            friend_decision_min_s: 5,
            friend_decision_max_s: 15,
            join_min_s: 3,
            join_max_s: 10,
            unblock_min_s: 12,
            unblock_max_s: 30,
            unban_min_s: 20,
            unban_max_s: 50,
            rejoin_min_s: 10,
            rejoin_max_s: 30,
            voice_min_s: 15,
            voice_max_s: 35,
            device_offline_min_s: 10,
            device_offline_max_s: 30,
            spare_devices: 1,
            checkpoint_every_s: 60,
            membership_bound_s: 20,
            converge_bound_s: 45,
            action_timeout_s: 60,
            removal_grace_s: 8,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_profile_is_for_a_thirty_minute_crowd() {
        let life = LifeConfig::default();
        assert!(!life.enabled);
        assert!(life.actions_per_person_hour > 0.0);
        assert!((life.unblock_min_s..=life.unblock_max_s).contains(&60));
        assert!((life.unban_min_s..=life.unban_max_s).contains(&180));
        assert!((life.rejoin_min_s..=life.rejoin_max_s).contains(&120));
        assert!(LifeWeights::default().dm > LifeWeights::default().create_space);
    }

    #[test]
    fn the_smoke_profile_runs_in_five_minutes_with_short_delays() {
        let smoke = LifeConfig::smoke();
        assert_eq!(smoke.profile, "life-smoke");
        assert!(smoke.unblock_max_s < LifeConfig::default().unblock_min_s);
        assert!(smoke.unban_max_s < LifeConfig::default().unban_min_s);
        assert!(smoke.rejoin_max_s < LifeConfig::default().rejoin_min_s);
    }
}

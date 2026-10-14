//! The moderation step's configuration: a Space's word filter and its review
//! queue (test round 1, T34) driven on the real network. On in the full and
//! smoke presets for one Space, on in `--chaos` as a random action family
//! too, off in `--faults`. Times are shares of the activity window; which
//! Space, who moderates and who writes what come from the seed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModerationConfig {
    pub enabled: bool,
    /// Spaces with a word filter (the ones with the most members that stay,
    /// one with a multi-device member first).
    pub spaces: u32,
    /// The days a held message waits for review in the rule.
    pub hold_days: u8,
    /// The owner appoints an Admin, which sets the rule, when the Space has
    /// a member to spare (at least one other stays a plain member).
    pub appoint_admin: bool,
    /// When the Admin is appointed, the rule set, and the two later changes
    /// made: a mask entry added (old messages are masked again) and a hold
    /// entry added (each revision is judged by the rule at its signed time).
    pub admin_share: f64,
    pub rule_share: f64,
    pub late_mask_share: f64,
    pub late_hold_share: f64,
    /// The planned probe messages are spread over this part of the window
    /// (after the rule; one probe is written before it).
    pub probes_from_share: f64,
    pub probes_to_share: f64,
    /// How long, after an approval or the late mask, the member devices are
    /// read until each shows the change (the latency in the report); what is
    /// still missing then is left to the final verification.
    pub poll_s: u64,
}

impl Default for ModerationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            spaces: 1,
            hold_days: 3,
            appoint_admin: true,
            admin_share: 0.03,
            rule_share: 0.09,
            late_mask_share: 0.68,
            late_hold_share: 0.74,
            probes_from_share: 0.14,
            probes_to_share: 0.6,
            poll_s: 90,
        }
    }
}

impl ModerationConfig {
    /// The chaos preset's: the rule early, the probes (the random family's
    /// and the catalog's) over most of the 35 minutes, the hold entry added
    /// late enough that probes written more than the allowed clock skew
    /// before it are judged without it.
    #[must_use]
    pub fn chaos() -> Self {
        Self {
            admin_share: 0.01,
            rule_share: 0.03,
            late_mask_share: 0.45,
            late_hold_share: 0.55,
            probes_from_share: 0.05,
            probes_to_share: 0.88,
            poll_s: 180,
            ..Self::default()
        }
    }
}

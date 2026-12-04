//! The intensive run's configuration (`--intensive`, `orch::intensive`): the
//! life loop and DM traffic for about two hours while network waves come and
//! go, the coverage ranks run again and again beside them, and detectors
//! watch memory, disk, latency, hangs, loss, corruption and recovery. Off
//! unless `--intensive` turns it on. Times are seconds unless named
//! otherwise.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IntensiveConfig {
    pub enabled: bool,
    /// The profile's name, for the report (`intensive`, `intensive-smoke`).
    pub profile: String,
    /// The calm start before the first wave; samples before it are warm-up
    /// and stay out of the leak fits.
    pub warmup_s: u64,
    /// A wave's length and the calm after it, drawn from these ranges.
    pub wave_min_s: u64,
    pub wave_max_s: u64,
    pub calm_min_s: u64,
    pub calm_max_s: u64,
    /// The wave kinds in rotation (`latency`, `jitter`, `loss`, `bandwidth`,
    /// `link_flap`, `relay_outage`, `mailbox_outage`, `network_change`,
    /// `clock_skew`, `mixed`).
    pub wave_kinds: Vec<String>,
    /// Share of the live devices a device-level wave takes.
    pub wave_device_share: f64,
    /// Sampling: process stats every `proc_every_s`, store sizes every
    /// `store_every_s`.
    pub proc_every_s: u64,
    pub store_every_s: u64,
    /// Latency and command windows for the slowdown detector.
    pub window_s: u64,
    /// Mid-run restarts: every `restart_every_s`, `restart_count` devices
    /// (graceful quit and hard kill alternate), then each must reopen and
    /// still show what it showed before.
    pub restart_every_s: u64,
    pub restart_count: u32,
    /// After the run, this many devices are restarted and checked again.
    pub final_restart_count: u32,
    /// Coverage ranks run in rotation during the window, each on its own
    /// fresh fixture; a rank starts only with `coverage_min_left_s` left.
    pub coverage_ranks: Vec<u8>,
    pub coverage_min_left_s: u64,
    /// The governance checkpoint Space: records the owner writes (the
    /// product checkpoints at 256), and when it starts in the window.
    pub governance_records: u32,
    pub governance_at_s: u64,
    /// Detector thresholds (see `orch::intensive::analysis`).
    pub thresholds: Thresholds,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Thresholds {
    /// Memory leak: fitted RSS growth per hour over a process lifetime of at
    /// least `leak_min_span_s` after warm-up, with total growth over
    /// `leak_min_growth_mib` and a fit R^2 of at least `leak_min_r2`.
    pub leak_mib_per_hour: f64,
    pub leak_min_growth_mib: f64,
    pub leak_min_span_s: u64,
    pub leak_min_r2: f64,
    /// Handle/fd and thread growth per hour flagged as a leak.
    pub handles_per_hour: f64,
    pub threads_per_hour: f64,
    /// A memory spike: a sample above `spike_factor` times the device's
    /// median and `spike_min_mib` above it.
    pub spike_factor: f64,
    pub spike_min_mib: f64,
    /// Store bloat: database bytes per delivered item over this, or a
    /// device over `store_outlier_factor` times the fleet median.
    pub store_bytes_per_item: f64,
    pub store_outlier_factor: f64,
    /// Slowdown: the late windows' p95 over the early ones' times
    /// `slowdown_factor` and at least `slowdown_min_ms` worse.
    pub slowdown_factor: f64,
    pub slowdown_min_ms: u64,
    /// Hangs: a command pending longer than this (long commands have their
    /// own bound, `hang_long_s`).
    pub hang_s: u64,
    pub hang_long_s: u64,
    /// Recovery: the backlog after a wave must drain within this.
    pub recovery_s: u64,
    /// A restarted device must be ready again within this.
    pub reopen_s: u64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            leak_mib_per_hour: 48.0,
            leak_min_growth_mib: 48.0,
            leak_min_span_s: 1_200,
            leak_min_r2: 0.6,
            handles_per_hour: 300.0,
            threads_per_hour: 30.0,
            spike_factor: 2.0,
            spike_min_mib: 256.0,
            store_bytes_per_item: 96.0 * 1024.0,
            store_outlier_factor: 4.0,
            slowdown_factor: 1.5,
            slowdown_min_ms: 1_000,
            hang_s: 180,
            hang_long_s: 900,
            recovery_s: 300,
            reopen_s: 120,
        }
    }
}

impl Default for IntensiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            profile: String::new(),
            warmup_s: 600,
            wave_min_s: 180,
            wave_max_s: 360,
            calm_min_s: 240,
            calm_max_s: 480,
            wave_kinds: [
                "latency",
                "link_flap",
                "jitter",
                "mailbox_outage",
                "loss",
                "relay_outage",
                "bandwidth",
                "network_change",
                "clock_skew",
                "mixed",
            ]
            .iter()
            .map(|kind| (*kind).to_owned())
            .collect(),
            wave_device_share: 0.4,
            proc_every_s: 60,
            store_every_s: 600,
            window_s: 600,
            restart_every_s: 1_200,
            restart_count: 2,
            final_restart_count: 6,
            coverage_ranks: vec![46, 92, 78, 90, 79, 40, 87, 9, 1, 91, 44, 45, 62, 86, 83, 84],
            coverage_min_left_s: 900,
            governance_records: 264,
            governance_at_s: 900,
            thresholds: Thresholds::default(),
        }
    }
}

impl IntensiveConfig {
    /// The ten-minute check (`--intensive --duration 10m` and shorter): every
    /// wave kind once in compressed waves, two coverage ranks, one restart.
    #[must_use]
    pub fn smoke() -> Self {
        Self {
            profile: "intensive-smoke".to_owned(),
            warmup_s: 90,
            wave_min_s: 30,
            wave_max_s: 45,
            calm_min_s: 30,
            calm_max_s: 45,
            proc_every_s: 30,
            store_every_s: 120,
            window_s: 120,
            restart_every_s: 240,
            restart_count: 1,
            final_restart_count: 3,
            coverage_ranks: vec![46, 90],
            coverage_min_left_s: 240,
            governance_at_s: 60,
            thresholds: Thresholds {
                leak_min_span_s: 240,
                recovery_s: 180,
                ..Thresholds::default()
            },
            ..Self::default()
        }
    }

    /// Scales the wave and restart spacing to a window of `duration_s`
    /// (shorter than 30 minutes takes the smoke profile).
    #[must_use]
    pub fn for_duration(duration_s: u64) -> Self {
        let mut config = if duration_s < 1_800 {
            Self::smoke()
        } else {
            Self {
                profile: "intensive".to_owned(),
                ..Self::default()
            }
        };
        config.enabled = true;
        config.warmup_s = config.warmup_s.min(duration_s / 6);
        config.governance_at_s = config.governance_at_s.min(duration_s / 6);
        config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_window_takes_the_smoke_profile_and_two_hours_the_full_one() {
        let smoke = IntensiveConfig::for_duration(600);
        assert!(smoke.enabled);
        assert_eq!(smoke.profile, "intensive-smoke");
        assert!(smoke.warmup_s <= 100);
        let full = IntensiveConfig::for_duration(7_200);
        assert_eq!(full.profile, "intensive");
        assert_eq!(full.warmup_s, 600);
        assert!(full.coverage_ranks.len() > smoke.coverage_ranks.len());
        assert!(full.governance_records > 256);
    }
}

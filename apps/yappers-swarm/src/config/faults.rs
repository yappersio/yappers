//! The fault schedule's configuration (audit assurance item AS-2): process
//! faults (freeze, kill mid-write, long offline), network faults (partition
//! then merge, duplicated and delayed delivery, a network change), storage
//! faults (disk full, half-written files) and recovery (pairing, backups).
//! Off in the full and smoke presets, on in `--faults`
//! ([`super::Config::faults`]). Times are shares of the activity window, so
//! the schedule scales with it; which device takes which fault comes from
//! the seed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FaultsConfig {
    pub enabled: bool,
    pub freeze: FreezeFault,
    pub kill_burst: KillBurstFault,
    pub partition: PartitionFault,
    pub long_offline: LongOfflineFault,
    pub dup_delay: DupDelayFault,
    pub network_change: NetworkChangeFault,
    pub disk_full: DiskFullFault,
    pub half_written: HalfWrittenFault,
    pub pairing: PairingFault,
    pub backup: BackupFault,
    /// How long a fault's own checks wait for what must arrive (a DM, a
    /// device back online) before they fail.
    pub settle_s: u64,
}

/// Suspends every thread of a bot's process past the transport and session
/// timeouts, then resumes it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FreezeFault {
    pub enabled: bool,
    pub at_share: f64,
    /// Kept below `timeouts.command_s`, so a command in flight at the freeze
    /// answers after the resume instead of timing out.
    pub frozen_s: u64,
}

/// Kills a bot (TerminateProcess / kill -9) while a burst of DMs and a
/// channel message with a file are in flight, then restarts it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KillBurstFault {
    pub enabled: bool,
    pub at_share: f64,
    /// DMs sent at once.
    pub burst: u32,
    pub attachment_bytes: u64,
    /// The kill comes once a third of the sends answered, this long after
    /// the burst started at the latest.
    pub kill_after_ms: u64,
    pub down_s: u64,
}

/// Cuts a group of bots off from the rest (both directions) while both
/// sides write, then heals.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartitionFault {
    pub enabled: bool,
    pub at_share: f64,
    pub duration_s: u64,
    /// Accounts on the cut-off side.
    pub accounts: u32,
    /// Channel messages each side writes during the split, and DMs across.
    pub writes_per_side: u32,
}

/// Keeps a bot offline longer than the retry backoff's cap.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LongOfflineFault {
    pub enabled: bool,
    pub at_share: f64,
    pub offline_s: u64,
    /// DMs its friends send it while it is away.
    pub dms_to_it: u32,
}

/// Duplicates every frame or packet a bot sends and delays each one.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DupDelayFault {
    pub enabled: bool,
    pub at_share: f64,
    pub duration_s: u64,
    pub delay_ms: u64,
    /// DMs and channel messages the bot sends meanwhile.
    pub writes: u32,
}

/// Restarts a bot's network (a new endpoint socket, as after a network
/// change) mid-run.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkChangeFault {
    pub enabled: bool,
    pub at_share: f64,
    /// DMs sent to and from the bot after the change.
    pub writes: u32,
}

/// Every store write of a dedicated bot fails as on a full disk, then
/// space returns; the bot is also killed while full and restarted.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiskFullFault {
    pub enabled: bool,
    pub at_share: f64,
    pub full_s: u64,
    /// DMs each way while full.
    pub writes: u32,
}

/// Files an unclean shutdown leaves half-written, planted in a dedicated
/// bot's data directory while it is down.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HalfWrittenFault {
    pub enabled: bool,
    pub at_share: f64,
}

/// A device killed mid-pairing (the joiner, then the approver), and the
/// pairing tried again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PairingFault {
    pub enabled: bool,
}

/// Backups written one after another, the newest corrupted: the newest
/// valid one must be kept and restored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackupFault {
    pub enabled: bool,
}

impl Default for FaultsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            freeze: FreezeFault::default(),
            kill_burst: KillBurstFault::default(),
            partition: PartitionFault::default(),
            long_offline: LongOfflineFault::default(),
            dup_delay: DupDelayFault::default(),
            network_change: NetworkChangeFault::default(),
            disk_full: DiskFullFault::default(),
            half_written: HalfWrittenFault::default(),
            pairing: PairingFault::default(),
            backup: BackupFault::default(),
            settle_s: 240,
        }
    }
}

impl Default for FreezeFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.1,
            frozen_s: 90,
        }
    }
}

impl Default for KillBurstFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.3,
            burst: 12,
            attachment_bytes: 3 * 1024 * 1024,
            kill_after_ms: 2_000,
            down_s: 15,
        }
    }
}

impl Default for PartitionFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.45,
            duration_s: 90,
            accounts: 2,
            writes_per_side: 4,
        }
    }
}

impl Default for LongOfflineFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.02,
            offline_s: 420,
            dms_to_it: 6,
        }
    }
}

impl Default for DupDelayFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.65,
            duration_s: 60,
            delay_ms: 1_500,
            writes: 6,
        }
    }
}

impl Default for NetworkChangeFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.8,
            writes: 4,
        }
    }
}

impl Default for DiskFullFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.2,
            full_s: 45,
            writes: 3,
        }
    }
}

impl Default for HalfWrittenFault {
    fn default() -> Self {
        Self {
            enabled: true,
            at_share: 0.6,
        }
    }
}

impl Default for PairingFault {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Default for BackupFault {
    fn default() -> Self {
        Self { enabled: true }
    }
}

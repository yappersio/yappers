//! The bloat scenario's configuration (`--bloat`, `--bloat-quick`): one
//! Space with many channels grows for an hour under realistic heavy use --
//! bursts of channel talk with replies, mentions, edits, deletes, reactions,
//! typing and read markers, typed attachments up to 50 MB that only one or
//! two members download, DMs, churn, flaky links and multi-device people --
//! while the owner bans a member every minute and a fresh account joins in
//! its place. The report shows every device's Space state and disk use.
//! Off unless one of the two presets turns it on. Times are seconds unless
//! named otherwise; who does what, when, comes from the seed.

use serde::{Deserialize, Serialize};

/// The quiet profile's members besides the owner.
const QUIET_MEMBERS: u32 = 8;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BloatConfig {
    /// Rank 14 gates: explicit coordinator budgets, per process/store and per sent message.
    pub max_rss_bytes: Option<u64>,
    pub max_store_bytes: Option<u64>,
    pub max_write_bytes_per_message: Option<u64>,
    pub enabled: bool,
    /// `heavy` (5 msg/s), `light` (1 msg/s), `quiet` (light's load per
    /// member on 8 members) or `quick` (the smoke check); a name for the
    /// report, the fields below are what counts.
    pub profile: String,
    /// Channel messages per second over the whole Space, on hourly average
    /// (bursts go well above it).
    pub rate_per_s: f64,
    pub duration_s: u64,
    /// Text channels in the Space (`general-chat` and the extras).
    pub channels: u32,
    /// Member accounts besides the owner (the admin), kept at this number:
    /// every banned one is replaced.
    pub members: u32,
    /// Members with several devices (half with three, half with two); never
    /// banned unless `ban_multi_device`.
    pub multi_device: u32,
    /// Share of devices on the relay-only transport.
    pub relay_only_share: f64,
    /// The Space's history policy (`all_retained` or `from_grant`) and the
    /// history every joiner picks (`all`, `last_30_days`, `last_7_days`).
    pub history: String,
    pub join_history: String,
    /// Message text length in characters, log-uniform; the item marker
    /// (`[n:...]`) is part of it, so the minimum is about 24.
    pub text_min: u64,
    pub text_max: u64,
    /// Share of messages with one attachment, its kind drawn evenly from
    /// `kinds` (`txt`, `jpg`, `json`).
    pub attach_share: f64,
    pub kinds: Vec<String>,
    /// File sizes: log-uniform from `file_min_bytes` to
    /// `file_body_max_bytes`, and with `large_share` log-uniform from there
    /// to `file_max_bytes`. The plan lowers `large_share` first, then
    /// `file_max_bytes`, while the disk estimate exceeds the budget.
    pub file_min_bytes: u64,
    pub file_body_max_bytes: u64,
    pub file_max_bytes: u64,
    pub large_share: f64,
    /// Kinds of which one file of `file_max_bytes` is sent anyway (the quick
    /// check's large files).
    pub forced_large: Vec<String>,
    /// Members that download each attachment (never its author's account),
    /// this long after the send.
    pub downloaders_min: u32,
    pub downloaders_max: u32,
    pub download_delay_min_s: u64,
    pub download_delay_max_s: u64,
    /// Relay-only devices download no file larger than this (every byte
    /// would cross the operator's relay and the PC's uplink twice).
    pub relay_download_max_bytes: u64,
    /// Shares of messages that reply, mention, are edited, deleted or get
    /// a reaction; `unreact_share` of the reactions are taken back.
    pub reply_share: f64,
    pub mention_share: f64,
    pub edit_share: f64,
    pub delete_share: f64,
    pub react_share: f64,
    pub unreact_share: f64,
    /// The typing notice 1-3 s before each send; the read marker every
    /// `read_marker_min_s`..`read_marker_max_s` on each online device.
    pub typing: bool,
    pub read_markers: bool,
    pub read_marker_min_s: u64,
    pub read_marker_max_s: u64,
    /// Each channel alternates active and quiet periods (exponential with
    /// these means); an active one has 2-6 participants who write
    /// `participant_share` of its messages.
    pub burst_mean_s: u64,
    pub quiet_mean_s: u64,
    pub burst_participants_min: u32,
    pub burst_participants_max: u32,
    pub participant_share: f64,
    /// DMs per second between friends, and the share with 1-2 small files.
    pub dm_rate_per_s: f64,
    pub dm_file_share: f64,
    pub dm_file_max_bytes: u64,
    /// Friends per member account, and each replacement's friends.
    pub friends_per_account: f64,
    pub replacement_friends: u32,
    /// Share of devices offline at any time on average, in short periods;
    /// plus `long_offline` periods of 15-20 minutes. `kill_share` of them
    /// start with a hard kill, the rest with a graceful quit.
    pub offline_share: f64,
    pub short_offline_min_s: u64,
    pub short_offline_max_s: u64,
    pub long_offline: u32,
    pub long_offline_min_s: u64,
    pub long_offline_max_s: u64,
    pub kill_share: f64,
    /// At least this many short offline periods and flaky devices, whatever
    /// the shares give (the quick check's one of each).
    pub min_short_offline: u32,
    pub min_flaky_devices: u32,
    /// Share of devices on a flaky link: every `flaky_every_*` a drop of
    /// `flaky_drop_*` (every peer and the mailbox refused, the process up);
    /// `flaky_rebind_share` of the drops are a relay outage and a network
    /// restart instead.
    pub flaky_share: f64,
    pub flaky_every_min_s: u64,
    pub flaky_every_max_s: u64,
    pub flaky_drop_min_s: u64,
    pub flaky_drop_max_s: u64,
    pub flaky_rebind_share: f64,
    /// A ban every `ban_every_s` from `ban_start_s` on, of a member with at
    /// least `min_tenure_s` in the Space; the banned device stays up for
    /// `ban_linger_s`, then quits for good. `join_link_share` of the
    /// replacements join through the owner's join link, the rest through a
    /// targeted invite.
    pub ban_every_s: u64,
    pub ban_start_s: u64,
    pub ban_multi_device: bool,
    pub ban_linger_s: u64,
    pub min_tenure_s: u64,
    pub join_link_share: f64,
    /// Store samples of every live device, and of the sentinels (the owner
    /// and two members never banned) before every ban.
    pub sample_interval_s: u64,
    pub sentinel_interval_s: u64,
    pub sentinels: u32,
    /// The disk budget of the run directory and the volume's floors: past
    /// the budget or under `disk_min_free_gb` no more attachments are sent;
    /// under `disk_stop_free_gb` the traffic stops.
    pub disk_budget_gb: f64,
    pub disk_min_free_gb: f64,
    pub disk_stop_free_gb: f64,
    /// The estimator's bytes per message per full-history device.
    pub store_bytes_per_message: u64,
    /// Devices whose full view is dumped at the end.
    pub dump_sample: u32,
    /// Deletes the blob stores' data files after the last measurement.
    pub prune_blobs: bool,
    /// How long after the window every live device may take to show the
    /// same Space (digest rounds `digest_poll_s` apart), and how long a
    /// replacement may take to show the history before its join.
    pub digest_timeout_s: u64,
    pub digest_poll_s: u64,
    pub catch_up_deadline_s: u64,
    /// Pause between bot starts on the operator's pkarr relay
    /// (`--pkarr public`), whose nginx takes one write a second after a
    /// burst of 60; each device has two endpoints.
    pub public_pkarr_spawn_interval_ms: u64,
    /// After the window's drain, every live device stays up this long with
    /// no traffic, for its idle CPU (0: none).
    pub idle_s: u64,
    /// Once in the window, `burst_messages` channel messages in the first
    /// channel within `burst_s`, from the members in turn, at `burst_at_s`
    /// (0: the window's middle); 0 messages turns it off.
    pub burst_messages: u32,
    pub burst_s: u64,
    pub burst_at_s: u64,
}

impl Default for BloatConfig {
    fn default() -> Self {
        Self {
            max_rss_bytes: None,
            max_store_bytes: None,
            max_write_bytes_per_message: None,
            enabled: false,
            profile: "heavy".to_owned(),
            rate_per_s: 5.0,
            duration_s: 3_600,
            channels: 10,
            members: 40,
            multi_device: 8,
            relay_only_share: 0.10,
            history: "all_retained".to_owned(),
            join_history: "all".to_owned(),
            text_min: 24,
            text_max: 4_000,
            attach_share: 0.30,
            kinds: vec!["txt".to_owned(), "jpg".to_owned(), "json".to_owned()],
            file_min_bytes: 1_024,
            file_body_max_bytes: 20 * 1_000_000,
            file_max_bytes: 50 * 1_000_000,
            large_share: 0.05,
            forced_large: Vec::new(),
            downloaders_min: 1,
            downloaders_max: 2,
            download_delay_min_s: 5,
            download_delay_max_s: 90,
            relay_download_max_bytes: 8 * 1024 * 1024,
            reply_share: 0.20,
            mention_share: 0.10,
            edit_share: 0.08,
            delete_share: 0.04,
            react_share: 0.25,
            unreact_share: 0.05,
            typing: true,
            read_markers: true,
            read_marker_min_s: 10,
            read_marker_max_s: 40,
            burst_mean_s: 90,
            quiet_mean_s: 240,
            burst_participants_min: 2,
            burst_participants_max: 6,
            participant_share: 0.7,
            dm_rate_per_s: 0.5,
            dm_file_share: 0.10,
            dm_file_max_bytes: 4 * 1024 * 1024,
            friends_per_account: 4.0,
            replacement_friends: 2,
            offline_share: 0.12,
            short_offline_min_s: 120,
            short_offline_max_s: 300,
            long_offline: 6,
            long_offline_min_s: 900,
            long_offline_max_s: 1_200,
            kill_share: 0.5,
            min_short_offline: 0,
            min_flaky_devices: 0,
            flaky_share: 0.15,
            flaky_every_min_s: 180,
            flaky_every_max_s: 480,
            flaky_drop_min_s: 5,
            flaky_drop_max_s: 30,
            flaky_rebind_share: 0.25,
            ban_every_s: 60,
            ban_start_s: 180,
            ban_multi_device: false,
            ban_linger_s: 60,
            min_tenure_s: 180,
            join_link_share: 0.7,
            sample_interval_s: 300,
            sentinel_interval_s: 60,
            sentinels: 3,
            disk_budget_gb: 150.0,
            disk_min_free_gb: 30.0,
            disk_stop_free_gb: 10.0,
            store_bytes_per_message: 2_048,
            dump_sample: 3,
            prune_blobs: false,
            digest_timeout_s: 600,
            digest_poll_s: 20,
            catch_up_deadline_s: 600,
            public_pkarr_spawn_interval_ms: 2_500,
            idle_s: 300,
            burst_messages: 100,
            burst_s: 10,
            burst_at_s: 0,
        }
    }
}

impl BloatConfig {
    /// The heavy profile, on.
    #[must_use]
    pub fn heavy() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    /// 1 msg/s and a quarter of the DMs; everything else as heavy.
    #[must_use]
    pub fn light() -> Self {
        Self {
            enabled: true,
            profile: "light".to_owned(),
            rate_per_s: 1.0,
            dm_rate_per_s: 0.125,
            ..Self::default()
        }
    }

    /// Light's load per member on a population one PC runs without
    /// starving it of CPU, so the CPU per message reads true: 8 members (2
    /// with several devices, as light's 8 of 40), 3 channels, 20 minutes;
    /// the channel and DM rates, the bans and the long offline periods
    /// scaled by the members (light: 40), samples every 2 minutes.
    #[must_use]
    pub fn quiet() -> Self {
        let light = Self::light();
        let scale = f64::from(QUIET_MEMBERS) / f64::from(light.members);
        Self {
            profile: "quiet".to_owned(),
            members: QUIET_MEMBERS,
            multi_device: 2,
            channels: 3,
            duration_s: 1_200,
            rate_per_s: light.rate_per_s * scale,
            dm_rate_per_s: light.dm_rate_per_s * scale,
            ban_every_s: 300,
            long_offline: 0,
            sample_interval_s: 120,
            ..light
        }
    }

    /// `--bloat-quick`: 5 minutes, 3 channels, 6 members (one with two
    /// devices) and the owner, 2 msg/s, files to 2 MB plus one 8 MB JPEG and
    /// one 8 MB JSON, one downloader, a ban a minute from minute 1, one short
    /// churn and one flaky device, samples every minute: every part of the
    /// scenario in about ten minutes and well under a gigabyte.
    #[must_use]
    pub fn quick() -> Self {
        Self {
            enabled: true,
            profile: "quick".to_owned(),
            rate_per_s: 2.0,
            duration_s: 300,
            channels: 3,
            members: 6,
            multi_device: 1,
            relay_only_share: 0.0,
            file_body_max_bytes: 2 * 1_000_000,
            file_max_bytes: 8 * 1_000_000,
            large_share: 0.0,
            forced_large: vec!["jpg".to_owned(), "json".to_owned()],
            downloaders_min: 1,
            downloaders_max: 1,
            download_delay_max_s: 30,
            burst_mean_s: 40,
            quiet_mean_s: 40,
            dm_rate_per_s: 0.1,
            dm_file_max_bytes: 512 * 1024,
            friends_per_account: 3.0,
            replacement_friends: 1,
            offline_share: 0.0,
            short_offline_min_s: 40,
            short_offline_max_s: 60,
            long_offline: 0,
            min_short_offline: 1,
            min_flaky_devices: 1,
            flaky_every_min_s: 60,
            flaky_every_max_s: 90,
            flaky_share: 0.0,
            ban_every_s: 60,
            ban_start_s: 60,
            ban_linger_s: 20,
            min_tenure_s: 60,
            sample_interval_s: 60,
            sentinel_interval_s: 30,
            sentinels: 2,
            digest_timeout_s: 180,
            digest_poll_s: 15,
            catch_up_deadline_s: 180,
            dump_sample: 2,
            idle_s: 60,
            burst_messages: 30,
            ..Self::default()
        }
    }
}

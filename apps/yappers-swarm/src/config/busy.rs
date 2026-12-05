//! The busy Space (`--busy`, `orch::busy`): one or two crowded Spaces that
//! look alive -- bursts of conversation with replies, mentions and typing,
//! reaction storms, threads, polls with many voters, stickers, link
//! previews, files and photos, a Yapp in use, channels and categories made
//! and renamed, moderation that acts, newcomers who come and go, a voice
//! lounge of several channels people hop between while they talk in turns,
//! streams to watch, DMs, groups and calls -- by people with personalities.
//! Every field has a default for the two-hour profile; under 30 minutes
//! [`BusyConfig::for_duration`] takes the smoke profile.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BusyConfig {
    pub enabled: bool,
    /// `busy` or `busy-smoke`, for the report.
    pub profile: String,
    /// The busy people (accounts), newcomers included.
    pub accounts: u32,
    /// Of them, people with a second paired device.
    pub multi_device: u32,
    /// Of them, newcomers who join the first Space during the run through
    /// its link; some are kicked or banned, some leave, some stay.
    pub newcomers: u32,
    /// A second, smaller Space, with this share of the regulars (0: none).
    pub second_space_share: f64,
    /// The first Space's text channels after `general-chat`.
    pub text_channels: Vec<String>,
    /// The first Space's voice channels besides its default one.
    pub voice_channels: Vec<String>,
    /// The forum channel's name.
    pub forum_channel: String,
    /// Channel messages per hour over the Spaces (judged by the end
    /// verification like any other).
    pub messages_per_hour: f64,
    /// A conversation: messages in one burst and the pause between two.
    pub burst_min: u32,
    pub burst_max: u32,
    pub gap_min_ms: u64,
    pub gap_max_ms: u64,
    /// Quiet between two conversations in one channel; a share of them is
    /// a long lull.
    pub quiet_min_s: u64,
    pub quiet_max_s: u64,
    pub lull_share: f64,
    pub lull_max_s: u64,
    pub reply_prob: f64,
    pub mention_prob: f64,
    pub typing_prob: f64,
    pub file_prob: f64,
    /// Of the files, photos (JPEG) rather than documents.
    pub photo_share: f64,
    pub edit_prob: f64,
    pub delete_prob: f64,
    pub react_prob: f64,
    /// A conversation's popular message gets a reaction storm of
    /// `storm_min..storm_max` members.
    pub storm_prob: f64,
    pub storm_min: u32,
    pub storm_max: u32,
    pub pins_per_space: u32,
    /// DMs between busy friends per hour (judged like the seeded DMs).
    pub dms_per_hour: f64,
    /// Voice: people in the first Space's voice channels at once.
    pub voice_min: u32,
    pub voice_max: u32,
    /// Per 5 s step, the chance someone present hops to another channel.
    pub voice_hop_prob: f64,
    pub voice_min_stay_s: u64,
    pub voice_min_away_s: u64,
    /// A stay's chance of a mute (and of a deafen with it).
    pub mute_share: f64,
    pub deafen_share: f64,
    /// Streams: how long, the pause between two, and a second stream at once.
    pub stream_min_s: u64,
    pub stream_max_s: u64,
    pub stream_gap_min_s: u64,
    pub stream_gap_max_s: u64,
    pub second_stream_prob: f64,
    pub viewers_min: u32,
    pub viewers_max: u32,
    pub stream_fps: u8,
    /// Watch parties: a streamer goes live in its own voice channel
    /// (`party_channel`) and a crowd of `party_viewers_min..max` joins and
    /// watches, some arriving late and some leaving early; `party_relay_leaves`
    /// times a relaying viewer leaves and its children must keep getting
    /// frames within `reparent_grace_s`. The streamer's share takes
    /// `party_upload_kbps` as its upload so the tree relays (0: the network's
    /// own estimate). `party_impair_share` of the viewers watch through a
    /// lossy, slow link for a while; the tree is read every
    /// `party_tree_every_s`.
    pub parties: u32,
    pub party_s: u64,
    pub party_channel: String,
    pub party_viewers_min: u32,
    pub party_viewers_max: u32,
    pub party_upload_kbps: u64,
    pub party_relay_leaves: u32,
    pub reparent_grace_s: u64,
    pub party_impair_share: f64,
    pub party_tree_every_s: u64,
    /// Extras per hour over the run.
    pub threads_per_hour: f64,
    pub polls_per_hour: f64,
    pub stickers_per_hour: f64,
    pub links_per_hour: f64,
    pub dm_calls_per_hour: f64,
    pub group_messages_per_hour: f64,
    pub invites_per_hour: f64,
    pub yapp_controls_per_hour: f64,
    /// Channel and category changes over the run.
    pub channel_creates: u32,
    pub category_creates: u32,
    /// Moderation: slow mode windows, timeouts of regulars.
    pub slow_modes: u32,
    pub slow_mode_s: u32,
    pub timeouts: u32,
    /// Owner hooks (`--friend-code`): a DM and a call ring from one of the
    /// three friends this often.
    pub owner_dm_every_s: u64,
    pub owner_call_every_s: u64,
    /// The consistency census: every this often, sampled members' channel
    /// lists, voice rosters and live streams are compared with each other
    /// and with what the run did; `converge_s` is the grace after a change.
    pub census_every_s: u64,
    pub census_observers: u32,
    pub converge_s: u64,
    /// Members joining at once during setup.
    pub join_parallelism: usize,
    /// A command slower than this is a soft `busy_command_slow`.
    pub slow_command_s: u64,
    /// Voice: a listener's loss over this is soft, and a stay of at least
    /// `heard_min_s` with others talking that played nothing loud is hard.
    pub max_voice_loss_pct: f64,
    pub heard_min_s: u64,
    /// Video: a viewer that got under this share of the frames its watch
    /// should have carried is hard.
    pub min_video_frame_share: f64,
}

impl Default for BusyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            profile: "busy".to_owned(),
            accounts: 34,
            multi_device: 4,
            newcomers: 6,
            second_space_share: 0.6,
            text_channels: ["memes", "help", "off-topic", "watch-party"]
                .map(str::to_owned)
                .to_vec(),
            voice_channels: ["Gaming", "Music", "AFK"].map(str::to_owned).to_vec(),
            forum_channel: "showcase".to_owned(),
            messages_per_hour: 900.0,
            burst_min: 4,
            burst_max: 18,
            gap_min_ms: 1_200,
            gap_max_ms: 9_000,
            quiet_min_s: 15,
            quiet_max_s: 120,
            lull_share: 0.15,
            lull_max_s: 360,
            reply_prob: 0.3,
            mention_prob: 0.12,
            typing_prob: 0.6,
            file_prob: 0.05,
            photo_share: 0.6,
            edit_prob: 0.06,
            delete_prob: 0.03,
            react_prob: 0.25,
            storm_prob: 0.35,
            storm_min: 8,
            storm_max: 20,
            pins_per_space: 4,
            dms_per_hour: 120.0,
            voice_min: 6,
            voice_max: 10,
            voice_hop_prob: 0.08,
            voice_min_stay_s: 90,
            voice_min_away_s: 60,
            mute_share: 0.25,
            deafen_share: 0.08,
            stream_min_s: 300,
            stream_max_s: 1_200,
            stream_gap_min_s: 30,
            stream_gap_max_s: 180,
            second_stream_prob: 0.3,
            viewers_min: 2,
            viewers_max: 4,
            stream_fps: 10,
            parties: 3,
            party_s: 600,
            party_channel: "Cinema".to_owned(),
            party_viewers_min: 12,
            party_viewers_max: 18,
            party_upload_kbps: 2_500,
            party_relay_leaves: 2,
            reparent_grace_s: 15,
            party_impair_share: 0.3,
            party_tree_every_s: 15,
            threads_per_hour: 8.0,
            polls_per_hour: 4.0,
            stickers_per_hour: 40.0,
            links_per_hour: 20.0,
            dm_calls_per_hour: 4.0,
            group_messages_per_hour: 60.0,
            invites_per_hour: 6.0,
            yapp_controls_per_hour: 30.0,
            channel_creates: 4,
            category_creates: 2,
            slow_modes: 2,
            slow_mode_s: 20,
            timeouts: 2,
            owner_dm_every_s: 600,
            owner_call_every_s: 1_800,
            census_every_s: 60,
            census_observers: 4,
            converge_s: 30,
            join_parallelism: 6,
            slow_command_s: 60,
            max_voice_loss_pct: 10.0,
            heard_min_s: 60,
            min_video_frame_share: 0.5,
        }
    }
}

impl BusyConfig {
    /// The profile for an activity window of `duration_s`: under 30
    /// minutes the smoke profile, a little smaller and much faster.
    #[must_use]
    pub fn for_duration(duration_s: u64) -> Self {
        let mut config = Self {
            enabled: true,
            ..Self::default()
        };
        if duration_s < 1_800 {
            config.profile = "busy-smoke".to_owned();
            config.accounts = 28;
            config.multi_device = 2;
            config.newcomers = 4;
            config.messages_per_hour = 1_200.0;
            config.quiet_min_s = 8;
            config.quiet_max_s = 45;
            config.lull_max_s = 90;
            config.dms_per_hour = 150.0;
            config.voice_min_stay_s = 40;
            config.voice_min_away_s = 30;
            config.stream_min_s = 120;
            config.stream_max_s = 200;
            config.stream_gap_min_s = 20;
            config.stream_gap_max_s = 40;
            config.threads_per_hour = 18.0;
            config.polls_per_hour = 12.0;
            config.stickers_per_hour = 60.0;
            config.links_per_hour = 30.0;
            config.dm_calls_per_hour = 12.0;
            config.invites_per_hour = 12.0;
            config.yapp_controls_per_hour = 60.0;
            config.channel_creates = 2;
            config.category_creates = 1;
            config.slow_modes = 1;
            config.timeouts = 1;
            config.owner_dm_every_s = 180;
            config.owner_call_every_s = 420;
            config.census_every_s = 30;
            config.pins_per_space = 2;
            config.parties = 1;
            config.party_s = 240;
            config.party_viewers_min = 10;
            config.party_viewers_max = 14;
        }
        config
    }
}

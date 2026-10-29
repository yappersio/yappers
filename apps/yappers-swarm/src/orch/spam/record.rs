//! What the spam vectors did and what the honest devices showed: the spam
//! ledger, written to `spam-ledger.json`. The analysis (`analysis.rs`)
//! computes every verdict from this and the main ledger's first-seen times
//! and process incidents.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

/// One vector's time window (ms since the epoch).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub name: String,
    pub start: u64,
    pub end: Option<u64>,
}

/// A Space the vectors use: `raid` or `wave<n>`.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpamSpace {
    pub space_id: String,
    /// Text channels in order: the default `general-chat`, then `chat-2`.
    pub channels: Vec<String>,
    pub link_text: Option<String>,
    /// Honest member accounts (plan ids), the owner included.
    pub honest_members: Vec<String>,
}

/// One friend request of the Sybil farm.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRecord {
    pub spammer: String,
    pub target: String,
    /// `code`, `space_probation`, `space_member` or `code_mailbox`.
    pub path: String,
    /// The target's request setting.
    pub setting: String,
    /// What the receiver's rules make of it: `admit` or `refuse`.
    pub expected: String,
    /// The gate that should stop it (`request_source`,
    /// `newcomer_probation`), or `open`.
    pub gate: String,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    /// `sent` (the spammer's client sent it), `skipped`, or the client's
    /// error code.
    pub outcome: String,
    pub detail: Option<String>,
    pub attempts: u32,
    /// CPU time the spammer's process spent during the call (the PoW, the
    /// signing and the network), and the call's wall time.
    pub cpu_ms: Option<u64>,
    pub wall_ms: Option<u64>,
    /// When a target device first listed the request (pending).
    pub arrived_at: Option<u64>,
}

/// One join through a public join link.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRecord {
    pub spammer: String,
    pub space: String,
    pub started_at: u64,
    pub finished_at: u64,
    /// `joined`, `requestPending` or the error code.
    pub outcome: String,
    pub detail: Option<String>,
    /// CPU time over every attempt.
    pub cpu_ms: Option<u64>,
    /// The codes of the attempts that failed before the last (a link host
    /// busy with other joins answers `scoped_network_unavailable` or
    /// `scoped_rejected`, and a joiner tries again).
    pub retried: Vec<String>,
}

/// The link device's join guard, as the Space's settings show it.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardSample {
    pub at: u64,
    pub space: String,
    pub work_bits: Option<u64>,
    pub surge_until_ms: Option<u64>,
    pub recent_joins: Option<u64>,
    pub error: Option<String>,
}

/// One spam post (raid or wave).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostRecord {
    pub nonce: String,
    /// `raid` or `wave`.
    pub kind: String,
    pub spammer: String,
    pub space: String,
    /// Channel index in the Space's text channels.
    pub channel: usize,
    pub started_at: u64,
    pub finished_at: u64,
    pub ok: bool,
    pub error: Option<String>,
    pub files: u32,
    /// Its place in a burst (0 for a single post).
    pub burst_index: u32,
}

/// One honest probe: a channel message in the raid Space or a DM.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeRecord {
    pub nonce: String,
    /// `space` or `dm`.
    pub kind: String,
    pub author: String,
    pub started_at: u64,
    pub ok: bool,
    pub error: Option<String>,
}

/// One purge-and-ban by the moderator.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BanRecord {
    pub spammer: String,
    pub visible_when_banned: u64,
    pub started_at: u64,
    pub finished_at: u64,
    pub ok: bool,
    pub error: Option<String>,
}

/// How many spam posts one honest device showed at one moment.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleSample {
    pub at: u64,
    pub device: String,
    pub visible: u64,
}

/// What honest readers showed of one spam post.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub author: String,
    pub space: String,
    pub channel: usize,
    /// The signed time the readers show.
    pub created_at: u64,
    pub link: bool,
    pub attachments: u64,
    /// Devices that showed it with `newcomer: false`.
    pub not_newcomer_on: Vec<String>,
    /// Per device: first and last time it was shown.
    pub first_visible: BTreeMap<String, u64>,
    pub last_visible: BTreeMap<String, u64>,
}

/// One DM of the DM or mailbox flood.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmRecord {
    pub nonce: String,
    /// `flood`, `around_block`, `after_unblock`, `mailbox` or
    /// `honest_mailbox`.
    pub phase: String,
    pub from: String,
    pub to: String,
    pub started_at: u64,
    pub finished_at: u64,
    pub ok: bool,
    pub error: Option<String>,
}

/// The block of the DM flood: each call's window (the signed time lies in
/// it).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockSpan {
    pub block: Option<(u64, u64)>,
    pub unblock: Option<(u64, u64)>,
    pub refriended_at: Option<u64>,
    pub errors: Vec<String>,
}

/// The mailbox target's offline window.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineSpan {
    pub down_at: Option<u64>,
    pub restart_at: Option<u64>,
    pub ready_at: Option<u64>,
}

/// One OS sample of an honest bot during the spam phase.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcSample {
    pub at: u64,
    pub device: String,
    pub pid: u32,
    pub cpu_ms: u64,
    pub rss_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpamLedger {
    /// Plan id -> app account id.
    pub accounts: BTreeMap<String, String>,
    pub spaces: BTreeMap<String, SpamSpace>,
    pub setup_errors: Vec<String>,
    pub windows: Vec<Window>,
    pub requests: Vec<RequestRecord>,
    pub joins: Vec<JoinRecord>,
    pub guards: Vec<GuardSample>,
    pub posts: Vec<PostRecord>,
    pub probes: Vec<ProbeRecord>,
    pub bans: Vec<BanRecord>,
    pub visible: Vec<VisibleSample>,
    /// Spam post nonce -> what honest readers showed.
    pub observed: BTreeMap<String, Observation>,
    pub dms: Vec<DmRecord>,
    pub block: BlockSpan,
    pub mailbox_target: OfflineSpan,
    /// `(at, resident bodies, retained identities)` of the run's own mailbox.
    pub mailbox_custody: Vec<(u64, u64, u64)>,
    pub honest_samples: Vec<ProcSample>,
    /// `(at, device, ms)`: a target's `contacts` read during the Sybil farm.
    pub responsiveness: Vec<(u64, String, u64)>,
    /// Command kind -> `(calls, failed)`.
    pub actions: BTreeMap<String, (u64, u64)>,
    /// The final reads: device -> what it showed, by read.
    pub final_reads: BTreeMap<String, BTreeMap<String, Value>>,
    pub notes: Vec<String>,
}

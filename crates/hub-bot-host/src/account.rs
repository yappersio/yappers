//! What the bot host asks of a bot's account. hub-bot-host never opens an account itself: the
//! desktop crate's headless runtime implements [`BotAccount`] (yappers-server and the desktop
//! app's local bots use the same implementation), so this crate carries no GUI dependency and
//! no dependency on the app's state layer.
use serde_json::Value;
use std::{collections::BTreeMap, future::Future, path::PathBuf, pin::Pin};

use hub_app::{BotHostDeclarations, BotHostStatus, BotInteractionEvent, BotReplyAnswer};
use hub_core::{
    bot_interaction::BotCallId,
    ids::{AccountId, RoomId},
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A refusal with the app's stable command code (`scoped_send_paced`, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountError {
    pub code: String,
}

impl AccountError {
    pub fn new(code: impl Into<String>) -> Self {
        Self { code: code.into() }
    }
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.code)
    }
}

impl std::error::Error for AccountError {}

/// Where a Yapp a bot sends comes from: a signed catalog app id, or a `.xdc`
/// file the host already resolved inside the bot's package folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YappSource {
    Catalog {
        id: String,
    },
    Package {
        path: PathBuf,
    },
    /// A bundle the caller holds and already checked ([`AccountCall::CheckYapp`]).
    Bundle {
        file_name: String,
        bytes: Vec<u8>,
    },
}

/// Which files a mirror fetches; history is kept in every mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorFiles {
    All,
    /// Files sent within the last `days` days.
    Recent {
        days: u32,
    },
    None,
}

impl MirrorFiles {
    pub const DEFAULT_RECENT_DAYS: u32 = 30;

    /// `all`, `none`, `recent` (30 days) or `recent:<days>`.
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "all" => Ok(Self::All),
            "none" => Ok(Self::None),
            "recent" => Ok(Self::Recent {
                days: Self::DEFAULT_RECENT_DAYS,
            }),
            _ => text
                .strip_prefix("recent:")
                .and_then(|days| days.parse::<u32>().ok())
                .filter(|days| (1..=36_500).contains(days))
                .map(|days| Self::Recent { days })
                .ok_or_else(|| {
                    format!("files must be all, none, recent or recent:<days>, not {text}")
                }),
        }
    }

    pub fn mode(self) -> hub_app::MirrorFileMode {
        const DAY_MS: u64 = 86_400_000;
        match self {
            Self::All => hub_app::MirrorFileMode::All,
            Self::Recent { days } => hub_app::MirrorFileMode::Recent {
                max_age_ms: u64::from(days) * DAY_MS,
            },
            Self::None => hub_app::MirrorFileMode::None,
        }
    }
}

/// One request of the host to the account. The answer is the app's own JSON shape for reads.
#[derive(Clone, Debug, PartialEq)]
pub enum AccountCall {
    Spaces,
    Channels {
        space: String,
    },
    /// The newest `limit` messages of a channel, or of a thread when `thread` names its anchor.
    Messages {
        space: String,
        channel: String,
        thread: Option<String>,
        limit: usize,
    },
    MessageAround {
        space: String,
        channel: String,
        id: String,
        /// Messages on each side of it (1: the message and its neighbours).
        radius: usize,
    },
    Reactors {
        space: String,
        channel: String,
        message_id: String,
        emoji: String,
        limit: usize,
    },
    MembersPage {
        space: String,
        after: Option<String>,
        limit: usize,
    },
    MembersById {
        space: String,
        accounts: Vec<String>,
    },
    Bans {
        space: String,
    },
    /// Answers `{"message_id": ...}`.
    Send {
        space: String,
        channel: String,
        thread: Option<String>,
        text: String,
        reply_to: Option<String>,
        files: Vec<PathBuf>,
        sticker: Option<String>,
        /// The message's embeds and components (a thumbnail names one of `files`).
        rich: hub_app::ScopedBotRich,
    },
    Edit {
        space: String,
        channel: String,
        id: String,
        text: String,
        /// The embeds and components that replace the message's; empty removes them.
        rich: hub_app::ScopedBotRich,
    },
    Delete {
        space: String,
        channel: String,
        id: String,
    },
    React {
        space: String,
        channel: String,
        message_id: String,
        emoji: String,
        present: bool,
    },
    /// Answers `{"thread": ...}`.
    CreateThread {
        space: String,
        channel: String,
        title: String,
        anchor: Option<String>,
        text: String,
    },
    /// Posts a Yapp into a channel; answers `{"instance": "<hex>"}`.
    SendYapp {
        space: String,
        channel: String,
        yapp: YappSource,
        title: Option<String>,
    },
    /// Writes one update as the bot into a channel Yapp.
    UpdateYapp {
        instance: String,
        /// Validated JSON text, at most the webxdc update bound.
        payload: String,
        summary: String,
    },
    /// Creates a native poll; answers `{"poll": "<message id>", "message_id": "<create>"}`.
    SendPoll {
        space: String,
        channel: String,
        question: String,
        options: Vec<String>,
        multiple: bool,
        duration_s: u64,
    },
    /// Every channel Yapp this device holds, with its newest local serial:
    /// `{"yapps": [{"instance", "space", "channel", "serial"}]}`.
    Yapps,
    /// Updates of one channel Yapp after a local serial, oldest first:
    /// `{"instance", "space", "channel", "latest_serial", "updates": [{"local_serial", "serial", "sender", "payload"}]}`.
    YappUpdates {
        instance: String,
        after_serial: u64,
        limit: usize,
    },
    TimeOut {
        space: String,
        account: String,
        duration_ms: u64,
    },
    Kick {
        space: String,
        account: String,
    },
    Ban {
        space: String,
        account: String,
    },
    SetProfile {
        name: Option<String>,
        about: Option<String>,
        avatar_png: Option<Vec<u8>>,
    },
    /// Publishes the bot's slash commands in its profile (members' command pickers read them);
    /// `None` withdraws them.
    SetCommands {
        commands: Option<hub_core::bot_commands::BotCommandList>,
    },
    /// Sets or clears the profile's AI-operated flag (docs/design/bot-mcp.md 5.8): an AI badge
    /// by the BOT badge everywhere the bot is named.
    SetAiOperated {
        enabled: bool,
    },
    /// A direct message to a friend (an ephemeral reply).
    SendDirect {
        account: String,
        text: String,
    },
    /// A direct message with files (by path, already checked by the caller) to a friend;
    /// answers `{"delivery_id": ...}`.
    SendDirectFiles {
        account: String,
        text: String,
        files: Vec<PathBuf>,
    },
    /// The app's message search in one channel: `{"results": [message DTO]}`, newest first.
    Search {
        space: String,
        channel: String,
        query: String,
        limit: usize,
    },
    /// A Space's roles: `{"roles": [{"roleId", "name", ...}]}`.
    Roles {
        space: String,
    },
    /// The Yapps this account may post: `{"official": [..], "yapps": [..]}`, each
    /// `{"id", "name", "description", "fileName"}` (`id`: `official:<file>` or `bot:<hash>`).
    YappLibrary,
    /// One Yapp of [`AccountCall::YappLibrary`] by its id: `{"fileName", "bytes": base64}`.
    YappBundle {
        id: String,
    },
    /// Checks a `.xdc` as the app checks an imported Yapp (archive, manifest, sizes):
    /// `{"id": <bundle hash>, "name"}`, or a refusal.
    CheckYapp {
        file_name: String,
        bytes: Vec<u8>,
    },
    /// Sends a checked Yapp bundle as a fresh DM instance to a friend:
    /// `{"instance", "delivery_id"}`.
    SendDirectYapp {
        account: String,
        file_name: String,
        bytes: Vec<u8>,
    },
    /// The newest `limit` messages of the DM with the friend `account`, newest first:
    /// `{"messages": [{"id", "outgoing", "text", "createdAtMs", "attachments": [{"name",
    /// "bytes", "mediaType"}], "aiSent": {"bot", "botName"} | null}]}`.
    DirectMessages {
        account: String,
        limit: usize,
    },
    /// Resolves a Space code to the signed link before the host claims its room.
    ResolveJoin {
        input: String,
    },
    /// Answers `{"space": ...}`.
    Join {
        link: String,
    },
    Leave {
        space: String,
    },
    /// Turns a Space's mirror on (with its storage limit when given; `Some(None)` unlimited)
    /// or off.
    SetMirror {
        space: String,
        enabled: bool,
        limit_bytes: Option<Option<u64>>,
    },
    /// Answers `{"account": ..}` once the friend request is sent.
    FriendAdd {
        code: String,
    },
    FriendRemove {
        account: String,
    },
    /// Answers `{"friends": [{"account", "state", "name", "requestId", "canAccept"}]}`.
    FriendList,
    /// Accepts an incoming friend request.
    FriendAccept {
        request_id: String,
    },
    /// Answers `{"invite": "hubfriend1:..."}`: the account's own friend invite.
    FriendInvite,
    /// Sends one friend packet (the bot-owner packets) to a friend.
    SendPacket {
        account: String,
        content_type: String,
        payload: Vec<u8>,
    },
    /// The profile pieces of an "Add a bot" card:
    /// `{"name", "about", "automated", "avatarPng", "commands": [{"name","description"}]}`.
    BotCard,
    /// Whether this account is currently a member of `space`.
    IsMember {
        space: String,
    },
    /// Whether `request`'s device is one of its requester's current devices
    /// in this account's own copy of the requester's governance (`{"known"}`):
    /// the proof that an add request claiming an owner is that owner's.
    BotAddRequesterKnown {
        request: hub_core::bot_add::BotAddRequest,
    },
    /// Whether `code` is a live bot add code of this account.
    BotAddCodeLives {
        code: String,
    },
    /// Whether `request`'s device signature matches one of the requester's
    /// current devices in `space`.
    VerifyBotAddRequest {
        space: String,
        invite: String,
        request: hub_core::bot_add::BotAddRequest,
    },
    /// The account's local storage as the app's Storage screen reads it:
    /// `{"capturedAtMs", "totalBytes", "partial", "byScope", "byKind", "files", "yapps",
    /// "unsharedScopes", "yappCleanup"}`.
    StorageSnapshot,
    /// Removes local copies in one chat (`space:<id>`), oldest first, never a last copy, and
    /// with `only_channels` only in those channels (plus files that name no channel), never a
    /// copy whose content a file outside them also holds:
    /// `{"removed", "failed", "freedBytes"}`. A dry run removes nothing and answers
    /// `{"dryRun": true, "wouldRemove", "wouldFreeBytes"}`.
    StoragePrune {
        older_than_ms: u64,
        target_bytes: Option<u64>,
        scope: String,
        kind: Option<String>,
        only_channels: Option<Vec<String>>,
        dry_run: bool,
    },
    /// Stops (`unshared`) or resumes resharing one file (its storage key) or one chat
    /// (`space:<id>`); exactly one of the two. Answers `{"unshared"}`.
    StorageUnshare {
        file: Option<String>,
        chat: Option<String>,
        unshared: bool,
    },
    /// The account, Spaces, mirrors and network.
    Status,
}

/// A bot's account, as the host uses it.
pub trait BotAccount: Send + Sync + 'static {
    /// The account id, lowercase hex.
    fn account_id(&self) -> Option<String>;
    /// Every state change the account publishes; the event source reads these.
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<hub_app::StateInvalidation>;
    /// Replaces every mirrored Space's file mode.
    fn set_mirror_file_modes(&self, modes: &BTreeMap<String, MirrorFiles>);
    /// The account's data folder (its store, blobs, sealed bot documents).
    fn data_dir(&self) -> PathBuf;
    fn call(&self, call: AccountCall) -> BoxFuture<'_, Result<Value, AccountError>>;
    /// Every bot-owner packet (pairing, grants, control) the account receives from a friend.
    fn subscribe_owner_packets(
        &self,
    ) -> tokio::sync::broadcast::Receiver<hub_app::bot_owner::BotOwnerPacket>;
    /// Every "Add a bot" call this account's endpoint receives.
    fn subscribe_bot_add_calls(&self) -> tokio::sync::mpsc::UnboundedReceiver<hub_app::BotAddCall>;
    /// Every channel Yapp update this device stores, after the host subscribed.
    fn subscribe_yapp_updates(
        &self,
    ) -> tokio::sync::broadcast::Receiver<hub_app::webxdc::WebxdcUpdateNotice>;
    /// The bot's verified interactions (button presses, select choices, Yapp calls). Holding a
    /// receiver is what tells the app a script listens; it is dropped while the script stops.
    fn subscribe_bot_interactions(&self) -> tokio::sync::broadcast::Receiver<BotInteractionEvent>;
    /// Declares what this bot accepts ([`hub_app::ScopedRoomUseCases::declare_bot_host`]);
    /// replaces the declaration before.
    fn declare_bot_host(&self, declarations: BotHostDeclarations);
    /// Answers one interaction on the session it came in on
    /// ([`hub_app::ScopedRoomUseCases::reply_bot_interaction`]).
    fn reply_bot_interaction(
        &self,
        room_id: RoomId,
        sender: AccountId,
        call_id: BotCallId,
        answer: BotReplyAnswer,
    ) -> Result<(), AccountError>;
    /// The app's content-free interaction counters ([`hub_app::ScopedRoomUseCases::bot_host_status`]).
    fn bot_host_status(&self) -> BotHostStatus;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_modes_parse() {
        assert_eq!(MirrorFiles::parse("all").unwrap(), MirrorFiles::All);
        assert_eq!(MirrorFiles::parse("none").unwrap(), MirrorFiles::None);
        assert_eq!(
            MirrorFiles::parse("recent").unwrap(),
            MirrorFiles::Recent { days: 30 }
        );
        assert_eq!(
            MirrorFiles::parse("recent:7").unwrap(),
            MirrorFiles::Recent { days: 7 }
        );
        assert!(MirrorFiles::parse("recent:0").is_err());
        assert!(MirrorFiles::parse("pinned").is_err());
        assert_eq!(
            MirrorFiles::Recent { days: 2 }.mode(),
            hub_app::MirrorFileMode::Recent {
                max_age_ms: 2 * 86_400_000
            }
        );
    }
}

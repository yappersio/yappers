//! Notifications while the webview is paused (test round 2026-10-15 #3, Android).
//!
//! In the foreground the webview's watchers decide what notifies (`app/notifications/`). Android
//! pauses the webview when the app leaves the screen, so from the window's `Suspended` to its
//! `Resumed` this module decides instead, from the same events the webview would have heard:
//! a `Conversation` or `SpaceChannel` invalidation, and a DM call that starts ringing here.
//! Nothing polls: it only reads the newest page of the conversation an event names.
//!
//! The rules are the webview's (`notificationDecision.ts`), on a snapshot the webview pushes
//! whenever they or the names change ([`set_background_notify_policy`]): notifications on, Do Not
//! Disturb, muted Spaces, channels and chats, each Space's level (all, only mentions, nothing),
//! whether content shows, the names the reader is mentioned by and the localized wording. While
//! the app is locked every notice is the locked one. A message is news once: the newest one past
//! what this module already told of, and never one older than the moment the app went to the
//! background (the webview told of those).
//!
//! The decision is platform-neutral; only Android shows it (`android_background.rs`), one
//! notification per conversation so the webview's own after a resume replaces it.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use hub_app::{
    ScopedMessageContent, ScopedMessageView, ScopedReplyState, ScopedTextReference,
    ScopedTextReferenceTarget,
};
use hub_core::ids::{AccountId, RoomChannelId, RoomId, RoomOperationId};
use hub_core::sync::LockExt;
use hub_store::{ChatLockTarget, RoomScopedReadMarkerPosition};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

use serde::Deserialize;

/// The most entries a list or map of the policy may carry.
const MAX_POLICY_ENTRIES: usize = 4_096;
/// The longest body, in characters, as `MAX_NOTICE_BODY` in `notificationText.ts`.
const MAX_NOTICE_BODY: usize = 160;
/// The newest messages read for an event: what can have arrived since the last one.
const PAGE_MESSAGES: usize = 20;
/// The conversations whose last notified message is remembered.
const MAX_REMEMBERED: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub(crate) enum Level {
    All,
    Mentions,
    Nothing,
}

/// The wording, from the catalog: templates with `{space}`, `{channel}`, `{sender}`, `{text}`
/// and `{name}` where the webview's functions take arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "camelCase")]
pub(crate) struct NoticeCopy {
    new_message: String,
    new_mention: String,
    /// `{count}` new messages, for a summary whose text does not show.
    new_messages: String,
    /// `{count}` new messages with the newest `{text}`, for a summary that shows it.
    summary_body: String,
    channel_title: String,
    channel_only_title: String,
    channel_body: String,
    mention_body: String,
    call_title: String,
    call_title_hidden: String,
    call_video_title: String,
    call_video_title_hidden: String,
    call_body: String,
    locked_title: String,
    locked_body: String,
    /// The Android `dataSync` notice while files cross in the background.
    transfer_channel: String,
    transfer_title: String,
    /// `{count}` transfers running.
    transfer_body: String,
    /// #173: the content-free notice of a locked chat, one message or several.
    notice_one: String,
    notice_many: String,
    /// A Yapp reminder's title, a fixed host label the Yapp cannot write: `{app}` (its name,
    /// never one posing as the product) and `{chat}` (`webxdc/reminders.rs`).
    #[serde(default)]
    yapp_title: String,
    /// A Yapp reminder's body while message text is hidden.
    #[serde(default)]
    yapp_hidden_body: String,
    /// The one summary of late Yapp reminders: `{count}` and `{apps}`.
    #[serde(default)]
    yapp_missed_title: String,
    #[serde(default)]
    yapp_missed_body: String,
}

/// #173: the localized words a locked chat's content-free notice uses. Desktop only:
/// the mobile background notice is built by the native code.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatLockNoticeCopy {
    pub notice_one: String,
    pub notice_many: String,
    /// H6: the locked app's notice body, put on every notice while the app is locked; when absent
    /// the content-free `notice_one` stands in.
    #[serde(default)]
    pub app_locked: String,
}

/// What the device knows of a Space or a group: its name, its channels' names, whether it is a
/// group chat (muted as `group:<id>`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpaceFacts {
    #[serde(default)]
    name: String,
    #[serde(default)]
    group: bool,
    #[serde(default)]
    channels: HashMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "camelCase")]
pub(crate) struct Policy {
    account_id: String,
    enabled: bool,
    show_content: bool,
    do_not_disturb: bool,
    /// Decisions from the webview's typed event registry; this is local policy, never wire data.
    events_enabled: HashMap<String, bool>,
    #[serde(default)]
    muted_spaces: HashSet<String>,
    /// `<space>/<channel>`, as `channelMuteKey`.
    #[serde(default)]
    muted_channels: HashSet<String>,
    /// `dm:<peer>` and `group:<space>`, as the chat preferences.
    #[serde(default)]
    muted_chats: HashSet<String>,
    /// Absolute local deadlines. A listed mute without one is permanent.
    #[serde(default)]
    muted_until: HashMap<String, u64>,
    /// The level of each Space the webview knows; a Space it does not know notifies of mentions.
    #[serde(default)]
    levels: HashMap<String, Level>,
    #[serde(default)]
    own_names: Vec<String>,
    /// Accepted friends and the names the device shows for them.
    #[serde(default)]
    contacts: HashMap<String, String>,
    #[serde(default)]
    spaces: HashMap<String, SpaceFacts>,
    copy: NoticeCopy,
}

impl Policy {
    fn bounded(&self) -> bool {
        [
            self.muted_spaces.len(),
            self.muted_channels.len(),
            self.muted_chats.len(),
            self.muted_until.len(),
            self.levels.len(),
            self.own_names.len(),
            self.contacts.len(),
            self.spaces.len(),
        ]
        .into_iter()
        .all(|count| count <= MAX_POLICY_ENTRIES)
            && self.events_enabled.len() <= 64
            && self
                .spaces
                .values()
                .all(|space| space.channels.len() <= MAX_POLICY_ENTRIES)
    }

    /// Whether anything can notify at all.
    fn open(&self) -> bool {
        self.enabled && !self.do_not_disturb
    }

    fn event_enabled(&self, kind: &str) -> bool {
        self.events_enabled.get(kind).copied().unwrap_or(false)
    }

    fn message_wakes_enabled(&self) -> bool {
        [
            "directMessage",
            "channelMessage",
            "mention",
            "reply",
            "roleMention",
        ]
        .iter()
        .any(|kind| self.event_enabled(kind))
    }

    fn chat_muted(&self, key: &str) -> bool {
        self.muted_chats.contains(key) && self.active(&format!("chat:{key}"))
    }

    fn active(&self, key: &str) -> bool {
        self.muted_until
            .get(key)
            .is_none_or(|until| hub_core::time::unix_now_ms().map_or(true, |now| now < *until))
    }

    fn channel_muted(&self, room: &str, channel: &str) -> bool {
        let key = format!("{room}/{channel}");
        (self.muted_spaces.contains(room) && self.active(&format!("space:{room}")))
            || (self.muted_channels.contains(&key) && self.active(&format!("channel:{key}")))
    }
}

/// One notification: its words and the conversation a tap opens (`noticeTarget.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub title: String,
    pub body: String,
    pub target: Option<String>,
}

pub(crate) type AndroidNoticeTask = Box<dyn FnOnce() + Send>;

/// A displayed notice retains no excerpts. A partial read can show a preview
/// only for a freshly resolved subject, or a count for posts outside the page.
#[derive(Clone)]
struct DisplayedChannel {
    generation: u64,
    stay: std::sync::Weak<BackgroundStay>,
    highest: RoomScopedReadMarkerPosition,
    count: usize,
    chat_locked: bool,
    app_locked: bool,
    hidden: bool,
}

pub(crate) enum ChannelRead {
    Keep,
    Dismiss,
    Retry,
    Replace(WarmPost),
}

#[derive(Default)]
pub(crate) struct AndroidNoticeQueue {
    /// Some while the account's single adapter worker is scheduled or running.
    pending: Mutex<Option<VecDeque<AndroidNoticeTask>>>,
    privacy: Mutex<AndroidNoticePrivacy>,
    displayed: Mutex<HashMap<AndroidNoticeChannel, DisplayedChannel>>,
}

#[derive(Default)]
struct AndroidNoticePrivacy {
    generation: u64,
    changes: usize,
}

impl AndroidNoticeQueue {
    pub(crate) fn submit(
        self: &Arc<Self>,
        work: impl FnOnce() + Send + 'static,
        schedule: impl FnOnce(AndroidNoticeTask),
    ) {
        {
            let mut pending = self.pending.lock_unpoisoned();
            if let Some(pending) = pending.as_mut() {
                pending.push_back(Box::new(work));
                return;
            }
            *pending = Some(VecDeque::from([Box::new(work) as AndroidNoticeTask]));
        }
        let queue = Arc::clone(self);
        schedule(Box::new(move || {
            loop {
                let next = {
                    let mut pending = queue.pending.lock_unpoisoned();
                    let next = pending.as_mut().and_then(VecDeque::pop_front);
                    if next.is_none() {
                        *pending = None;
                    }
                    next
                };
                let Some(next) = next else { return };
                // The adapter answers after the Android UI action completes.
                next();
            }
        }));
    }

    pub(crate) fn generation(&self) -> Option<u64> {
        let privacy = self.privacy.lock_unpoisoned();
        (privacy.changes == 0).then_some(privacy.generation)
    }

    pub(crate) fn begin_privacy_change(&self) {
        let mut privacy = self.privacy.lock_unpoisoned();
        privacy.generation = privacy.generation.wrapping_add(1);
        privacy.changes += 1;
    }

    pub(crate) fn end_privacy_change(&self) {
        self.privacy.lock_unpoisoned().changes -= 1;
    }

    // Never hold the privacy gate while waiting for the plugin or reading the
    // store. Only the synchronous UI commit must be ordered with a lock change.
    fn commit(&self, generation: u64, display: impl FnOnce() -> bool) -> bool {
        let privacy = self.privacy.lock_unpoisoned();
        privacy.changes == 0 && privacy.generation == generation && display()
    }

    fn remember(
        &self,
        post: &WarmPost,
        batch: &ChannelBatch,
        unread: &[&PendingMessage],
        count: usize,
        locked: bool,
    ) {
        let mut shown = self.displayed.lock_unpoisoned();
        // A replacement may resolve only part of the confirmed set. Preserve
        // the upper bound even when no preview fits on the current page.
        let previous = shown.get(&batch.channel).filter(|previous| {
            previous.stay.ptr_eq(&Arc::downgrade(&post.stay))
                && (batch.replacement || previous.generation == post.generation)
        });
        let Some(highest) = unread
            .iter()
            .map(|message| message.position)
            .chain(previous.map(|p| p.highest))
            .max()
        else {
            return;
        };
        shown.insert(
            batch.channel,
            DisplayedChannel {
                generation: post.generation,
                stay: Arc::downgrade(&post.stay),
                highest,
                count,
                chat_locked: batch.chat_locked,
                app_locked: batch.app_locked || locked,
                hidden: batch.hidden,
            },
        );
    }

    /// Called on the ordered adapter worker. Do no vault or page work for
    /// a complete read, a duplicate marker or a stale session.
    pub(crate) async fn after_read(
        &self,
        state: &crate::state::DesktopState,
        account: AccountId,
        channel: AndroidNoticeChannel,
        through: Option<RoomScopedReadMarkerPosition>,
        stay: Option<&Arc<BackgroundStay>>,
    ) -> ChannelRead {
        self.after_read_in(&SESSION, state, account, channel, through, stay)
            .await
    }

    async fn after_read_in(
        &self,
        session: &BackgroundNoticeSession,
        state: &crate::state::DesktopState,
        account: AccountId,
        channel: AndroidNoticeChannel,
        through: Option<RoomScopedReadMarkerPosition>,
        stay: Option<&Arc<BackgroundStay>>,
    ) -> ChannelRead {
        let mut plan = self.plan_read(account, channel, through, stay);
        let ChannelRead::Replace(post) = &mut plan else {
            return plan;
        };
        let WarmContent::Channel(batch) = &mut post.content else {
            return ChannelRead::Dismiss;
        };
        // Release all queue and report locks before opening the page. Only
        // already shown, still readable operations may supply the new body.
        let since = post.stay.since;
        let mut remaining = false;
        let result = state
            .with_background_channel_page(
                account,
                channel.room,
                channel.channel,
                PAGE_MESSAGES,
                |page, read_marker| {
                    let marker = read_marker()?;
                    let Some(active) = session.policy.lock_unpoisoned().clone() else {
                        return Ok(());
                    };
                    if active.account_id != batch.account {
                        return Ok(());
                    }
                    batch.chat_locked |=
                        state.chat_lock_is_locked(ChatLockTarget::room(channel.room));
                    batch.hidden |= batch.chat_locked && state.chat_lock_entry_hidden();
                    batch.app_locked |= locked(state);
                    remaining = batch.refresh(
                        &active,
                        account,
                        since,
                        marker,
                        page.messages
                            .iter()
                            .map(|message| ChannelNoticeView::from_message(message, account)),
                    );
                    Ok(())
                },
            )
            .await;
        use crate::state::{DesktopStateError, ScopedErrorKind};
        match result {
            Ok(()) if remaining => plan,
            Ok(())
            | Err(DesktopStateError::Scoped(
                ScopedErrorKind::NotFound
                | ScopedErrorKind::NotMember
                | ScopedErrorKind::NoChannelAccess,
            )) => ChannelRead::Dismiss,
            Err(_) => ChannelRead::Retry,
        }
    }

    fn plan_read(
        &self,
        account: AccountId,
        channel: AndroidNoticeChannel,
        through: Option<RoomScopedReadMarkerPosition>,
        stay: Option<&Arc<BackgroundStay>>,
    ) -> ChannelRead {
        let Some(shown) = self.displayed.lock_unpoisoned().get(&channel).cloned() else {
            return ChannelRead::Dismiss;
        };
        if through.is_none() && shown.count != 0 {
            return ChannelRead::Keep;
        }
        if through.is_some_and(|marker| marker >= shown.highest) {
            return ChannelRead::Dismiss;
        }
        let Some(stay) = stay.filter(|stay| shown.stay.ptr_eq(&Arc::downgrade(stay))) else {
            return ChannelRead::Dismiss;
        };
        let Some(reported) = stay
            .channels
            .lock_unpoisoned()
            .get(&(account, channel))
            .cloned()
        else {
            return ChannelRead::Dismiss;
        };
        {
            let mut tracked = reported.lock_unpoisoned();
            if let Some(marker) = through {
                tracked.reconcile(marker);
            }
            if tracked.operations.is_empty() {
                return ChannelRead::Dismiss;
            }
            if tracked.operations.len() == shown.count {
                return ChannelRead::Keep;
            }
        }
        // If a lock is changing, commit will refuse this generation and
        // the read is retried after the change (or retired by its full clear).
        let generation = self.generation().unwrap_or(shown.generation);
        ChannelRead::Replace(WarmPost {
            generation,
            stay: Arc::clone(stay),
            content: WarmContent::Channel(ChannelBatch {
                account: crate::state::encode_id(account.as_bytes()),
                channel,
                messages: Vec::new(),
                reported,
                replacement: true,
                chat_locked: shown.chat_locked,
                app_locked: shown.app_locked || generation != shown.generation,
                hidden: shown.hidden,
            }),
        })
    }

    /// Reads and display attempts share one retry budget. Retract the old
    /// preview immediately, retaining only the information needed to retry.
    pub(crate) fn apply_read(
        &self,
        (account, channel): (AccountId, AndroidNoticeChannel),
        stay: &Arc<BackgroundStay>,
        decision: ChannelRead,
        retry: bool,
        display: impl FnOnce(WarmPost) -> bool,
        dismiss: impl FnOnce() -> bool,
    ) {
        let work = PendingRetry::Read(account, channel);
        let failed = match decision {
            ChannelRead::Keep => false,
            ChannelRead::Dismiss => {
                if dismiss() {
                    self.dismissed(channel);
                }
                stay.confirmed(work);
                return;
            }
            ChannelRead::Replace(post) => !display(post),
            ChannelRead::Retry => true,
        };
        if !failed {
            stay.confirmed(work);
            return;
        }
        dismiss();
        if let Some(shown) = self.displayed.lock_unpoisoned().get_mut(&channel)
            && shown.stay.ptr_eq(&Arc::downgrade(stay))
        {
            // The failed marker may have covered no reported messages. The
            // next successful read still has to restore the missing notice.
            shown.count = 0;
            stay.rejected(work, retry);
        }
    }

    pub(crate) fn dismissed(&self, channel: AndroidNoticeChannel) {
        self.displayed.lock_unpoisoned().remove(&channel);
    }

    pub(crate) fn privacy_clear(&self, clear: impl FnOnce()) {
        clear();
        self.forget_displayed();
    }

    pub(crate) fn forget_displayed(&self) {
        self.displayed.lock_unpoisoned().clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AndroidNoticeChannel {
    pub room: RoomId,
    pub channel: RoomChannelId,
}

impl AndroidNoticeChannel {
    pub(crate) fn tag(self) -> String {
        use crate::state::encode_id;
        format!(
            "channel:{}/{}",
            encode_id(self.room.as_bytes()),
            encode_id(self.channel.as_bytes())
        )
    }

    pub(crate) fn from_tag(tag: &str) -> Option<Self> {
        let (room, channel) = tag.strip_prefix("channel:")?.split_once('/')?;
        let room = data_encoding::HEXLOWER
            .decode(room.as_bytes())
            .ok()?
            .try_into()
            .ok()?;
        let channel = data_encoding::HEXLOWER
            .decode(channel.as_bytes())
            .ok()?
            .try_into()
            .ok()?;
        Some(Self {
            room: RoomId::from_bytes(room),
            channel: RoomChannelId::from_bytes(channel),
        })
    }
}

type ChannelReports = HashMap<(AccountId, AndroidNoticeChannel), Arc<Mutex<ReportedChannel>>>;

/// A new allocation for every suspension, even in the same millisecond.
pub(crate) struct BackgroundStay {
    since: u64,
    channels: Mutex<ChannelReports>,
    retries: Mutex<NoticeRetries>,
}

impl BackgroundStay {
    fn new(since: u64) -> Arc<Self> {
        Arc::new(Self {
            since,
            channels: Mutex::default(),
            retries: Mutex::default(),
        })
    }
}

/// Reopen only conversations whose last delivery failed. Keep identifiers
/// instead of rendered text so a retry observes newer reads, locks and mutes.
pub(crate) type NoticeScope = (AccountId, hub_app::StateInvalidationScope);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PendingRetry {
    Changed(NoticeScope),
    Read(AccountId, AndroidNoticeChannel),
}

#[derive(Default)]
struct NoticeRetries {
    ready: HashSet<PendingRetry>,
    waiting: HashSet<PendingRetry>,
}

impl BackgroundStay {
    pub(crate) fn rejected(&self, scope: PendingRetry, retry: bool) {
        let mut retries = self.retries.lock_unpoisoned();
        if retry {
            retries.waiting.insert(scope);
        } else {
            retries.waiting.remove(&scope);
            retries.ready.insert(scope);
            RETRY_WAKE.notify_one();
        }
    }

    pub(crate) fn retry_on_change(&self) {
        let mut retries = self.retries.lock_unpoisoned();
        let waiting = std::mem::take(&mut retries.waiting);
        retries.ready.extend(waiting);
        if !retries.ready.is_empty() {
            RETRY_WAKE.notify_one();
        }
    }

    fn take_ready(&self) -> HashSet<PendingRetry> {
        std::mem::take(&mut self.retries.lock_unpoisoned().ready)
    }

    pub(crate) fn confirmed(&self, scope: PendingRetry) {
        let mut retries = self.retries.lock_unpoisoned();
        retries.ready.remove(&scope);
        retries.waiting.remove(&scope);
    }
}

static RETRY_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

struct ReportedChannel {
    read_through: RoomScopedReadMarkerPosition,
    operations: HashSet<RoomOperationId>,
    pending: HashSet<RoomOperationId>,
    // Ordered by the highest bit that differs from read_through in the fixed-width cursor.
    by_position: BTreeMap<u32, Vec<RoomScopedReadMarkerPosition>>,
}

impl Default for ReportedChannel {
    fn default() -> Self {
        Self {
            read_through: RoomScopedReadMarkerPosition::new(
                0,
                RoomOperationId::from_bytes([0; 32]),
            ),
            operations: HashSet::new(),
            pending: HashSet::new(),
            by_position: BTreeMap::new(),
        }
    }
}

impl ReportedChannel {
    fn bucket(&self, position: RoomScopedReadMarkerPosition) -> u32 {
        const OPERATION_BITS: u32 = 256;
        let time_difference = self.read_through.created_at_ms ^ position.created_at_ms;
        if time_difference != 0 {
            return OPERATION_BITS + u64::BITS - time_difference.leading_zeros();
        }
        let mut bits = OPERATION_BITS;
        for (&read, &message) in self
            .read_through
            .operation_id
            .as_bytes()
            .iter()
            .zip(position.operation_id.as_bytes())
        {
            let difference = read ^ message;
            if difference != 0 {
                return bits - difference.leading_zeros();
            }
            bits -= u8::BITS;
        }
        0
    }

    fn record(&mut self, position: RoomScopedReadMarkerPosition) {
        #[cfg(test)]
        measure_delivery(|cost| cost.visits += 1);
        if self.operations.insert(position.operation_id) {
            let bucket = self.bucket(position);
            self.by_position.entry(bucket).or_default().push(position);
        }
    }

    fn reconcile(&mut self, marker: RoomScopedReadMarkerPosition) {
        if marker <= self.read_through {
            return;
        }
        let boundary = self.bucket(marker);
        self.read_through = marker;
        let remaining = self.by_position.split_off(&boundary);
        let read = std::mem::replace(&mut self.by_position, remaining);
        for position in read.into_values().flatten() {
            #[cfg(test)]
            measure_delivery(|cost| cost.visits += 1);
            self.operations.remove(&position.operation_id);
        }
        // Only the boundary bucket overlaps the marker. Its survivors move to lower buckets,
        // so each position is revisited at most once per bit over the entire suspension.
        if let Some(overlap) = self.by_position.remove(&boundary) {
            for position in overlap {
                #[cfg(test)]
                measure_delivery(|cost| cost.visits += 1);
                if position <= marker {
                    self.operations.remove(&position.operation_id);
                } else {
                    let bucket = self.bucket(position);
                    self.by_position.entry(bucket).or_default().push(position);
                }
            }
        }
    }
}

/// The installed policy and the messages reported during the current background stay.
struct BackgroundNoticeSession {
    policy: Mutex<Option<Arc<Policy>>>,
    stay: Mutex<Option<Arc<BackgroundStay>>>,
    #[cfg(test)]
    before_dispatch: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_lock_sample: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_reconcile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_handoff: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    receipt_at: Option<u64>,
}

static SESSION: BackgroundNoticeSession = BackgroundNoticeSession {
    policy: Mutex::new(None),
    stay: Mutex::new(None),
    #[cfg(test)]
    before_dispatch: Mutex::new(None),
    #[cfg(test)]
    after_lock_sample: Mutex::new(None),
    #[cfg(test)]
    after_reconcile: Mutex::new(None),
    #[cfg(test)]
    before_handoff: Mutex::new(None),
    #[cfg(test)]
    receipt_at: None,
};
/// The newest message told of per conversation key, by the time it reached this device.
static TOLD: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
/// How many messages each conversation's notice tells of since the app went to the background:
/// a catch-up updates one notice per conversation ("3 new messages") instead of one each (m12).
static TOLD_COUNTS: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

/// Forgets the policy and every "told" mark: they belong to the account that
/// just ended, and the next account installs its own policy.
pub(crate) fn forget_process_state() {
    #[cfg(target_os = "android")]
    crate::android_background::forget_notice_session();
    let mut policy = SESSION.policy.lock_unpoisoned();
    *policy = None;
    SESSION.stay.lock_unpoisoned().take();
    *TOLD.lock_unpoisoned() = None;
    *TOLD_COUNTS.lock_unpoisoned() = None;
}

#[cfg(test)]
pub(crate) fn poison_process_state_for_test() {
    SESSION.set_stay(Some(1));
    *TOLD.lock_unpoisoned() = Some(HashMap::new());
    *TOLD_COUNTS.lock_unpoisoned() = Some(HashMap::new());
}

#[cfg(test)]
pub(crate) fn process_state_is_empty_for_test() -> bool {
    SESSION.policy.lock_unpoisoned().is_none()
        && SESSION.stay.lock_unpoisoned().is_none()
        && TOLD.lock_unpoisoned().is_none()
        && TOLD_COUNTS.lock_unpoisoned().is_none()
}

#[cfg(feature = "gui")]
/// The webview's snapshot of the rules (see the module doc); `null` forgets it, and nothing
/// notifies from here until the next one. Keep the local policy even if its wake interests
/// cannot be published yet so the webview can retry publication.
#[tauri::command]
pub fn set_background_notify_policy(
    state: crate::account_host::Active,
    policy: Option<Policy>,
) -> Result<(), String> {
    apply_background_notify_policy(&SESSION, &state, policy, |interests, allowed| {
        state.sibling_wake_interests(interests, allowed)
    })
}

#[cfg(feature = "gui")]
fn apply_background_notify_policy(
    session: &BackgroundNoticeSession,
    state: &crate::state::DesktopState,
    policy: Option<Policy>,
    publish: impl FnOnce(WakeInterests, bool) -> Result<(), String>,
) -> Result<(), String> {
    let policy = match policy {
        Some(policy) if !policy.bounded() => return Err("background_policy_too_large".to_owned()),
        Some(policy) if !state.background_policy_account_matches(&policy.account_id) => {
            return Err("account_mismatch".to_owned());
        }
        other => other,
    };
    let policy = {
        let mut installed = session.policy.lock_unpoisoned();
        if installed.as_deref() != policy.as_ref() {
            *installed = policy.map(Arc::new);
        }
        installed.clone()
    };
    if let Some(stay) = session.stay.lock_unpoisoned().as_ref() {
        stay.retry_on_change();
    }
    let interests = policy.as_deref().map(wake_interests);
    let notifications_allowed = policy.as_deref().is_some_and(Policy::open);
    if let Some(interests) = interests {
        publish(interests, notifications_allowed)?;
    }
    Ok(())
}

/// What this device's sibling-woken notifications follow, mirrored into its account core.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WakeInterests {
    pub account_id: String,
    pub enabled: bool,
    /// All-messages Spaces; Rust expands their channels from native metadata.
    pub all_spaces: Vec<String>,
    /// Only explicit choices: muted channels, and All channels outside `all_spaces`.
    pub channels: Vec<(String, String, bool)>,
    /// Muted and "Nothing" Spaces and muted groups; they need no channel entries.
    pub muted: Vec<String>,
}

#[cfg(test)]
thread_local! {
    static MUTE_SELECTOR_VISITS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn channel_mute_selector(key: &str) -> Option<(&str, &str)> {
    #[cfg(test)]
    MUTE_SELECTOR_VISITS.with(|visits| visits.set(visits.get().map(|count| count + 1)));
    key.split_once('/')
}

pub(crate) fn wake_interests(policy: &Policy) -> WakeInterests {
    // The account core canonicalizes these sets after decoding the IDs.
    let muted: HashSet<String> = policy
        .muted_spaces
        .iter()
        .filter(|key| policy.active(&format!("space:{key}")))
        .cloned()
        .chain(
            policy
                .levels
                .iter()
                .filter(|(_, level)| **level == Level::Nothing)
                .map(|(room, _)| room.clone()),
        )
        .chain(
            policy
                .muted_chats
                .iter()
                .filter(|key| policy.chat_muted(key))
                .filter_map(|key| key.strip_prefix("group:").map(str::to_owned)),
        )
        .collect();
    let all_spaces: HashSet<String> = policy
        .levels
        .iter()
        .filter(|(room, level)| **level == Level::All && !muted.contains(*room))
        .map(|(room, _)| room.clone())
        .collect();
    let mut channels = HashMap::new();
    for key in &policy.muted_channels {
        if let Some((room, channel)) = channel_mute_selector(key)
            && policy.active(&format!("channel:{key}"))
            && !muted.contains(room)
        {
            channels.insert((room.to_owned(), channel.to_owned()), false);
        }
    }
    // Only groups with an implicit level need per-channel All overrides. Explicit All
    // spaces use all_spaces, and the selector map already indexes the channel mutes.
    if channel_events_open(policy) {
        for (room, space) in &policy.spaces {
            if !space.group || policy.levels.contains_key(room) || muted.contains(room) {
                continue;
            }
            for channel in space.channels.keys() {
                channels
                    .entry((room.clone(), channel.clone()))
                    .or_insert(true);
            }
        }
    }
    WakeInterests {
        account_id: policy.account_id.clone(),
        enabled: policy.open() && policy.message_wakes_enabled(),
        all_spaces: all_spaces.into_iter().collect(),
        channels: channels
            .into_iter()
            .map(|((room, channel), all)| (room, channel, all))
            .collect(),
        muted: muted.into_iter().collect(),
    }
}

fn policy() -> Option<Arc<Policy>> {
    SESSION.policy.lock_unpoisoned().clone()
}

/// The words of Android's `dataSync` notice for `count` running transfers.
pub(crate) struct TransferNotice {
    pub channel: String,
    pub title: String,
    pub body: String,
}

/// The Android transfer notice's wording; none until the webview pushed its policy.
pub(crate) fn transfer_notice(count: usize) -> Option<TransferNotice> {
    Some(transfer_notice_for(policy()?.as_ref(), count))
}

fn transfer_notice_for(policy: &Policy, count: usize) -> TransferNotice {
    let copy = &policy.copy;
    TransferNotice {
        channel: copy.transfer_channel.clone(),
        title: copy.transfer_title.clone(),
        body: render(&copy.transfer_body, &[("count", &count.to_string())]),
    }
}

/// The caller's name a call notice or call screen may show: only while the user's setting
/// shows content and the app is unlocked. A cold process has no policy until the webview
/// pushes one, so its call screens stay generic.
pub(crate) fn shown_caller<'p>(
    policy: Option<&'p Policy>,
    peer: &str,
    locked: bool,
) -> Option<&'p String> {
    policy
        .filter(|policy| policy.show_content && !locked)
        .and_then(|policy| policy.contacts.get(peer))
}

/// CallKit follows the same locked/content-hidden caller policy as native Android calls.
#[cfg(target_os = "ios")]
pub(crate) fn ios_caller(peer: &str, locked: bool) -> Option<String> {
    shown_caller(policy().as_deref(), peer, locked).cloned()
}

/// Whether the window is in the background now (Android pauses its webview there).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn in_background() -> bool {
    background_stay().is_some()
}

/// A Yapp reminder may notify: notifications on, no Do Not Disturb, and its chat, channel and
/// Space not muted. A Space's level does not apply: the person asked for the reminder.
pub(crate) fn yapp_reminder_open(
    policy: &Policy,
    target: &crate::yapp_notify::ReminderTarget,
) -> bool {
    use crate::yapp_notify::ReminderTarget;
    if !policy.open() {
        return false;
    }
    match target {
        ReminderTarget::Direct {
            peer_account_id, ..
        } => !policy.chat_muted(&format!("dm:{peer_account_id}")),
        ReminderTarget::Channel {
            space_id,
            channel_id,
            ..
        } => {
            !policy.channel_muted(space_id, channel_id)
                && !policy.chat_muted(&format!("group:{space_id}"))
        }
    }
}

/// The chat a Yapp reminder belongs to, as this device names it: the friend, the group, or
/// "Space › #channel"; the app's name when the device has none yet.
fn yapp_chat_name(policy: &Policy, target: &crate::yapp_notify::ReminderTarget) -> String {
    use crate::yapp_notify::ReminderTarget;
    match target {
        ReminderTarget::Direct {
            peer_account_id, ..
        } => policy
            .contacts
            .get(peer_account_id)
            .cloned()
            .unwrap_or_else(|| policy.copy.locked_title.clone()),
        ReminderTarget::Channel {
            space_id,
            channel_id,
            ..
        } => {
            let Some(space) = policy.spaces.get(space_id) else {
                return policy.copy.locked_title.clone();
            };
            match space.channels.get(channel_id) {
                Some(channel) if !space.group => render(
                    &policy.copy.channel_title,
                    &[("space", &space.name), ("channel", channel)],
                ),
                _ => space.name.clone(),
            }
        }
    }
}

/// A reminder's own words as one body: its title, then its text when it has one.
pub(crate) fn yapp_reminder_body(title: &str, body: &str) -> String {
    if body.is_empty() {
        title.to_owned()
    } else {
        format!("{title} — {body}")
    }
}

/// The tap target of a Yapp reminder, as `noticeTarget.ts` reads it (the conversation, plus
/// the Yapp to open there).
pub(crate) fn yapp_target(target: &crate::yapp_notify::ReminderTarget, instance: &str) -> String {
    let mut value = serde_json::to_value(target).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.insert("yapp".to_owned(), serde_json::Value::from(instance));
    }
    value.to_string()
}

/// The notices of `due` while the webview is paused: each fired reminder that may notify, then
/// at most one summary of the late ones. `chat_locked` names a locked chat's reminders, which
/// show the content-free notice; while the app is locked every notice is the locked one.
pub(crate) fn yapp_reminder_notices(
    policy: &Policy,
    due: &crate::yapp_notify::Due,
    app_locked: bool,
    entry_hidden: bool,
    chat_locked: impl Fn(&crate::yapp_notify::ReminderTarget) -> bool,
) -> Vec<Notice> {
    let copy = &policy.copy;
    let mut notices = Vec::new();
    for reminder in &due.fire {
        if !yapp_reminder_open(policy, &reminder.target) {
            continue;
        }
        let target = yapp_target(&reminder.target, &reminder.instance);
        notices.push(if app_locked {
            locked_notice(policy)
        } else if chat_locked(&reminder.target) {
            chat_locked_notice(policy, (!entry_hidden).then_some(target), 1)
        } else {
            Notice {
                title: render(
                    &copy.yapp_title,
                    &[
                        ("app", &reminder.app),
                        ("chat", &yapp_chat_name(policy, &reminder.target)),
                    ],
                ),
                // The Yapp's own words only where message text may show.
                body: if policy.show_content {
                    yapp_reminder_body(&reminder.title, &reminder.body)
                } else {
                    copy.yapp_hidden_body.clone()
                },
                target: Some(target),
            }
        });
    }
    let open: Vec<_> = due
        .missed
        .iter()
        .filter(|reminder| yapp_reminder_open(policy, &reminder.target))
        .cloned()
        .collect();
    if let Some(summary) = crate::yapp_notify::missed_summary(&open) {
        notices.push(if app_locked {
            locked_notice(policy)
        } else {
            let locked_chat = open.iter().any(|reminder| chat_locked(&reminder.target));
            Notice {
                title: copy.yapp_missed_title.clone(),
                body: render(
                    &copy.yapp_missed_body,
                    &[
                        ("count", &summary.count().to_string()),
                        // A locked chat's Yapp is not named.
                        (
                            "apps",
                            &if locked_chat {
                                String::new()
                            } else {
                                summary.apps().join(", ")
                            },
                        ),
                    ],
                ),
                target: if locked_chat && entry_hidden {
                    None
                } else {
                    summary.target_text()
                },
            }
        });
    }
    notices
}

/// Shows `due` natively while the webview is paused (`webxdc/reminders.rs`).
#[cfg(target_os = "android")]
pub(crate) fn tell_yapp_reminders(
    state: &crate::state::DesktopState,
    due: &crate::yapp_notify::Due,
) {
    let Some(stay) = background_stay() else {
        return;
    };
    let Some(generation) = crate::android_background::notice_generation(state, &stay) else {
        return;
    };
    let Some(account) = state.event_account_id() else {
        return;
    };
    let account = crate::state::encode_id(account.as_bytes());
    let Some(policy) = policy().filter(|policy| policy.account_id == account) else {
        tracing::info!("Yapp reminder: suppressed, no notification policy from the app");
        return;
    };
    let app_locked = state
        .app_lock_status()
        .map_or(true, |status| status.locked());
    let chat_locked = |target: &crate::yapp_notify::ReminderTarget| {
        let key = match target {
            crate::yapp_notify::ReminderTarget::Direct {
                peer_account_id, ..
            } => format!("dm:{peer_account_id}"),
            crate::yapp_notify::ReminderTarget::Channel { space_id, .. } => {
                format!("group:{space_id}")
            }
        };
        crate::state::parse_chat_key(&key).is_some_and(|target| state.chat_lock_is_locked(target))
    };
    for notice in yapp_reminder_notices(
        &policy,
        due,
        app_locked,
        state.chat_lock_entry_hidden(),
        chat_locked,
    ) {
        crate::android_background::notify(
            &account,
            generation.clone(),
            WarmContent::Rendered {
                notice,
                policy: policy.clone(),
                tell: None,
            },
        );
    }
}

/// The window went to the background (`now_ms`) or came back (`None`).
pub(crate) fn set_background(now_ms: Option<u64>) {
    SESSION.set_stay(now_ms);
    #[cfg(target_os = "android")]
    if now_ms.is_none() {
        crate::android_background::forget_displayed();
    }
    // Each background stay starts its own counts; on screen the app shows what is unread.
    TOLD_COUNTS.lock_unpoisoned().take();
}

/// Adds `fresh` newly told messages to `key`'s count; the conversation's count so far.
fn count_told(key: &str, fresh: usize) -> u32 {
    let mut counts = TOLD_COUNTS.lock_unpoisoned();
    let counts = counts.get_or_insert_with(HashMap::new);
    if counts.len() >= MAX_REMEMBERED && !counts.contains_key(key) {
        counts.clear();
    }
    let count = counts.entry(key.to_owned()).or_default();
    *count = count.saturating_add(u32::try_from(fresh.max(1)).unwrap_or(u32::MAX));
    *count
}

/// `notice` as a summary of `count` messages: the count, with the newest text when it shows.
/// A locked notice and a single message stay as they are.
pub(crate) fn summarized(policy: &Policy, notice: Notice, count: u32) -> Notice {
    if count <= 1 || notice.target.is_none() {
        return notice;
    }
    let copy = &policy.copy;
    let count = count.to_string();
    let generic = notice.body == copy.new_message || notice.body == copy.new_mention;
    let body = if generic {
        render(&copy.new_messages, &[("count", &count)])
    } else {
        render(
            &copy.summary_body,
            &[("count", &count), ("text", &notice.body)],
        )
    };
    Notice { body, ..notice }
}

impl BackgroundNoticeSession {
    fn set_stay(&self, now_ms: Option<u64>) {
        *self.stay.lock_unpoisoned() = now_ms.map(BackgroundStay::new);
    }
}

pub(crate) fn background_stay() -> Option<Arc<BackgroundStay>> {
    SESSION.stay.lock_unpoisoned().clone()
}

/// The earliest time a message of `key` that reached this device then is still news: not before
/// the app went to the background, and after the last one told of. A subject is chosen only
/// among those, so traffic after a told mention never brings that mention back (D4-04).
fn news_from(key: &str, background_since_ms: u64) -> u64 {
    TOLD.lock_unpoisoned()
        .as_ref()
        .and_then(|told| told.get(key))
        .map_or(background_since_ms, |last| {
            background_since_ms.max(last.saturating_add(1))
        })
}

/// Whether the message of `key` that reached this device at `received_ms` is news: after the
/// app went to the background and after the last one told of. Marks it told when it is.
fn first_tell(key: &str, received_ms: u64, background_since_ms: u64) -> bool {
    let mut told = TOLD.lock_unpoisoned();
    let told = told.get_or_insert_with(HashMap::new);
    if received_ms < background_since_ms || told.get(key).is_some_and(|last| received_ms <= *last) {
        return false;
    }
    if told.len() >= MAX_REMEMBERED && !told.contains_key(key) {
        told.clear();
    }
    told.insert(key.to_owned(), received_ms);
    true
}

// -- The rules --

fn channel_events_open(policy: &Policy) -> bool {
    policy.open()
        && ["channelMessage", "mention", "reply", "roleMention"]
            .iter()
            .any(|kind| policy.event_enabled(kind))
}

/// The level a channel message is weighed at, or `None` when nothing of it can notify.
fn channel_level(policy: &Policy, space_id: &str, channel_id: &str) -> Option<Level> {
    if !channel_events_open(policy) || policy.channel_muted(space_id, channel_id) {
        return None;
    }
    let group = policy.spaces.get(space_id).is_some_and(|space| space.group);
    if group && policy.chat_muted(&format!("group:{space_id}")) {
        return None;
    }
    let level = policy.levels.get(space_id).copied().unwrap_or(if group {
        Level::All
    } else {
        Level::Mentions
    });
    (level != Level::Nothing).then_some(level)
}

fn level_admits(level: Level, mention: bool) -> bool {
    match level {
        Level::All => true,
        Level::Mentions => mention,
        Level::Nothing => false,
    }
}

/// Whether a DM or a call from `peer` can notify: not muted. Native admission stores DMs and
/// rings calls only from accepted contacts, so the policy's names never gate it: they are the
/// webview's snapshot, which misses a friend accepted on a sibling while it was paused (D4-05).
fn direct_open(policy: &Policy, peer: &str) -> bool {
    policy.open() && !policy.chat_muted(&format!("dm:{peer}"))
}

/// Classify only existing, locally decoded links. Parsing never dials their endpoint hints.
fn direct_event_kind(text: &str) -> &'static str {
    let valid = |candidate: &str| {
        hub_app::ScopedInviteLink::parse(candidate).is_ok()
            || hub_app::ScopedJoinLink::parse(candidate).is_ok()
    };
    for prefix in [
        hub_app::SCOPED_INVITE_LINK_PREFIX,
        hub_app::SCOPED_JOIN_LINK_PREFIX,
    ] {
        for (start, _) in text.match_indices(prefix).take(64) {
            if text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let body = start + prefix.len();
            let end = text[body..]
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .map_or(text.len(), |end| body + end);
            if valid(&text[start..end]) {
                return "spaceInvite";
            }
        }
    }
    for (start, _) in text.match_indices("yappers://spaces/join?").take(64) {
        let tail = &text[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '`' | '"'))
            .unwrap_or(tail.len());
        let candidate = tail[..end].trim_end_matches(['.', ',', ';', '!', '?', ')', ']', '}']);
        if let Ok(url) = url::Url::parse(candidate) {
            let pairs: Vec<_> = url.query_pairs().collect();
            if pairs.len() == 1 && pairs[0].0 == "link" && valid(&pairs[0].1) {
                return "spaceInvite";
            }
        }
    }
    "directMessage"
}

fn direct_message_open(policy: &Policy, peer: &str, text: &str) -> bool {
    direct_open(policy, peer) && policy.event_enabled(direct_event_kind(text))
}

// -- The words --

/// `template` with each `{key}` of `values` replaced, in one pass: a value is never read again
/// as a template.
fn render(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').and_then(|close| {
            let key = &after[..close];
            values
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (close, *value))
        }) {
            Some((close, value)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` on one line, cut at [`MAX_NOTICE_BODY`] characters with an ellipsis.
fn excerpt(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_NOTICE_BODY {
        return line;
    }
    let cut: String = line.chars().take(MAX_NOTICE_BODY - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

fn locked_notice(policy: &Policy) -> Notice {
    Notice {
        title: policy.copy.locked_title.clone(),
        body: policy.copy.locked_body.clone(),
        target: None,
    }
}

/// #173: the fixed notice a chat-locked conversation shows, whatever the session's state. `target`
/// is kept only when the Locked chats entry is visible, so a hidden entry leaves nothing to open.
pub(crate) fn chat_locked_notice(policy: &Policy, target: Option<String>, count: u32) -> Notice {
    Notice {
        title: policy.copy.locked_title.clone(),
        body: if count <= 1 {
            policy.copy.notice_one.clone()
        } else {
            render(&policy.copy.notice_many, &[("count", &count.to_string())])
        },
        target,
    }
}

fn direct_target(peer: &str) -> String {
    serde_json::json!({ "kind": "direct", "peerAccountId": peer }).to_string()
}

pub(crate) fn direct_notice(policy: &Policy, peer: &str, text: &str, locked: bool) -> Notice {
    if locked {
        return locked_notice(policy);
    }
    let text = if policy.show_content {
        excerpt(text)
    } else {
        String::new()
    };
    Notice {
        // A friend the webview has no name for yet is told of under the app's name.
        title: policy
            .contacts
            .get(peer)
            .cloned()
            .unwrap_or_else(|| policy.copy.locked_title.clone()),
        body: if text.is_empty() {
            policy.copy.new_message.clone()
        } else {
            text
        },
        target: Some(direct_target(peer)),
    }
}

pub(crate) struct ChannelMessage<'a> {
    pub sender: Option<&'a str>,
    pub text: &'a str,
    pub mention: bool,
}

pub(crate) fn channel_notice(
    policy: &Policy,
    space_id: &str,
    channel_id: &str,
    message: &ChannelMessage<'_>,
    locked: bool,
) -> Notice {
    if locked {
        return locked_notice(policy);
    }
    let copy = &policy.copy;
    let space = policy.spaces.get(space_id);
    let channel_name = space
        .and_then(|space| space.channels.get(channel_id))
        .map_or("", String::as_str);
    let title = match space.filter(|space| !space.name.trim().is_empty()) {
        // A group chat is named by itself, as the webview's `channelNotice` is given it; so is a
        // Space whose channel the device has no name for yet.
        Some(space) if space.group || channel_name.is_empty() => space.name.clone(),
        None if channel_name.is_empty() => copy.locked_title.clone(),
        Some(space) => render(
            &copy.channel_title,
            &[("space", &space.name), ("channel", channel_name)],
        ),
        None => render(&copy.channel_only_title, &[("channel", channel_name)]),
    };
    let text = if policy.show_content {
        excerpt(message.text)
    } else {
        String::new()
    };
    let body = match message
        .sender
        .map(str::trim)
        .filter(|sender| !sender.is_empty())
    {
        _ if text.is_empty() => {
            if message.mention {
                copy.new_mention.clone()
            } else {
                copy.new_message.clone()
            }
        }
        None => text,
        Some(sender) => render(
            if message.mention {
                &copy.mention_body
            } else {
                &copy.channel_body
            },
            &[("sender", sender), ("text", &text)],
        ),
    };
    Notice {
        title,
        body,
        target: Some(
            serde_json::json!({ "kind": "channel", "spaceId": space_id, "channelId": channel_id })
                .to_string(),
        ),
    }
}

/// docs/design/threads.md: a new message of a thread the reader follows, or
/// one mentioning it, as the channel's notice says it, opening that thread.
pub(crate) fn thread_notice(
    policy: &Policy,
    space_id: &str,
    channel_id: &str,
    thread: &str,
    message: &ChannelMessage<'_>,
    locked: bool,
) -> Notice {
    let mut notice = channel_notice(policy, space_id, channel_id, message, locked);
    if notice.target.is_some() {
        notice.target = Some(
            serde_json::json!({
                "kind": "channel",
                "spaceId": space_id,
                "channelId": channel_id,
                "thread": thread,
            })
            .to_string(),
        );
    }
    notice
}

/// Whether a thread activity at `level` notifies: every followed thread's
/// message under "all", only a mention under "mentions".
pub(crate) fn thread_level_admits(level: Level, mention: bool) -> bool {
    level_admits(level, mention)
}

pub(crate) fn call_notice(policy: &Policy, peer: &str, locked: bool, video: bool) -> Notice {
    let copy = &policy.copy;
    let name = shown_caller(Some(policy), peer, locked);
    let (title, hidden) = if video {
        (&copy.call_video_title, &copy.call_video_title_hidden)
    } else {
        (&copy.call_title, &copy.call_title_hidden)
    };
    Notice {
        title: name.map_or_else(
            || hidden.clone(),
            |name| {
                if video {
                    // Keep the kind visible within Android's 120 UTF-16-unit title bound.
                    let short: String = name.chars().take(40).collect();
                    render(title, &[("name", &short)])
                } else {
                    render(title, &[("name", name)])
                }
            },
        ),
        body: copy.call_body.clone(),
        target: (!locked).then(|| direct_target(peer)),
    }
}

// -- Mentions (`mentions.ts`) --

use hub_app::sibling_wake::mentions_name;

fn mentions_any(text: &str, names: &[String]) -> bool {
    names.iter().any(|name| mentions_name(text, name))
}

/// Native notification facts from one admitted channel message.
struct ChannelNoticeView<'a> {
    author: AccountId,
    blocked_author: bool,
    /// The content is available here (not pending, deleted or malformed).
    available: bool,
    text: &'a str,
    references: &'a [ScopedTextReference],
    /// The channel's creation position, shared with the synchronized read marker.
    position: RoomScopedReadMarkerPosition,
    /// When it was received here, else when it was written.
    received_at_ms: u64,
    newcomer: bool,
    role_eligible: bool,
    role_mention: bool,
    /// An admitted mention or a reply to one of the reader's own messages.
    mentions_reader: bool,
}

impl<'a> ChannelNoticeView<'a> {
    fn from_message(message: &'a ScopedMessageView, account: AccountId) -> Self {
        let (available, text) = match &message.content {
            ScopedMessageContent::Available { text, .. } => {
                (true, text.as_deref().unwrap_or_default())
            }
            _ => (false, ""),
        };
        let reply_mentions_reader = message.reply_to.as_ref().is_some_and(|reply| {
            matches!(
                &reply.state,
                ScopedReplyState::Available {
                    mentions_reader: true,
                    ..
                } | ScopedReplyState::Deleted {
                    mentions_reader: true,
                    ..
                }
            )
        });
        let member_mention = message.references.iter().any(|reference| {
            matches!(&reference.target, ScopedTextReferenceTarget::Member { account_id, .. } if *account_id == account)
        });
        Self {
            author: message.author_account_id,
            blocked_author: message.blocked_author,
            available,
            text,
            references: &message.references,
            position: RoomScopedReadMarkerPosition::new(
                message.created_at_ms,
                message.create_operation_id,
            ),
            received_at_ms: message.received_at_ms.unwrap_or(message.created_at_ms),
            newcomer: message.newcomer,
            role_eligible: message.review.is_none(),
            role_mention: message.role_mention,
            mentions_reader: reply_mentions_reader || member_mention,
        }
    }

    fn mentions(&self, own_names: &[String]) -> bool {
        !self.newcomer
            && (self.mentions_reader
                || (self.role_eligible && self.role_mention)
                || ScopedTextReference::any_plain_text(self.text, self.references, |text| {
                    mentions_any(text, own_names)
                }))
    }

    fn eligible(
        &self,
        account: AccountId,
        since: u64,
        read: Option<RoomScopedReadMarkerPosition>,
    ) -> bool {
        self.author != account
            && !self.blocked_author
            && self.available
            && self.received_at_ms >= since
            && read.is_none_or(|through| self.position > through)
    }
}

/// A DM or thread becomes told only after the OS confirms display. Concurrent
/// page reads can overlap, so compute the delta against the latest confirmation.
pub(crate) struct PendingTell {
    key: String,
    received: u64,
    arrivals: Vec<u64>,
    chat_locked: bool,
}

impl PendingTell {
    fn show(
        &self,
        policy: &Policy,
        notice: &Notice,
        since: u64,
        app_locked: bool,
        display: impl FnOnce(&Notice) -> bool,
    ) -> bool {
        let from = news_from(&self.key, since);
        if self.received < from {
            return false;
        }
        let fresh = self
            .arrivals
            .iter()
            .filter(|&&at| at >= from)
            .count()
            .max(1);
        let previous = TOLD_COUNTS
            .lock_unpoisoned()
            .as_ref()
            .and_then(|counts| counts.get(&self.key))
            .copied()
            .unwrap_or_default();
        let count = previous.saturating_add(u32::try_from(fresh).unwrap_or(u32::MAX));
        let notice = if app_locked {
            locked_notice(policy)
        } else if self.chat_locked {
            chat_locked_notice(policy, notice.target.clone(), count)
        } else {
            summarized(policy, notice.clone(), count)
        };
        if !display(&notice) {
            return false;
        }
        first_tell(&self.key, self.received, since);
        count_told(&self.key, fresh);
        true
    }
}

/// Only the ticket crosses to the plugin. In particular the UI thread cannot
/// save a tap target or build a notification from a stale rendered preview.
pub(crate) enum WarmContent {
    Rendered {
        notice: Notice,
        policy: Arc<Policy>,
        tell: Option<PendingTell>,
    },
    Channel(ChannelBatch),
}

pub(crate) struct WarmPost {
    pub generation: u64,
    pub stay: Arc<BackgroundStay>,
    pub content: WarmContent,
}

impl WarmPost {
    pub(crate) fn chat_locked(&self) -> bool {
        matches!(&self.content, WarmContent::Channel(batch) if batch.chat_locked)
    }

    pub(crate) fn replacement(&self) -> bool {
        matches!(&self.content, WarmContent::Channel(batch) if batch.replacement)
    }

    /// A failed worker point read must drop the reservation. A successful one
    /// is never authority to display: the UI callback reads again.
    pub(crate) fn preflight(
        &self,
        read: impl FnOnce(AndroidNoticeChannel) -> Option<Option<RoomScopedReadMarkerPosition>>,
    ) -> bool {
        match &self.content {
            WarmContent::Rendered { .. } => true,
            WarmContent::Channel(batch) => match read(batch.channel) {
                None => false,
                Some(None) => true,
                Some(Some(read)) => {
                    // Retire older confirmed counts on the worker. The final
                    // read may advance further while the UI command waits.
                    let mut reported = batch.reported.lock_unpoisoned();
                    reported.reconcile(read);
                    if batch.replacement {
                        !reported.operations.is_empty()
                    } else {
                        batch.messages.iter().any(|item| item.position > read)
                    }
                }
            },
        }
    }

    pub(crate) fn display(
        &self,
        queue: &AndroidNoticeQueue,
        state: &crate::state::DesktopState,
        read: impl FnOnce(AndroidNoticeChannel) -> Option<Option<RoomScopedReadMarkerPosition>>,
        display: impl FnOnce(&Notice, Option<String>) -> bool,
    ) -> bool {
        self.display_in(&SESSION, queue, state, read, display)
    }

    fn display_in(
        &self,
        session: &BackgroundNoticeSession,
        queue: &AndroidNoticeQueue,
        state: &crate::state::DesktopState,
        read: impl FnOnce(AndroidNoticeChannel) -> Option<Option<RoomScopedReadMarkerPosition>>,
        display: impl FnOnce(&Notice, Option<String>) -> bool,
    ) -> bool {
        let marker = match &self.content {
            WarmContent::Channel(batch) => {
                let Some(marker) = read(batch.channel) else {
                    return false;
                };
                marker
            }
            WarmContent::Rendered { .. } => None,
        };
        let policy = session.policy.lock_unpoisoned();
        let Some(active) = policy.as_ref() else {
            return false;
        };
        let stay = session.stay.lock_unpoisoned();
        if !stay
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &self.stay))
        {
            return false;
        }
        queue.commit(self.generation, || {
            let app_locked = state.notice_ui_locked();
            match &self.content {
                WarmContent::Rendered {
                    notice,
                    policy,
                    tell,
                } => {
                    if !Arc::ptr_eq(active, policy) {
                        return false;
                    }
                    if let Some(tell) = tell {
                        tell.show(active, notice, self.stay.since, app_locked, |notice| {
                            display(notice, None)
                        })
                    } else if app_locked {
                        display(&locked_notice(active), None)
                    } else {
                        display(notice, None)
                    }
                }
                WarmContent::Channel(batch) => {
                    if active.account_id != batch.account {
                        return false;
                    }
                    batch.display(active, marker, app_locked, |notice, unread, count| {
                        let shown = display(notice, Some(batch.channel.tag()));
                        if shown {
                            queue.remember(self, batch, unread, count, app_locked);
                        }
                        shown
                    })
                }
            }
        })
    }
}

#[cfg(test)]
thread_local! {
    static DELIVERY_COST: std::cell::Cell<Option<DeliveryCost>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
struct DeliveryCost {
    visits: usize,
    live: usize,
    peak: usize,
    bytes: usize,
}

#[cfg(test)]
fn measure_delivery(update: impl FnOnce(&mut DeliveryCost)) {
    DELIVERY_COST.with(|counter| {
        let Some(mut cost) = counter.get() else {
            return;
        };
        update(&mut cost);
        counter.set(Some(cost));
    });
}

#[cfg(test)]
impl Drop for PendingMessage {
    fn drop(&mut self) {
        if !self.text.is_empty() {
            measure_delivery(|cost| cost.live -= 1);
        }
    }
}

pub(crate) fn warm_payload(notice: &Notice, tag: Option<String>) -> serde_json::Value {
    serde_json::json!({
        "title": notice.title, "body": notice.body,
        "navigation": notice.target, "tag": tag,
    })
}

/// Only preview-sized text is retained, and no text at all for a locked batch.
struct PendingMessage {
    position: RoomScopedReadMarkerPosition,
    received_at_ms: u64,
    author: AccountId,
    mention: bool,
    text: String,
}

impl PendingMessage {
    fn new(view: &ChannelNoticeView<'_>, mention: bool, preview: bool) -> Self {
        let text = if preview {
            excerpt(view.text)
        } else {
            String::new()
        };
        #[cfg(test)]
        measure_delivery(|cost| {
            cost.visits += 1;
            if !text.is_empty() {
                cost.live += 1;
                cost.peak = cost.peak.max(cost.live);
            }
        });
        Self {
            position: view.position,
            received_at_ms: view.received_at_ms,
            author: view.author,
            mention,
            text,
        }
    }
}

fn channel_subject<'a>(messages: &[&'a PendingMessage]) -> Option<&'a PendingMessage> {
    messages.iter().copied().find(|m| m.mention).or_else(|| {
        messages
            .iter()
            .copied()
            .max_by_key(|m| (m.received_at_ms, m.position))
    })
}

pub(crate) struct ChannelBatch {
    account: String,
    channel: AndroidNoticeChannel,
    messages: Vec<PendingMessage>,
    replacement: bool,
    reported: Arc<Mutex<ReportedChannel>>,
    chat_locked: bool,
    app_locked: bool,
    hidden: bool,
}

impl Drop for ChannelBatch {
    fn drop(&mut self) {
        if self.replacement {
            return;
        }
        // Includes failed handoff, unknown marker, stale generation, unshown
        // plugin reply, and success (now covered by confirmed operations).
        let mut reported = self.reported.lock_unpoisoned();
        for message in &self.messages {
            reported.pending.remove(&message.position.operation_id);
        }
    }
}

impl ChannelBatch {
    fn refresh<'a>(
        &mut self,
        policy: &Policy,
        account: AccountId,
        since: u64,
        marker: Option<RoomScopedReadMarkerPosition>,
        page: impl Iterator<Item = ChannelNoticeView<'a>>,
    ) -> bool {
        use crate::state::encode_id;
        let Some(level) = channel_level(
            policy,
            &encode_id(self.channel.room.as_bytes()),
            &encode_id(self.channel.channel.as_bytes()),
        ) else {
            return false;
        };
        let preview = policy.show_content && !self.app_locked && !self.chat_locked;
        let mut reported = self.reported.lock_unpoisoned();
        if let Some(marker) = marker {
            reported.reconcile(marker);
        }
        for view in page {
            #[cfg(test)]
            measure_delivery(|cost| cost.visits += 1);
            let id = view.position.operation_id;
            if !reported.operations.contains(&id) {
                continue;
            }
            if !view.eligible(account, since, Some(reported.read_through)) {
                reported.operations.remove(&id);
                continue;
            }
            let mention = view.mentions(&policy.own_names);
            if level_admits(level, mention) {
                self.messages
                    .push(PendingMessage::new(&view, mention, preview));
            } else {
                reported.operations.remove(&id);
            }
        }
        // Only the operations actually seen on this page could be ruled out.
        !reported.operations.is_empty()
    }

    fn display(
        &self,
        policy: &Policy,
        marker: Option<RoomScopedReadMarkerPosition>,
        app_locked: bool,
        display: impl FnOnce(&Notice, &[&PendingMessage], usize) -> bool,
    ) -> bool {
        use crate::state::encode_id;
        let space = encode_id(self.channel.room.as_bytes());
        let channel = encode_id(self.channel.channel.as_bytes());
        let Some(level) = channel_level(policy, &space, &channel) else {
            return false;
        };
        let mut reported = self.reported.lock_unpoisoned();
        if let Some(marker) = marker {
            reported.reconcile(marker);
        }
        #[cfg(test)]
        measure_delivery(|cost| cost.visits += self.messages.len());
        let mut unread = Vec::new();
        for message in &self.messages {
            if message.position <= reported.read_through {
                continue;
            }
            if level_admits(level, message.mention) {
                unread.push(message);
            } else if self.replacement {
                // The level may have changed while waiting for Android. This
                // post was resolved, so it cannot contribute to the fallback.
                reported.operations.remove(&message.position.operation_id);
            }
        }
        // A refresh covers confirmed operations and never records them twice.
        let total = reported.operations.len() + if self.replacement { 0 } else { unread.len() };
        if total == 0 || (!self.replacement && unread.is_empty()) {
            return false;
        }
        let count = u32::try_from(total).unwrap_or(u32::MAX);
        let notice = if self.app_locked || app_locked {
            locked_notice(policy)
        } else if !self.chat_locked
            && let Some(subject) = channel_subject(&unread)
        {
            let message = ChannelMessage {
                sender: policy
                    .contacts
                    .get(&encode_id(subject.author.as_bytes()))
                    .map(String::as_str),
                text: &subject.text,
                mention: subject.mention,
            };
            summarized(
                policy,
                channel_notice(policy, &space, &channel, &message, false),
                count,
            )
        } else {
            let target = (!self.hidden).then(|| {
                serde_json::json!({ "kind": "channel", "spaceId": space, "channelId": channel })
                    .to_string()
            });
            chat_locked_notice(policy, target, count)
        };
        if !display(&notice, &unread, total) {
            return false;
        }
        if !self.replacement {
            for message in unread {
                reported.record(message.position);
            }
        }
        true
    }
}

/// Whether the app is locked; a failed read counts as locked.
fn locked(state: &crate::state::DesktopState) -> bool {
    state
        .app_lock_status()
        .map_or(true, |status| status.locked())
}

async fn channel_message(
    session: &BackgroundNoticeSession,
    state: &crate::state::DesktopState,
    account_id: AccountId,
    channel: AndroidNoticeChannel,
    stay: &Arc<BackgroundStay>,
    post: impl FnOnce(ChannelBatch) + Send,
) {
    use crate::state::encode_id;
    let account = encode_id(account_id.as_bytes());
    let space = encode_id(channel.room.as_bytes());
    let channel_id = encode_id(channel.channel.as_bytes());
    let current_policy = || {
        session
            .policy
            .lock_unpoisoned()
            .clone()
            .filter(|policy| policy.account_id == account)
            .and_then(|policy| {
                channel_level(&policy, &space, &channel_id).map(|level| (policy, level))
            })
    };
    if current_policy().is_none() {
        return;
    }
    let _ = state
        .with_background_channel_page(
            account_id,
            channel.room,
            channel.channel,
            PAGE_MESSAGES,
            |page, read_marker| {
                #[cfg(test)]
                run_notice_test_pause(&session.before_dispatch);
                let Some((active, level)) = current_policy() else {
                    return Ok(());
                };
                let target = ChatLockTarget::room(channel.room);
                let was_chat_locked = state.chat_lock_is_locked(target);
                let was_app_locked = locked(state);
                let was_hidden = was_chat_locked && state.chat_lock_entry_hidden();
                #[cfg(test)]
                run_notice_test_pause(&session.after_lock_sample);
                let chat_locked = was_chat_locked || state.chat_lock_is_locked(target);
                let app_locked = was_app_locked || locked(state);
                let hidden = was_hidden || (chat_locked && state.chat_lock_entry_hidden());
                let preview = active.show_content && !app_locked && !chat_locked;
                let marker = read_marker()?;
                let reported = stay
                    .channels
                    .lock_unpoisoned()
                    .entry((account_id, channel))
                    .or_default()
                    .clone();
                let mut tracked = reported.lock_unpoisoned();
                if let Some(marker) = marker {
                    tracked.reconcile(marker);
                }
                #[cfg(test)]
                run_notice_test_pause(&session.after_reconcile);

                let mut messages = Vec::new();
                for message in &page.messages {
                    let view = ChannelNoticeView::from_message(message, account_id);
                    #[cfg(test)]
                    let view = ChannelNoticeView {
                        received_at_ms: session.receipt_at.unwrap_or(view.received_at_ms),
                        ..view
                    };
                    if !view.eligible(account_id, stay.since, Some(tracked.read_through))
                        || tracked.operations.contains(&view.position.operation_id)
                        || tracked.pending.contains(&view.position.operation_id)
                    {
                        continue;
                    }
                    let mention = view.mentions(&active.own_names);
                    if level_admits(level, mention) {
                        messages.push(PendingMessage::new(&view, mention, preview));
                    }
                }
                if messages.is_empty() {
                    return Ok(());
                }
                #[cfg(test)]
                run_notice_test_pause(&session.before_handoff);
                tracked
                    .pending
                    .extend(messages.iter().map(|m| m.position.operation_id));
                drop(tracked);
                post(ChannelBatch {
                    account: account.clone(),
                    replacement: false,
                    channel,
                    messages,
                    reported,
                    chat_locked,
                    app_locked,
                    hidden,
                });
                Ok(())
            },
        )
        .await;
}

#[cfg(test)]
fn run_notice_test_pause(slot: &Mutex<Option<Box<dyn FnOnce() + Send>>>) {
    let pause = slot.lock_unpoisoned().take();
    if let Some(pause) = pause {
        pause();
    }
}

// -- The watcher (Android) --

#[cfg(target_os = "android")]
pub(crate) use watcher::spawn;

#[cfg(target_os = "android")]
mod watcher {
    use hub_app::{DmCallDirection, DmCallPhase, StateInvalidationScope};
    use tokio::sync::broadcast::error::RecvError;

    use super::{
        AndroidNoticeChannel, ChannelMessage, SESSION, call_notice, channel_level, channel_message,
        chat_locked_notice, direct_message_open, direct_notice, direct_open, direct_target, locked,
        news_from, policy, shown_caller, thread_level_admits, thread_notice,
    };
    use crate::{
        android_background,
        state::{DesktopState, encode_id},
    };

    /// Follows the events of the module doc for as long as the state lives.
    pub(crate) fn spawn(runtime: &std::sync::Arc<crate::account_host::AccountRuntime>) {
        let state = std::sync::Arc::clone(runtime.state());
        android_background::start_notice_session(&state);
        let mut invalidations = state.subscribe_state_invalidations();
        let mut calls = state.subscribe_dm_call();
        let mut turned_away = state.app().dm_calls().subscribe_turned_away();
        // The Lock setting the lock-screen call screen reads; Rust holds the truth.
        android_background::mirror_calls_require_unlock(state.lock_calls_require_unlock());
        runtime.spawn("background-notify", async move {
            let mut ringing: Option<String> = None;
            let mut current: Option<String> = None;
            loop {
                tokio::select! {
                    changed = turned_away.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        if matches!(
                            *turned_away.borrow_and_update(),
                            hub_app::RingTurnedAway::AnsweredElsewhere
                                | hub_app::RingTurnedAway::Cancelled
                        ) {
                            crate::android_push::clear_cold_call();
                        }
                    }
                    received = invalidations.recv() => match received {
                        Ok(invalidation) => {
                            let Some(stay) = super::background_stay() else { continue };
                            for &scope in invalidation.scopes.as_slice() {
                                run_scope(&state, &stay, (invalidation.account_id, scope), false).await;
                            }
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => return,
                    },
                    _ = super::RETRY_WAKE.notified() => {
                        let Some(stay) = super::background_stay() else { continue };
                        for work in stay.take_ready() {
                            match work {
                                super::PendingRetry::Changed(scope) => run_scope(&state, &stay, scope, true).await,
                                super::PendingRetry::Read(account, channel) => android_background::retry_read(account, channel, &stay),
                            }
                        }
                    }
                    changed = calls.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        let view = *calls.borrow_and_update();
                        let now = view.map(|view| encode_id(view.call_id.as_bytes()));
                        if now != current {
                            if let Some(ended) = current.take() {
                                android_background::call_ended(ended);
                            }
                            current = now;
                        }
                        let ring = view.filter(|view| {
                            view.direction == DmCallDirection::Incoming
                                && view.phase == DmCallPhase::Ringing
                        });
                        let call = ring.map(|view| encode_id(view.call_id.as_bytes()));
                        if call == ringing {
                            continue;
                        }
                        if let Some(ended) = ringing.take() {
                            android_background::cancel_ring(ended);
                        }
                        if let (Some(view), Some(call)) = (ring, call) {
                            let peer = encode_id(view.peer_account_id.as_bytes());
                            if ring_call(&state, &peer, &call, view.video) {
                                ringing = Some(call);
                            }
                        }
                    }
                }
            }
        });
    }

    async fn run_scope(
        state: &DesktopState,
        stay: &std::sync::Arc<super::BackgroundStay>,
        work: super::NoticeScope,
        retry: bool,
    ) {
        let (account_id, scope) = work;
        if !matches!(
            scope,
            StateInvalidationScope::Conversation { .. }
                | StateInvalidationScope::SpaceChannel { .. }
                | StateInvalidationScope::SpaceThreadActivity { .. }
        ) {
            return;
        }
        let Some(generation) = android_background::generation_for_work(state, stay, work, retry)
        else {
            return;
        };
        let account = encode_id(account_id.as_bytes());
        match scope {
            StateInvalidationScope::Conversation { peer_account_id } => {
                let peer = encode_id(peer_account_id.as_bytes());
                direct(state, &account, &peer, generation).await;
            }
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            } => {
                let key = AndroidNoticeChannel {
                    room: room_id,
                    channel: channel_id,
                };
                channel_message(&SESSION, state, account_id, key, stay, |batch| {
                    android_background::notify(
                        &account,
                        generation,
                        super::WarmContent::Channel(batch),
                    )
                })
                .await;
            }
            StateInvalidationScope::SpaceThreadActivity {
                room_id,
                channel_id,
                thread,
                mention,
            } => {
                let space = encode_id(room_id.as_bytes());
                let channel = encode_id(channel_id.as_bytes());
                let thread = encode_id(thread.as_bytes());
                thread_message(
                    state, &account, &space, &channel, &thread, mention, generation,
                )
                .await;
            }
            _ => {}
        }
    }

    async fn direct(
        state: &DesktopState,
        account: &str,
        peer: &str,
        generation: android_background::NoticeGeneration,
    ) {
        let since = generation.stay.since;
        // Never a text or an id in the log (m12).
        let Some(policy) = policy().filter(|policy| policy.account_id == account) else {
            tracing::info!("background notice: suppressed, no notification policy from the app");
            return;
        };
        if !direct_open(&policy, peer) {
            tracing::info!("background notice: suppressed by notification settings");
            return;
        }
        let Ok(page) = state.conversation_page(peer.to_owned(), None).await else {
            return;
        };
        let Some((admitted, text)) = page.newest_unread_incoming() else {
            return;
        };
        if !direct_message_open(&policy, peer, text) {
            tracing::info!("background notice: suppressed by notification settings");
            return;
        }
        let key = format!("dm:{peer}");
        let from = news_from(&key, since);
        if admitted < from {
            return;
        }
        let arrivals = page.unread_admission_times(from);
        let app_locked = locked(state);
        let chat_locked = crate::state::parse_chat_key(&format!("dm:{peer}"))
            .is_some_and(|target| state.chat_lock_is_locked(target));
        let notice = if chat_locked {
            chat_locked_notice(
                &policy,
                (!app_locked && !state.chat_lock_entry_hidden()).then(|| direct_target(peer)),
                1,
            )
        } else {
            direct_notice(&policy, peer, text, app_locked)
        };
        android_background::notify(
            account,
            generation,
            super::WarmContent::Rendered {
                notice,
                policy,
                tell: Some(super::PendingTell {
                    key,
                    received: admitted,
                    arrivals,
                    chat_locked,
                }),
            },
        );
    }

    /// docs/design/threads.md: a new message of a followed thread, or one
    /// mentioning the reader, while in the background: the channel's level,
    /// mutes and locks decide, its text is the thread's last message, told
    /// once.
    async fn thread_message(
        state: &DesktopState,
        account: &str,
        space: &str,
        channel: &str,
        thread: &str,
        mention: bool,
        generation: android_background::NoticeGeneration,
    ) {
        let since = generation.stay.since;
        let Some(policy) = policy().filter(|policy| policy.account_id == account) else {
            return;
        };
        let Some(level) = channel_level(&policy, space, channel) else {
            return;
        };
        if !thread_level_admits(level, mention) {
            return;
        }
        let chat_locked = crate::state::parse_chat_key(&format!("group:{space}"))
            .is_some_and(|target| state.chat_lock_is_locked(target));
        let Ok(Some(summary)) = state
            .scoped_thread_summary(space.to_owned(), channel.to_owned(), thread.to_owned())
            .await
        else {
            return;
        };
        let Some((author, preview, created_at_ms)) = summary.notice_parts() else {
            return;
        };
        let key = format!("{space}/{thread}");
        if author == account || created_at_ms < news_from(&key, since) {
            return;
        }
        let app_locked = locked(state);
        let notice = if chat_locked {
            let target = (!app_locked && !state.chat_lock_entry_hidden()).then(|| {
                serde_json::json!({
                    "kind": "channel",
                    "spaceId": space,
                    "channelId": channel,
                    "thread": thread,
                })
                .to_string()
            });
            chat_locked_notice(&policy, target, 1)
        } else {
            let message = ChannelMessage {
                sender: policy.contacts.get(author).map(String::as_str),
                text: preview.unwrap_or_default(),
                mention,
            };
            thread_notice(&policy, space, channel, thread, &message, app_locked)
        };
        android_background::notify(
            account,
            generation,
            super::WarmContent::Rendered {
                notice,
                policy,
                tell: Some(super::PendingTell {
                    key,
                    received: created_at_ms,
                    arrivals: vec![created_at_ms],
                    chat_locked,
                }),
            },
        );
    }

    /// Rings for an incoming DM call while in the background; whether it rang.
    fn ring_call(state: &DesktopState, peer: &str, call: &str, video: bool) -> bool {
        if super::background_stay().is_none() {
            return false;
        }
        let Some(policy) = policy() else {
            return false;
        };
        if !direct_open(&policy, peer) {
            return false;
        }
        let locked = locked(state);
        let notice = call_notice(&policy, peer, locked, video);
        // The same rule as the title: a name only while content shows and the app is unlocked.
        let caller = shown_caller(Some(&*policy), peer, locked).map(String::as_str);
        android_background::ring(
            &policy.account_id,
            call,
            &notice,
            caller,
            video,
            &policy.copy.call_video_title_hidden,
        );
        true
    }
}

#[cfg(test)]
#[path = "background_notify_tests.rs"]
mod tests;

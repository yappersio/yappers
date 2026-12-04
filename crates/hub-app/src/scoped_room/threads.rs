//! Threads and forum posts (docs/design/threads.md).
//!
//! A thread's messages are channel messages whose payload names the thread
//! (`ChannelMessagePayloadExt::thread`); its settings are the channel's
//! `THREAD_CREATED`/`THREAD_UPDATED` governance records
//! ([`hub_room::GovernanceState::threads`]); a forum's tags its
//! `FORUM_TAGS_SET`. This module starts, changes and lists threads, pages a
//! thread's messages from the decrypt worker's thread rows (`super::derived`),
//! and keeps this device's own read position, follow choice and personal
//! hide (`hub_store::ThreadLocalState`).
//!
//! Every thread a list shows costs a fixed handful of reads: its count row,
//! its last thread row and at most [`MAX_SCOPED_THREAD_UNREAD`] rows after the
//! read position, however long the thread is.

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        ForumTag, RoomChannelType, RoomForumTagsSetAction, RoomScopedControlAction,
        RoomThreadCreatedAction, RoomThreadUpdatedAction, ThreadAutoArchive, ThreadTitle,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{GovernanceState, ScopedRejectReason, ScopedSpaceThread};
use hub_store::{
    RoomScopedIndexTable as Table, ThreadFollow, ThreadLocalState, thread_counts_key,
    thread_messages_key, thread_of_key,
};

use super::{
    ScopedMessageContent, ScopedMessageCursor, ScopedMessagePage, ScopedProjectionError,
    ScopedRoomError, ScopedRoomUseCases, ScopedSendPace, authoring, channel_settings, derived,
    governance, index, index::PermissionTarget, member_moderation,
    projection::MAX_SCOPED_MESSAGE_PAGE_MESSAGES,
};
use crate::StateInvalidationScope;

/// The most unread messages a thread counts; a badge shows more as "99+".
pub const MAX_SCOPED_THREAD_UNREAD: u32 = 100;

/// How many threads of a list get their last message's preview opened: the
/// rest show their counts and times only.
const PREVIEWED_THREADS: usize = 50;

/// The most threads a sidebar row lists under one channel; the rest are the
/// "N more threads" link.
pub const MAX_SIDEBAR_THREADS: usize = 5;

/// How recent a thread's activity must be for the sidebar to list a thread
/// the reader does not follow.
const SIDEBAR_RECENT_MS: u64 = 24 * 60 * 60 * 1_000;

/// The longest preview line a summary carries, in characters.
const PREVIEW_CHARS: usize = 120;

/// A thread's last message as its summary shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedThreadLastMessage {
    pub create_operation_id: RoomOperationId,
    pub author_account_id: AccountId,
    pub created_at_ms: u64,
    /// The first line of its text, `None` when it shows no text here.
    pub preview: Option<String>,
}

/// One thread as a list, a sidebar row or the summary under its anchor shows
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedThreadSummary {
    /// The `THREAD_CREATED` that names the settings.
    pub thread_id: RoomOperationId,
    /// The thread id its messages name: the anchor message, or the thread's
    /// own first message.
    pub anchor: RoomOperationId,
    pub channel_id: RoomChannelId,
    pub creator: AccountId,
    pub created_at_ms: u64,
    pub title: String,
    /// Archived explicitly, or after its auto-archive inactivity.
    pub archived: bool,
    pub locked: bool,
    /// Hidden by a moderator: only a member who holds `manage_threads` sees
    /// such a thread at all, dimmed.
    pub hidden: bool,
    /// Hidden by this account, on this device only.
    pub hidden_for_me: bool,
    pub following: bool,
    pub auto_archive: ThreadAutoArchive,
    pub tags: Vec<u16>,
    /// The thread started as its own first message (a standalone thread or a
    /// forum post) rather than on a channel message.
    pub standalone: bool,
    /// Replies: the thread's messages, its own first message aside.
    pub reply_count: u32,
    pub last_activity_ms: u64,
    pub last_message: Option<ScopedThreadLastMessage>,
    /// Unread messages of a followed thread, at most
    /// [`MAX_SCOPED_THREAD_UNREAD`]; 0 for a thread the reader does not
    /// follow.
    pub unread: u32,
    /// The signed time of the newest thread message this device read, if
    /// any: what a thread mention's inbox item clears against.
    pub read_at_ms: Option<u64>,
    /// Whether the reader may rename, archive, lock or hide it.
    pub can_manage: bool,
}

/// A thread a standalone start or a forum post created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedThreadStarted {
    pub thread_id: RoomOperationId,
    pub anchor: RoomOperationId,
}

/// What [`ScopedRoomUseCases::update_thread`] changes; `None` keeps a field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedThreadUpdate {
    pub title: Option<String>,
    pub archived: Option<bool>,
    pub locked: Option<bool>,
    pub hidden: Option<bool>,
    pub auto_archive: Option<ThreadAutoArchive>,
    pub tags: Option<Vec<u16>>,
}

/// One tag of a forum channel as the UI edits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedForumTag {
    pub id: u16,
    pub name: String,
    pub emoji: Option<String>,
}

/// A forum channel's tag list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedForumTags {
    pub tags: Vec<ScopedForumTag>,
    pub require_tag: bool,
}

/// A channel's threads under one sidebar row: those it lists and how many
/// more active ones the Threads list holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSidebarThreads {
    pub channel_id: RoomChannelId,
    pub threads: Vec<ScopedThreadSummary>,
    pub more: u32,
}

/// Whether a channel of `channel_type` holds threads.
pub(crate) fn holds_threads(channel_type: RoomChannelType) -> bool {
    channel_type == RoomChannelType::TEXT || channel_type == RoomChannelType::FORUM
}

fn title(text: &str) -> Result<ThreadTitle, ScopedRoomError> {
    Ok(ThreadTitle::new(text.trim().to_owned())?)
}

fn tags(
    ids: &[u16],
) -> Result<BoundedVec<u16, { hub_core::limits::THREAD_TAGS }>, ScopedRoomError> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    Ok(BoundedVec::new(ids)?)
}

/// The first line of `content`'s text, bounded.
fn preview_of(content: &ScopedMessageContent) -> Option<String> {
    let ScopedMessageContent::Available {
        text: Some(text), ..
    } = content
    else {
        return None;
    };
    let line = text.lines().find(|line| !line.trim().is_empty())?.trim();
    Some(line.chars().take(PREVIEW_CHARS).collect())
}

impl ScopedRoomUseCases {
    /// The local account's own state of the thread `anchor` names in
    /// `room_id`, defaults when none is kept.
    fn thread_local(&self, room_id: RoomId, anchor: RoomOperationId) -> ThreadLocalState {
        match self.local_account_id() {
            Ok(account) => self
                .app
                .store()
                .thread_local_state()
                .get(account, room_id, anchor),
            Err(_) => ThreadLocalState::default(),
        }
    }

    /// `thread` as `local_account_id` sees it at `now_ms` (see the module
    /// doc for its cost); its last message's text is opened when
    /// `device` is given.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn thread_summary(
        &self,
        device: Option<&DeviceKeyBundle>,
        room_id: RoomId,
        state: &GovernanceState,
        local_account_id: AccountId,
        topic: RoomScopeId,
        thread: &ScopedSpaceThread,
        now_ms: u64,
    ) -> Result<ScopedThreadSummary, ScopedRoomError> {
        let store = self.app.store();
        let anchor = thread.anchor;
        let (count, mentioned) = match store
            .room_scoped_index_get(Table::ThreadCounts, &thread_counts_key(topic, anchor))?
        {
            Some(raw) => derived::thread_count_value(&raw)?,
            None => (0, false),
        };
        let standalone = store
            .room_scoped_index_get(Table::ThreadOf, &thread_of_key(anchor))?
            .is_some_and(|raw| raw.get(32..64) == Some(anchor.as_bytes().as_slice()));
        let floor = thread_messages_key(topic, anchor, 0, RoomOperationId::from_bytes([0; 32]));
        let ceiling = thread_messages_key(
            topic,
            anchor,
            u64::MAX,
            RoomOperationId::from_bytes([u8::MAX; 32]),
        );
        let last = store
            .room_scoped_index_range_reverse(Table::ThreadMessages, &floor, &ceiling, 1)?
            .into_iter()
            .next()
            .and_then(|(key, _)| thread_position(&key));
        let local = self.thread_local(room_id, anchor);
        let following = match local.follow {
            ThreadFollow::Joined => true,
            ThreadFollow::Left => false,
            ThreadFollow::Unset => thread.creator == local_account_id || mentioned,
        };
        let unread = if following {
            let from = match local.read {
                Some((at, operation)) => {
                    let mut key = thread_messages_key(topic, anchor, at, operation).to_vec();
                    key.push(0);
                    key
                }
                None => floor.to_vec(),
            };
            let rows = store.room_scoped_index_range(
                Table::ThreadMessages,
                &from,
                &ceiling,
                MAX_SCOPED_THREAD_UNREAD as usize,
            )?;
            u32::try_from(rows.len()).unwrap_or(MAX_SCOPED_THREAD_UNREAD)
        } else {
            0
        };
        let mut last_message = None;
        if let Some((created_at_ms, create_operation_id)) = last {
            let mut author = None;
            let mut preview = None;
            if let Some(message) =
                self.resolve_message(room_id, thread.channel_id, create_operation_id)?
            {
                author = Some(message.create.unsigned.id_body.author_account_id);
                if let Some(device) = device
                    && let Ok(view) = self.open_scoped_message_view(
                        device,
                        room_id,
                        thread.channel_id,
                        &message,
                        None,
                    )
                {
                    preview = preview_of(&view.content);
                }
            }
            if let Some(author_account_id) = author {
                last_message = Some(ScopedThreadLastMessage {
                    create_operation_id,
                    author_account_id,
                    created_at_ms,
                    preview,
                });
            }
        }
        let last_activity_ms = last
            .map_or(thread.created_at_ms, |(at, _)| at)
            .max(thread.created_at_ms);
        let inactive = thread
            .auto_archive
            .after_ms()
            .is_some_and(|after| now_ms.saturating_sub(last_activity_ms) >= after);
        let can_manage = state
            .channel_permissions(local_account_id, thread.channel_id)
            .is_some_and(|mask| mask.contains(RoomPermissions::MANAGE_THREADS));
        Ok(ScopedThreadSummary {
            thread_id: thread.thread_id,
            anchor,
            channel_id: thread.channel_id,
            creator: thread.creator,
            created_at_ms: thread.created_at_ms,
            // External findings 5, B14: the title is masked as message text is.
            title: self.masked(state, thread.title.as_str()),
            archived: thread.archived || inactive,
            locked: thread.locked,
            hidden: thread.hidden,
            hidden_for_me: local.hidden,
            following,
            auto_archive: thread.auto_archive,
            tags: thread.tags.clone(),
            standalone,
            reply_count: count.saturating_sub(u32::from(standalone)),
            last_activity_ms,
            last_message,
            unread,
            read_at_ms: local.read.map(|(at, _)| at),
            can_manage,
        })
    }

    /// Every thread of `channel_id` the local account may see, latest
    /// activity first: a thread a moderator hid shows only to a member who
    /// holds `manage_threads`. Archived ones are included (the list's
    /// Archived tab); the first [`PREVIEWED_THREADS`] carry their last
    /// message's preview. Refused like [`Self::messages`].
    pub fn channel_threads(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<Vec<ScopedThreadSummary>, ScopedProjectionError> {
        let (local_account_id, state, _history) = self.message_reading(room_id, channel_id)?;
        let topic = index::channel_topic(room_id, channel_id)?;
        let mut summaries = Vec::new();
        for thread in self.visible_threads(&state, local_account_id, channel_id) {
            summaries.push(self.thread_summary(
                None,
                room_id,
                &state,
                local_account_id,
                topic,
                thread,
                now_ms,
            )?);
        }
        summaries.sort_by_key(|summary| {
            std::cmp::Reverse((summary.last_activity_ms, summary.thread_id))
        });
        for summary in summaries.iter_mut().take(PREVIEWED_THREADS) {
            if let Some(thread) = state.thread(channel_id, summary.thread_id) {
                *summary = self.thread_summary(
                    Some(device),
                    room_id,
                    &state,
                    local_account_id,
                    topic,
                    thread,
                    now_ms,
                )?;
            }
        }
        Ok(summaries)
    }

    /// The one thread whose messages name `anchor` in `channel_id`, with its
    /// last message's preview: what a thread notification reads, in O(1).
    /// `Ok(None)` when no thread stands on it here, or the local account may
    /// not see it (hidden by a moderator and it does not manage threads).
    /// Refused like [`Self::messages`].
    pub fn thread_summary_of(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        anchor: RoomOperationId,
        now_ms: u64,
    ) -> Result<Option<ScopedThreadSummary>, ScopedProjectionError> {
        let (local_account_id, state, _history) = self.message_reading(room_id, channel_id)?;
        let Some(thread) = state.thread_of_anchor(channel_id, anchor) else {
            return Ok(None);
        };
        let topic = index::channel_topic(room_id, channel_id)?;
        let summary = self.thread_summary(
            Some(device),
            room_id,
            &state,
            local_account_id,
            topic,
            thread,
            now_ms,
        )?;
        Ok((!summary.hidden || summary.can_manage).then_some(summary))
    }

    /// The threads of `channel_id` the local account may list: each anchor's
    /// first thread, a moderator-hidden one only for a `manage_threads`
    /// holder.
    fn visible_threads<'s>(
        &self,
        state: &'s GovernanceState,
        local_account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Vec<&'s ScopedSpaceThread> {
        let manages = state
            .channel_permissions(local_account_id, channel_id)
            .is_some_and(|mask| mask.contains(RoomPermissions::MANAGE_THREADS));
        let mut first: BTreeMap<RoomOperationId, &ScopedSpaceThread> = BTreeMap::new();
        for thread in state.threads(channel_id) {
            first
                .entry(thread.anchor)
                .and_modify(|held| {
                    if (thread.created_at_ms, thread.thread_id)
                        < (held.created_at_ms, held.thread_id)
                    {
                        *held = thread;
                    }
                })
                .or_insert(thread);
        }
        first
            .into_values()
            .filter(|thread| manages || !thread.hidden)
            .collect()
    }

    /// The sidebar's thread rows of every text and forum channel of `room_id`
    /// the local account reads: under each channel, its active threads the
    /// reader follows or that saw activity in the last day, latest first, at
    /// most [`MAX_SIDEBAR_THREADS`], and how many more active ones there are.
    /// A thread hidden by a moderator or by the reader never shows here.
    pub fn sidebar_threads(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<ScopedSidebarThreads>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        index::ensure_index_ready(&self.app, room_id)?;
        let mut rows = Vec::new();
        for channel_id in super::projection::known_channel_ids(&self.app, room_id)? {
            if state.threads(channel_id).next().is_none()
                || state
                    .channel_lane_basis(channel_id, local_account_id)
                    .is_none()
                || channel_settings::require_live_channel(&state, channel_id).is_err()
            {
                continue;
            }
            let topic = index::channel_topic(room_id, channel_id)?;
            let mut active = Vec::new();
            for thread in self.visible_threads(&state, local_account_id, channel_id) {
                let summary = self.thread_summary(
                    None,
                    room_id,
                    &state,
                    local_account_id,
                    topic,
                    thread,
                    now_ms,
                )?;
                if !summary.archived && !summary.hidden && !summary.hidden_for_me {
                    active.push(summary);
                }
            }
            active.sort_by_key(|summary| {
                std::cmp::Reverse((summary.last_activity_ms, summary.thread_id))
            });
            let total = active.len();
            let threads: Vec<ScopedThreadSummary> = active
                .into_iter()
                .filter(|summary| {
                    summary.following
                        || now_ms.saturating_sub(summary.last_activity_ms) < SIDEBAR_RECENT_MS
                })
                .take(MAX_SIDEBAR_THREADS)
                .collect();
            let more = u32::try_from(total - threads.len()).unwrap_or(u32::MAX);
            if !threads.is_empty() || more > 0 {
                rows.push(ScopedSidebarThreads {
                    channel_id,
                    threads,
                    more,
                });
            }
        }
        Ok(rows)
    }

    /// One newest-first page of the thread `anchor` names in `channel_id`:
    /// at most `limit` messages strictly before `before`, from the thread's
    /// rows. A standalone thread's own first message is its oldest; an
    /// anchored thread's anchor is not part of it (read it with
    /// [`Self::scoped_message_view`]). Refused like [`Self::messages`].
    pub fn thread_messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        anchor: RoomOperationId,
        before: Option<ScopedMessageCursor>,
        limit: usize,
    ) -> Result<ScopedMessagePage, ScopedProjectionError> {
        let (local_account_id, state, history) = self.message_reading(room_id, channel_id)?;
        let limit = limit.clamp(1, MAX_SCOPED_MESSAGE_PAGE_MESSAGES);
        self.run_decrypt_chunk(device, room_id)?;
        let topic = index::channel_topic(room_id, channel_id)?;
        let floor = thread_messages_key(topic, anchor, 0, RoomOperationId::from_bytes([0; 32]));
        let ceiling = match before {
            Some(cursor) => {
                thread_messages_key(topic, anchor, cursor.created_at_ms(), cursor.operation_id())
                    .to_vec()
            }
            None => {
                let mut key = thread_messages_key(
                    topic,
                    anchor,
                    u64::MAX,
                    RoomOperationId::from_bytes([u8::MAX; 32]),
                )
                .to_vec();
                key.push(0);
                key
            }
        };
        let rows = self
            .app
            .store()
            .room_scoped_index_range_reverse(Table::ThreadMessages, &floor, &ceiling, limit + 2)
            .map_err(ScopedRoomError::from)?;
        let mut positions: Vec<(u64, RoomOperationId)> = rows
            .iter()
            .filter_map(|(key, _)| thread_position(key))
            .filter(|position| {
                before.is_none_or(|cursor| {
                    *position != (cursor.created_at_ms(), cursor.operation_id())
                })
            })
            .filter(|(at, _)| history.shows(*at))
            .collect();
        let has_more = positions.len() > limit;
        positions.truncate(limit);
        let next_cursor = has_more
            .then(|| {
                positions
                    .last()
                    .map(|(at, id)| ScopedMessageCursor::new(*at, *id))
            })
            .flatten();
        positions.reverse();
        let messages = self.open_page_messages(
            device,
            room_id,
            channel_id,
            local_account_id,
            &state,
            &positions,
        )?;
        Ok(ScopedMessagePage {
            room_id,
            channel_id,
            messages,
            next_cursor,
            after_cursor: None,
        })
    }

    /// The local account's write checks for a message into the thread
    /// `anchor` names, before anything is signed: the thread exists, the
    /// account holds `send_in_threads` there, and the thread is neither
    /// archived nor locked nor hidden, unless the account holds
    /// `manage_threads`. A thread archived only by inactivity takes the
    /// message: it is active again.
    pub(super) fn require_thread_writable(
        &self,
        state: &GovernanceState,
        account_id: AccountId,
        channel_id: RoomChannelId,
        anchor: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let Some(thread) = state.thread_of_anchor(channel_id, anchor) else {
            return Err(ScopedRoomError::ThreadNotFound);
        };
        let mask = state
            .channel_permissions(account_id, channel_id)
            .unwrap_or(RoomPermissions::NONE);
        if !mask.contains(RoomPermissions::SEND_IN_THREADS) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ThreadPermissionDenied,
            ));
        }
        if (thread.archived || thread.locked || thread.hidden)
            && !mask.contains(RoomPermissions::MANAGE_THREADS)
        {
            return Err(ScopedRoomError::ThreadClosed);
        }
        Ok(())
    }

    /// After the local account sent a message into the thread `anchor`
    /// names: it follows the thread unless it left it, and has read it to
    /// the message it sent.
    pub(super) fn note_thread_sent(
        &self,
        room_id: RoomId,
        anchor: RoomOperationId,
        created_at_ms: u64,
        operation_id: RoomOperationId,
    ) {
        let Ok(account) = self.local_account_id() else {
            return;
        };
        if let Err(error) =
            self.app
                .store()
                .thread_local_state()
                .update(account, room_id, anchor, |local| {
                    if local.follow == ThreadFollow::Unset {
                        local.follow = ThreadFollow::Joined;
                    }
                    if local
                        .read
                        .is_none_or(|read| read < (created_at_ms, operation_id))
                    {
                        local.read = Some((created_at_ms, operation_id));
                    }
                })
        {
            tracing::debug!(?error, "thread: the local state did not save");
        }
    }

    /// Sends `text` with `refs` into the thread `thread` names, answering
    /// `reply_to` when given: [`Self::send_text`] with every thread check of
    /// [`Self::require_thread_writable`].
    #[allow(clippy::too_many_arguments)]
    pub fn send_thread_text(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[hub_core::channel_message_payload::TextRef],
        reply_to: Option<RoomOperationId>,
        thread: RoomOperationId,
        now_ms: u64,
        link_preview: Option<&hub_core::link_preview::LinkPreview>,
    ) -> Result<super::ScopedMessageSent, ScopedRoomError> {
        self.author_text_previewed(
            device,
            room_id,
            channel_id,
            text,
            refs,
            reply_to,
            None,
            now_ms,
            None,
            Some(thread),
            link_preview,
        )
    }

    /// Starts a thread on the message `anchor` creates in `channel_id`
    /// (`THREAD_CREATED`, docs/design/threads.md), titled `title`. Needs
    /// `create_threads`; the anchor must be a message of the channel that is
    /// not itself in a thread. When a thread already stands on the anchor,
    /// answers its id and signs nothing. Returns the thread's
    /// `THREAD_CREATED` id.
    pub fn create_thread(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        anchor: RoomOperationId,
        title_text: &str,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let title = title(title_text)?;
        let state = governance::state(&self.app, room_id)?;
        if let Some(thread) = state.thread_of_anchor(channel_id, anchor) {
            return Ok(thread.thread_id);
        }
        index::ensure_index_ready(&self.app, room_id)?;
        if self.resolve_message(room_id, channel_id, anchor)?.is_none() {
            return Err(ScopedRoomError::ThreadNotFound);
        }
        if self
            .app
            .store()
            .room_scoped_index_get(Table::ThreadOf, &thread_of_key(anchor))?
            .is_some()
        {
            return Err(ScopedRoomError::ThreadNotFound);
        }
        let action = RoomThreadCreatedAction {
            version: WireVersion::new(),
            anchor,
            title,
            auto_archive: ThreadAutoArchive::DAY,
            tags: tags(&[])?,
            ext: Default::default(),
        };
        self.author_thread_record(
            device,
            room_id,
            channel_id,
            RoomScopedControlAction::thread_created(&action)?,
            RoomPermissions::CREATE_THREADS,
            now_ms,
        )
    }

    /// Starts a thread with no anchor message -- from the channel's Threads
    /// list, or a forum post -- whose first message is `text` with `refs`
    /// (the thread's own id), titled `title` and tagged `tag_ids` (a forum
    /// post's; a forum that requires a tag refuses none). The message and
    /// the `THREAD_CREATED` naming it are signed one after the other.
    #[allow(clippy::too_many_arguments)]
    pub fn start_thread(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        title_text: &str,
        text: &str,
        refs: &[hub_core::channel_message_payload::TextRef],
        tag_ids: &[u16],
        now_ms: u64,
    ) -> Result<ScopedThreadStarted, ScopedRoomError> {
        let title = title(title_text)?;
        let tag_ids = tags(tag_ids)?;
        let state = governance::state(&self.app, room_id)?;
        let account_id = self.local_account_id()?;
        if !state
            .channel_permissions(account_id, channel_id)
            .is_some_and(|mask| mask.contains(RoomPermissions::CREATE_THREADS))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ThreadPermissionDenied,
            ));
        }
        if state.channel_type(channel_id) == Some(RoomChannelType::FORUM) {
            let forum = state.forum_tags(channel_id);
            if forum.require_tag && tag_ids.is_empty() {
                return Err(ScopedRoomError::ForumTagRequired);
            }
        }
        self.refuse_unsendable_text(room_id, text)?;
        self.ensure_writer_lane(device, room_id, channel_id, now_ms)?;
        let sent = self.author_thread_root(device, room_id, channel_id, text, refs, now_ms)?;
        let action = RoomThreadCreatedAction {
            version: WireVersion::new(),
            anchor: sent.operation_id,
            title,
            auto_archive: if state.channel_type(channel_id) == Some(RoomChannelType::FORUM) {
                ThreadAutoArchive::WEEK
            } else {
                ThreadAutoArchive::DAY
            },
            tags: tag_ids,
            ext: Default::default(),
        };
        let thread_id = self.author_thread_record(
            device,
            room_id,
            channel_id,
            RoomScopedControlAction::thread_created(&action)?,
            RoomPermissions::CREATE_THREADS,
            now_ms,
        )?;
        self.note_thread_sent(room_id, sent.operation_id, now_ms, sent.operation_id);
        Ok(ScopedThreadStarted {
            thread_id,
            anchor: sent.operation_id,
        })
    }

    /// Changes the settings of the thread `thread_id` (its `THREAD_CREATED`)
    /// in `channel_id` (`THREAD_UPDATED`): locking or hiding, changing a
    /// thread another member started, or changing a locked or hidden one,
    /// needs `manage_threads`. Returns the update's own id.
    pub fn update_thread(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        thread_id: RoomOperationId,
        update: &ScopedThreadUpdate,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let Some(thread) = state.thread(channel_id, thread_id) else {
            return Err(ScopedRoomError::ThreadNotFound);
        };
        let action = RoomThreadUpdatedAction {
            version: WireVersion::new(),
            thread_id,
            title: update.title.as_deref().map(title).transpose()?,
            archived: update.archived,
            locked: update.locked,
            hidden: update.hidden,
            auto_archive: update.auto_archive,
            tags: update.tags.as_deref().map(tags).transpose()?,
            ext: Default::default(),
        };
        let account_id = self.local_account_id()?;
        let needed =
            if action.moderates() || thread.creator != account_id || thread.locked || thread.hidden
            {
                RoomPermissions::MANAGE_THREADS
            } else {
                RoomPermissions::NONE
            };
        self.author_thread_record(
            device,
            room_id,
            channel_id,
            RoomScopedControlAction::thread_updated(&action)?,
            needed,
            now_ms,
        )
    }

    /// A forum channel's tag list.
    pub fn forum_tags(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<ScopedForumTags, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let held = state.forum_tags(channel_id);
        Ok(ScopedForumTags {
            tags: held
                .tags
                .iter()
                .map(|tag| ScopedForumTag {
                    id: tag.id,
                    name: tag.name.as_str().to_owned(),
                    emoji: tag.emoji.as_ref().map(|emoji| emoji.as_str().to_owned()),
                })
                .collect(),
            require_tag: held.require_tag,
        })
    }

    /// Sets a forum channel's whole tag list (`FORUM_TAGS_SET`): needs
    /// `manage_channels`. Returns the record's id.
    pub fn set_forum_tags(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        tags: &ScopedForumTags,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        if state.channel_type(channel_id) != Some(RoomChannelType::FORUM) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ForumTagsPermissionDenied,
            ));
        }
        let mut list = Vec::with_capacity(tags.tags.len());
        for tag in &tags.tags {
            let shape =
                |_| hub_core::room_scoped_control::RoomScopedControlShapeError::InvalidForumTags;
            list.push(ForumTag {
                id: tag.id,
                name: BoundedString::new(tag.name.trim().to_owned()).map_err(shape)?,
                emoji: tag
                    .emoji
                    .as_ref()
                    .map(|emoji| BoundedString::new(emoji.trim().to_owned()).map_err(shape))
                    .transpose()?,
            });
        }
        list.sort_by_key(|tag| tag.id);
        let action = RoomForumTagsSetAction {
            version: WireVersion::new(),
            tags: BoundedVec::new(list)?,
            require_tag: tags.require_tag,
            ext: Default::default(),
        };
        self.author_thread_record(
            device,
            room_id,
            channel_id,
            RoomScopedControlAction::forum_tags_set(&action)?,
            RoomPermissions::MANAGE_CHANNELS,
            now_ms,
        )
    }

    /// Joins (`true`) or leaves the thread `anchor` names: only followed
    /// threads count unread and notify. Local to this device.
    pub fn set_thread_following(
        &self,
        room_id: RoomId,
        anchor: RoomOperationId,
        following: bool,
    ) -> Result<(), ScopedRoomError> {
        let account = self.local_account_id()?;
        self.app
            .store()
            .thread_local_state()
            .update(account, room_id, anchor, |local| {
                local.follow = if following {
                    ThreadFollow::Joined
                } else {
                    ThreadFollow::Left
                };
            })?;
        let _ = self
            .app
            .publish_state_invalidation(account, [StateInvalidationScope::Space { room_id }]);
        Ok(())
    }

    /// Hides (or shows again) the thread `anchor` names for the local
    /// account on this device only.
    pub fn set_thread_hidden_for_me(
        &self,
        room_id: RoomId,
        anchor: RoomOperationId,
        hidden: bool,
    ) -> Result<(), ScopedRoomError> {
        let account = self.local_account_id()?;
        self.app
            .store()
            .thread_local_state()
            .update(account, room_id, anchor, |local| local.hidden = hidden)?;
        let _ = self
            .app
            .publish_state_invalidation(account, [StateInvalidationScope::Space { room_id }]);
        Ok(())
    }

    /// Marks the thread `anchor` names in `channel_id` read up to its newest
    /// message. Local to this device.
    pub fn mark_thread_read(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        anchor: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let account = self.local_account_id()?;
        let topic = index::channel_topic(room_id, channel_id)?;
        let floor = thread_messages_key(topic, anchor, 0, RoomOperationId::from_bytes([0; 32]));
        let ceiling = thread_messages_key(
            topic,
            anchor,
            u64::MAX,
            RoomOperationId::from_bytes([u8::MAX; 32]),
        );
        let Some(last) = self
            .app
            .store()
            .room_scoped_index_range_reverse(Table::ThreadMessages, &floor, &ceiling, 1)?
            .into_iter()
            .next()
            .and_then(|(key, _)| thread_position(&key))
        else {
            return Ok(());
        };
        let before = self.thread_local(room_id, anchor);
        if before.read.is_some_and(|read| read >= last) {
            return Ok(());
        }
        self.app
            .store()
            .thread_local_state()
            .update(account, room_id, anchor, |local| local.read = Some(last))?;
        let _ = self
            .app
            .publish_state_invalidation(account, [StateInvalidationScope::Space { room_id }]);
        Ok(())
    }

    /// Signs and commits one thread or forum governance record of
    /// `channel_id` after the checks every one runs: membership, a live text
    /// or forum channel the account reads, `needed` there, and no timeout --
    /// a thread record signed in one has no effect on any device.
    fn author_thread_record(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        control: RoomScopedControlAction,
        needed: RoomPermissions,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_channel(&state, channel_id)?;
        if !state.channel_type(channel_id).is_some_and(holds_threads) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ThreadPermissionDenied,
            ));
        }
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        if !state
            .channel_permissions(account_id, channel_id)
            .is_some_and(|mask| mask.contains(needed))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ThreadPermissionDenied,
            ));
        }
        if let Some(retry_at_ms) = member_moderation::timed_out_until(&state, account_id, now_ms) {
            return Err(ScopedRoomError::SendPaced {
                room_id,
                channel_id,
                pace: ScopedSendPace::TimedOut,
                retry_at_ms,
            });
        }
        let channel = authoring::channel_scope(room_id, channel_id);
        let operation = governance::sign(
            &self.app,
            device,
            channel,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = operation.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(
            room_id,
            operation,
            Vec::new(),
            &authorities,
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
        )?;
        Ok(operation_id)
    }
}

/// The `(created_at_ms, create)` a [`thread_messages_key`] names.
fn thread_position(key: &[u8]) -> Option<(u64, RoomOperationId)> {
    if key.len() != hub_store::THREAD_MESSAGES_KEY_BYTES {
        return None;
    }
    let at = u64::from_be_bytes(key[64..72].try_into().ok()?);
    let id: [u8; 32] = key[72..104].try_into().ok()?;
    Some((at, RoomOperationId::from_bytes(id)))
}

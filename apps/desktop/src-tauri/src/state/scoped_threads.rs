//! Threads and forum channels on the desktop bridge (docs/design/threads.md):
//! a channel's thread list, the sidebar's thread rows, a thread's message
//! pages, starting and changing threads and forum posts, a forum's tags, and
//! this device's own follow, hide and read state of a thread.
//!
//! Ids cross as the usual base64url strings: `threadId` is a thread's
//! `THREAD_CREATED` operation (what settings changes name) and `anchor` the
//! thread id its messages name (what sending into a thread, paging it and
//! the local state name). Reuses `scoped_spaces.rs`'s parsers, page response
//! and error mapping.

use hub_app::{
    ScopedForumTag, ScopedForumTags, ScopedSidebarThreads, ScopedThreadSummary, ScopedThreadUpdate,
};
use hub_core::room_scoped_control::ThreadAutoArchive;
use serde::{Deserialize, Serialize};

use super::scoped_space_settings::ScopedOperationResponse;
use super::scoped_spaces::{
    ScopedMessagePageResponse, ScopedTextReferenceInput, map_scoped_projection_error,
    map_scoped_room_error, parse_scoped_channel_id, parse_scoped_message_cursor,
    parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
    text_refs_for_caption,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// A thread's last message as its summary shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedThreadLastMessageDto {
    create_operation_id: String,
    author_account_id: String,
    created_at_ms: u64,
    preview: Option<String>,
}

/// One thread as a list row, a sidebar row or the summary under its anchor.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedThreadSummaryDto {
    thread_id: String,
    anchor: String,
    channel_id: String,
    creator_account_id: String,
    created_at_ms: u64,
    title: String,
    archived: bool,
    locked: bool,
    hidden: bool,
    hidden_for_me: bool,
    following: bool,
    /// `1h`, `24h`, `3d` or `1w`; `unknown` for a value this build does not
    /// know.
    auto_archive: &'static str,
    tags: Vec<u16>,
    standalone: bool,
    reply_count: u32,
    last_activity_ms: u64,
    last_message: Option<ScopedThreadLastMessageDto>,
    unread: u32,
    read_at_ms: Option<u64>,
    can_manage: bool,
}

impl ScopedThreadSummaryDto {
    /// What a background notice tells of the thread: its last message's
    /// author, preview and signed time; `None` without a last message.
    #[cfg(target_os = "android")]
    pub(crate) fn notice_parts(&self) -> Option<(&str, Option<&str>, u64)> {
        let last = self.last_message.as_ref()?;
        Some((
            last.author_account_id.as_str(),
            last.preview.as_deref(),
            last.created_at_ms,
        ))
    }
}

fn auto_archive_name(value: ThreadAutoArchive) -> &'static str {
    match value {
        ThreadAutoArchive::HOUR => "1h",
        ThreadAutoArchive::DAY => "24h",
        ThreadAutoArchive::THREE_DAYS => "3d",
        ThreadAutoArchive::WEEK => "1w",
        _ => "unknown",
    }
}

fn parse_auto_archive(value: &str) -> Result<ThreadAutoArchive, DesktopStateError> {
    Ok(match value {
        "1h" => ThreadAutoArchive::HOUR,
        "24h" => ThreadAutoArchive::DAY,
        "3d" => ThreadAutoArchive::THREE_DAYS,
        "1w" => ThreadAutoArchive::WEEK,
        _ => return Err(scoped_invalid_input()),
    })
}

pub(super) fn scoped_thread_summary_dto(summary: ScopedThreadSummary) -> ScopedThreadSummaryDto {
    ScopedThreadSummaryDto {
        thread_id: encode_id(summary.thread_id.as_bytes()),
        anchor: encode_id(summary.anchor.as_bytes()),
        channel_id: encode_id(summary.channel_id.as_bytes()),
        creator_account_id: encode_id(summary.creator.as_bytes()),
        created_at_ms: summary.created_at_ms,
        title: summary.title,
        archived: summary.archived,
        locked: summary.locked,
        hidden: summary.hidden,
        hidden_for_me: summary.hidden_for_me,
        following: summary.following,
        auto_archive: auto_archive_name(summary.auto_archive),
        tags: summary.tags,
        standalone: summary.standalone,
        reply_count: summary.reply_count,
        last_activity_ms: summary.last_activity_ms,
        last_message: summary.last_message.map(|last| ScopedThreadLastMessageDto {
            create_operation_id: encode_id(last.create_operation_id.as_bytes()),
            author_account_id: encode_id(last.author_account_id.as_bytes()),
            created_at_ms: last.created_at_ms,
            preview: last.preview,
        }),
        unread: summary.unread,
        read_at_ms: summary.read_at_ms,
        can_manage: summary.can_manage,
    }
}

/// One channel's sidebar thread rows.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSidebarThreadsDto {
    channel_id: String,
    threads: Vec<ScopedThreadSummaryDto>,
    more: u32,
}

fn sidebar_dto(row: ScopedSidebarThreads) -> ScopedSidebarThreadsDto {
    ScopedSidebarThreadsDto {
        channel_id: encode_id(row.channel_id.as_bytes()),
        threads: row
            .threads
            .into_iter()
            .map(scoped_thread_summary_dto)
            .collect(),
        more: row.more,
    }
}

/// A thread a standalone start or a forum post created.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedThreadStartedResponse {
    thread_id: String,
    anchor: String,
}

/// What a thread settings change sets; an absent field stays.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedThreadUpdateInput {
    title: Option<String>,
    archived: Option<bool>,
    locked: Option<bool>,
    hidden: Option<bool>,
    auto_archive: Option<String>,
    tags: Option<Vec<u16>>,
}

/// One forum tag, either way across the bridge.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedForumTagDto {
    id: u16,
    name: String,
    emoji: Option<String>,
}

/// A forum's tag list, either way across the bridge.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedForumTagsDto {
    tags: Vec<ScopedForumTagDto>,
    require_tag: bool,
}

impl DesktopState {
    /// A channel's threads, latest activity first, archived ones included.
    pub async fn scoped_channel_threads(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<Vec<ScopedThreadSummaryDto>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().channel_threads(
                device.signing_device(),
                room_id,
                channel_id,
                now,
            )
        });
        Ok(result
            .map_err(map_scoped_projection_error)?
            .into_iter()
            .map(scoped_thread_summary_dto)
            .collect())
    }

    /// One thread's summary, with its last message's preview; `None` when
    /// no thread stands on `anchor` here or the reader may not see it.
    pub async fn scoped_thread_summary(
        &self,
        space_id: String,
        channel_id: String,
        anchor: String,
    ) -> Result<Option<ScopedThreadSummaryDto>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let anchor = parse_scoped_operation_id(&anchor)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().thread_summary_of(
                device.signing_device(),
                room_id,
                channel_id,
                anchor,
                now,
            )
        });
        Ok(result
            .map_err(map_scoped_projection_error)?
            .map(scoped_thread_summary_dto))
    }

    /// The sidebar's thread rows of a Space.
    pub async fn scoped_sidebar_threads(
        &self,
        space_id: String,
    ) -> Result<Vec<ScopedSidebarThreadsDto>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms()?;
        let result =
            hub_app::run_store_work(|| self.app.scoped_rooms().sidebar_threads(room_id, now));
        Ok(result
            .map_err(map_scoped_projection_error)?
            .into_iter()
            .map(sidebar_dto)
            .collect())
    }

    /// One newest-first page of a thread's messages.
    pub async fn scoped_thread_messages(
        &self,
        space_id: String,
        channel_id: String,
        anchor: String,
        before: Option<String>,
        limit: usize,
    ) -> Result<ScopedMessagePageResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let anchor = parse_scoped_operation_id(&anchor)?;
        let before = before
            .as_deref()
            .map(parse_scoped_message_cursor)
            .transpose()?;
        let locked = self.chat_lock_blocks(hub_store::ChatLockTarget::room(room_id));
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().thread_messages(
                device.signing_device(),
                room_id,
                channel_id,
                anchor,
                before,
                limit,
            )
        });
        let page = result.map_err(map_scoped_projection_error)?;
        Ok(ScopedMessagePageResponse::from_page(
            self, room_id, channel_id, page, locked,
        ))
    }

    /// Starts a thread on a message; answers the thread already standing on
    /// it.
    pub async fn scoped_create_thread(
        &self,
        space_id: String,
        channel_id: String,
        anchor: String,
        title: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let anchor = parse_scoped_operation_id(&anchor)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().create_thread(
                device.signing_device(),
                room_id,
                channel_id,
                anchor,
                &title,
                now,
            )
        });
        Ok(ScopedOperationResponse::new(
            result.map_err(map_scoped_room_error)?,
        ))
    }

    /// Starts a thread with no anchor message, or a forum post.
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_start_thread(
        &self,
        space_id: String,
        channel_id: String,
        title: String,
        text: String,
        references: Option<Vec<ScopedTextReferenceInput>>,
        tags: Vec<u16>,
    ) -> Result<ScopedThreadStartedResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let refs = text_refs_for_caption(&text, references.as_deref());
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().start_thread(
                device.signing_device(),
                room_id,
                channel_id,
                &title,
                &text,
                &refs,
                &tags,
                now,
            )
        });
        let started = result.map_err(map_scoped_room_error)?;
        Ok(ScopedThreadStartedResponse {
            thread_id: encode_id(started.thread_id.as_bytes()),
            anchor: encode_id(started.anchor.as_bytes()),
        })
    }

    /// Changes a thread's settings.
    pub async fn scoped_update_thread(
        &self,
        space_id: String,
        channel_id: String,
        thread_id: String,
        update: ScopedThreadUpdateInput,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let thread_id = parse_scoped_operation_id(&thread_id)?;
        let update = ScopedThreadUpdate {
            title: update.title,
            archived: update.archived,
            locked: update.locked,
            hidden: update.hidden,
            auto_archive: update
                .auto_archive
                .as_deref()
                .map(parse_auto_archive)
                .transpose()?,
            tags: update.tags,
        };
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().update_thread(
                device.signing_device(),
                room_id,
                channel_id,
                thread_id,
                &update,
                now,
            )
        });
        Ok(ScopedOperationResponse::new(
            result.map_err(map_scoped_room_error)?,
        ))
    }

    /// A forum's tag list.
    pub async fn scoped_forum_tags(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedForumTagsDto, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let tags = self
            .app
            .scoped_rooms()
            .forum_tags(room_id, channel_id)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedForumTagsDto {
            tags: tags
                .tags
                .into_iter()
                .map(|tag| ScopedForumTagDto {
                    id: tag.id,
                    name: tag.name,
                    emoji: tag.emoji,
                })
                .collect(),
            require_tag: tags.require_tag,
        })
    }

    /// Sets a forum's whole tag list.
    pub async fn scoped_set_forum_tags(
        &self,
        space_id: String,
        channel_id: String,
        tags: ScopedForumTagsDto,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let tags = ScopedForumTags {
            tags: tags
                .tags
                .into_iter()
                .map(|tag| ScopedForumTag {
                    id: tag.id,
                    name: tag.name,
                    emoji: tag.emoji.filter(|emoji| !emoji.trim().is_empty()),
                })
                .collect(),
            require_tag: tags.require_tag,
        };
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().set_forum_tags(
                device.signing_device(),
                room_id,
                channel_id,
                &tags,
                now,
            )
        });
        Ok(ScopedOperationResponse::new(
            result.map_err(map_scoped_room_error)?,
        ))
    }

    /// Joins or leaves a thread on this device.
    pub fn scoped_set_thread_following(
        &self,
        space_id: String,
        anchor: String,
        following: bool,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let anchor = parse_scoped_operation_id(&anchor)?;
        self.app
            .scoped_rooms()
            .set_thread_following(room_id, anchor, following)
            .map_err(map_scoped_room_error)
    }

    /// Hides or shows a thread for the local account on this device.
    pub fn scoped_set_thread_hidden_for_me(
        &self,
        space_id: String,
        anchor: String,
        hidden: bool,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let anchor = parse_scoped_operation_id(&anchor)?;
        self.app
            .scoped_rooms()
            .set_thread_hidden_for_me(room_id, anchor, hidden)
            .map_err(map_scoped_room_error)
    }

    /// Marks a thread read to its newest message on this device.
    pub fn scoped_mark_thread_read(
        &self,
        space_id: String,
        channel_id: String,
        anchor: String,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let anchor = parse_scoped_operation_id(&anchor)?;
        self.app
            .scoped_rooms()
            .mark_thread_read(room_id, channel_id, anchor)
            .map_err(map_scoped_room_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_archive_names_round_trip_and_refuse_others() {
        for name in ["1h", "24h", "3d", "1w"] {
            assert_eq!(auto_archive_name(parse_auto_archive(name).unwrap()), name);
        }
        assert!(parse_auto_archive("2d").is_err());
    }
}

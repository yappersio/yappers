//! Threads and forum channels (docs/design/threads.md): the latest-state
//! thread settings and a forum channel's tag list, each a governance record in
//! the channel's own `CHANNEL_AUTHORITY` scope, so only its readers learn a
//! title or a tag. A thread's messages are ordinary channel messages naming the
//! thread in their payload's extension region
//! (`crate::channel_message_payload::ChannelMessagePayloadExt::thread`).

use super::*;
use crate::limits::{
    FORUM_TAG_EMOJI_BYTES, FORUM_TAG_NAME_BYTES, FORUM_TAG_NAME_CHARS, FORUM_TAGS, THREAD_TAGS,
    THREAD_TITLE_BYTES, THREAD_TITLE_CHARS,
};
use unicode_segmentation::UnicodeSegmentation;

// How long a thread stays active without a new message before readers show it
// archived. The reader computes it from the thread's last activity; nothing is
// written when it happens.
open_kind!(
    ThreadAutoArchive,
    HOUR = 1,
    DAY = 2,
    THREE_DAYS = 3,
    WEEK = 4
);

impl ThreadAutoArchive {
    /// The inactivity after which a thread reads as archived; `None` for a
    /// value this build does not know (the thread then never auto-archives).
    #[must_use]
    pub const fn after_ms(self) -> Option<u64> {
        const HOUR_MS: u64 = 60 * 60 * 1_000;
        Some(match self.0 {
            1 => HOUR_MS,
            2 => 24 * HOUR_MS,
            3 => 72 * HOUR_MS,
            4 => 168 * HOUR_MS,
            _ => return None,
        })
    }
}

/// A thread's title: nonempty, trimmed, free of control characters, at most
/// [`THREAD_TITLE_CHARS`] characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ThreadTitle(BoundedString<THREAD_TITLE_BYTES>);

impl ThreadTitle {
    pub fn new(title: String) -> Result<Self, RoomScopedControlShapeError> {
        let title = Self(
            BoundedString::new(title)
                .map_err(|_| RoomScopedControlShapeError::InvalidThreadTitle)?,
        );
        title.validate_shape()?;
        Ok(title)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let title = self.0.as_str();
        if title.is_empty()
            || title.trim() != title
            || title.chars().any(char::is_control)
            || title.chars().count() > THREAD_TITLE_CHARS
        {
            return Err(RoomScopedControlShapeError::InvalidThreadTitle);
        }
        Ok(())
    }
}

/// A forum post's tags: at most [`THREAD_TAGS`] distinct ids of its channel's
/// tag list, ascending. An id the list no longer holds is simply not shown.
pub type ThreadTags = BoundedVec<u16, THREAD_TAGS>;

fn validate_tag_ids(ids: &[u16]) -> Result<(), RoomScopedControlShapeError> {
    if ids.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(RoomScopedControlShapeError::InvalidForumTags);
    }
    Ok(())
}

/// Starts a thread in its own channel: the operation's id founds the thread's
/// settings subject and its author is the thread's creator. `anchor` is the
/// thread id, the `MESSAGE_CREATED` its messages name: the message the thread
/// was started from, or the thread's own first message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomThreadCreatedAction {
    pub version: WireVersion,
    pub anchor: RoomOperationId,
    pub title: ThreadTitle,
    pub auto_archive: ThreadAutoArchive,
    pub tags: ThreadTags,
    pub ext: OpaqueExtensions,
}

impl RoomThreadCreatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.anchor.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        self.title.validate_shape()?;
        self.auto_archive.known()?;
        validate_tag_ids(self.tags.as_slice())
    }
}

/// Changes a thread's settings: each present field is the thread's new value
/// of it, folded by latest write. At least one is present. `locked` and
/// `hidden` need `manage_threads`; the rest the creator or `manage_threads`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomThreadUpdatedAction {
    pub version: WireVersion,
    /// The thread's `THREAD_CREATED` operation.
    pub thread_id: RoomOperationId,
    pub title: Option<ThreadTitle>,
    pub archived: Option<bool>,
    pub locked: Option<bool>,
    pub hidden: Option<bool>,
    pub auto_archive: Option<ThreadAutoArchive>,
    pub tags: Option<ThreadTags>,
    pub ext: OpaqueExtensions,
}

impl RoomThreadUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.thread_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.title.is_none()
            && self.archived.is_none()
            && self.locked.is_none()
            && self.hidden.is_none()
            && self.auto_archive.is_none()
            && self.tags.is_none()
        {
            return Err(RoomScopedControlShapeError::EmptyThreadUpdate);
        }
        if let Some(title) = &self.title {
            title.validate_shape()?;
        }
        if let Some(auto_archive) = self.auto_archive {
            auto_archive.known()?;
        }
        if let Some(tags) = &self.tags {
            validate_tag_ids(tags.as_slice())?;
        }
        Ok(())
    }

    /// Whether this update sets a field only `manage_threads` may set.
    #[must_use]
    pub const fn moderates(&self) -> bool {
        self.locked.is_some() || self.hidden.is_some()
    }
}

/// One tag of a forum channel: a stable id its posts name, a name of at most
/// [`FORUM_TAG_NAME_CHARS`] characters and an optional emoji.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumTag {
    pub id: u16,
    pub name: BoundedString<FORUM_TAG_NAME_BYTES>,
    pub emoji: Option<BoundedString<FORUM_TAG_EMOJI_BYTES>>,
}

impl ForumTag {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let name = self.name.as_str();
        if name.is_empty()
            || name.trim() != name
            || name.chars().any(char::is_control)
            || name.chars().count() > FORUM_TAG_NAME_CHARS
        {
            return Err(RoomScopedControlShapeError::InvalidForumTags);
        }
        if let Some(emoji) = &self.emoji {
            let emoji = emoji.as_str();
            if emoji.is_empty()
                || emoji.trim() != emoji
                || emoji.chars().any(char::is_control)
                || emoji.graphemes(true).count() != 1
            {
                return Err(RoomScopedControlShapeError::InvalidForumTags);
            }
        }
        Ok(())
    }
}

/// A forum channel's whole tag list, ascending by id.
pub type ForumTags = BoundedVec<ForumTag, FORUM_TAGS>;

/// Sets a forum channel's tag list and whether a new post needs a tag: the
/// channel's latest write of the field is its list. Needs `manage_channels`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomForumTagsSetAction {
    pub version: WireVersion,
    pub tags: ForumTags,
    pub require_tag: bool,
    pub ext: OpaqueExtensions,
}

impl RoomForumTagsSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        for tag in self.tags.as_slice() {
            tag.validate_shape()?;
        }
        let ids: Vec<u16> = self.tags.as_slice().iter().map(|tag| tag.id).collect();
        validate_tag_ids(&ids)?;
        if self.require_tag && self.tags.is_empty() {
            return Err(RoomScopedControlShapeError::InvalidForumTags);
        }
        Ok(())
    }
}

//! A conversation's shared content (test round 1, T23): the media, files and
//! links a DM conversation or a Space channel holds, newest first, for the
//! panel beside it. Everything is read from what this device already holds --
//! the DM archive (`crate::MessageHistoryUseCases::shared_content`) or a
//! channel's projection ([`scoped_channel_shared_content`]) -- so the panel
//! works offline and shows nothing a reader of the conversation cannot see.
//!
//! # Paging
//!
//! A query reads the conversation newest first, in pages of `limit` messages
//! (at most [`SHARED_CONTENT_SCAN_PAGE`]), and stops once it holds `limit`
//! entries, has read [`MAX_SHARED_CONTENT_SCAN`] messages, or reached the
//! oldest message; the returned cursor resumes where it stopped. A page may
//! hold a few more entries than `limit` (the rest of the last message page it
//! read), or none at all while the cursor is still set (a long stretch
//! without any): a caller keeps asking while a cursor comes back. Each entry
//! names its message, so a reader can jump to it.
//!
//! # Links
//!
//! [`message_links`] finds `http` and `https` links in a message's text, each
//! once per message: a link starts at a word boundary, runs to the next
//! whitespace, angle bracket, quote or backtick, and loses trailing
//! punctuation and unbalanced closing brackets, so `(see https://a.example).`
//! yields `https://a.example`.

use std::sync::Arc;

use hub_core::ids::{AccountId, RoomChannelId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;

use crate::{
    HubApp, ScopedMessageAttachmentReference, ScopedMessageContent, ScopedMessageCursor,
    ScopedMessagePageRequest, ScopedProjectionError,
};

/// The most entries a caller may ask one page for.
pub const MAX_SHARED_CONTENT_PAGE: usize = 100;

/// How many messages one query reads at most before it returns what it found.
pub const MAX_SHARED_CONTENT_SCAN: usize = 500;

/// How many messages a query reads per page of the conversation.
pub(crate) const SHARED_CONTENT_SCAN_PAGE: usize = 50;

/// The most links one message contributes.
const MAX_MESSAGE_LINKS: usize = 16;

/// The longest link kept, in bytes.
const MAX_LINK_BYTES: usize = 2048;

/// Which of a conversation's shared content a query lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedContentKind {
    /// Files whose media type is an image or a video.
    Media,
    /// Every other file.
    Files,
    /// `http` and `https` links in message text.
    Links,
}

impl SharedContentKind {
    /// Whether a file of `media_type` belongs to this kind. Links hold no
    /// files.
    #[must_use]
    pub fn holds_file(self, media_type: &str) -> bool {
        let media_type = media_type.to_ascii_lowercase();
        let media = media_type.starts_with("image/") || media_type.starts_with("video/");
        match self {
            Self::Media => media,
            Self::Files => !media,
            Self::Links => false,
        }
    }
}

/// One Space channel message's shared file or link (test round 1, T23).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSharedEntry {
    pub create_operation_id: RoomOperationId,
    pub author_account_id: AccountId,
    pub author_display_name: Option<String>,
    pub created_at_ms: u64,
    pub item: ScopedSharedItem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedSharedItem {
    Attachment(ScopedMessageAttachmentReference),
    Link(String),
}

/// One page of a Space channel's shared content; `next_cursor` resumes older
/// messages as a message page's does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSharedContentPage {
    pub entries: Vec<ScopedSharedEntry>,
    pub next_cursor: Option<ScopedMessageCursor>,
}

#[derive(Debug, thiserror::Error)]
pub enum SharedContentError {
    #[error("shared content page request is invalid")]
    InvalidPage,
    #[error(transparent)]
    Projection(#[from] ScopedProjectionError),
}

/// The media, files or links of `channel_id` this device can read (test round
/// 1, T23), newest first, paged as this module's doc says. Reads the channel
/// through [`crate::scoped_room::ScopedRoomUseCases::messages`], so its
/// channel-access gate applies; a deleted or unreadable message contributes
/// nothing, and each file carries the state that projection resolved.
pub fn scoped_channel_shared_content(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    kind: SharedContentKind,
    before: Option<ScopedMessageCursor>,
    limit: usize,
) -> Result<ScopedSharedContentPage, SharedContentError> {
    if !(1..=MAX_SHARED_CONTENT_PAGE).contains(&limit) {
        return Err(SharedContentError::InvalidPage);
    }
    let rooms = app.scoped_rooms();
    let mut entries = Vec::new();
    let mut cursor = before;
    let mut scanned = 0_usize;
    loop {
        let page = rooms.messages(
            device,
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: cursor,
                limit: limit.min(SHARED_CONTENT_SCAN_PAGE),
            },
        )?;
        scanned += page.messages.len();
        for message in page.messages {
            let ScopedMessageContent::Available {
                text, attachments, ..
            } = message.content
            else {
                continue;
            };
            let entry = |item| ScopedSharedEntry {
                create_operation_id: message.create_operation_id,
                author_account_id: message.author_account_id,
                author_display_name: None,
                created_at_ms: message.created_at_ms,
                item,
            };
            if kind == SharedContentKind::Links {
                let links = text.as_deref().map(message_links).unwrap_or_default();
                entries.extend(
                    links
                        .into_iter()
                        .map(|link| entry(ScopedSharedItem::Link(link))),
                );
            } else {
                entries.extend(
                    attachments
                        .into_iter()
                        .filter(|attachment| kind.holds_file(&attachment.media_type))
                        .map(|attachment| entry(ScopedSharedItem::Attachment(attachment))),
                );
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() || entries.len() >= limit || scanned >= MAX_SHARED_CONTENT_SCAN {
            break;
        }
    }
    let author = |entry: &ScopedSharedEntry| match &entry.item {
        ScopedSharedItem::Attachment(file) => {
            file.origin_account_id.unwrap_or(entry.author_account_id)
        }
        ScopedSharedItem::Link(_) => entry.author_account_id,
    };
    let names = rooms.shared_content_names(room_id, entries.iter().map(author))?;
    for entry in &mut entries {
        entry.author_display_name = names.get(&author(entry)).cloned();
    }
    Ok(ScopedSharedContentPage {
        entries,
        next_cursor: cursor,
    })
}

/// The `http` and `https` links in `text`, in order, each once, at most
/// [`MAX_MESSAGE_LINKS`]. See this module's doc for what counts as one.
#[must_use]
pub(crate) fn message_links(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut links: Vec<String> = Vec::new();
    let mut from = 0;
    while links.len() < MAX_MESSAGE_LINKS {
        let Some((start, scheme_len)) = next_scheme(&lower, from) else {
            break;
        };
        let run = lower[start..]
            .find(|character: char| {
                character.is_whitespace() || matches!(character, '<' | '>' | '"' | '`')
            })
            .unwrap_or(lower.len() - start);
        let end = start + run;
        let link = trim_link(&text[start..end]);
        if link_is_valid(link, scheme_len) && !links.iter().any(|known| known == link) {
            links.push(link.to_owned());
        }
        from = end.max(start + scheme_len);
    }
    links
}

/// The next `http://` or `https://`, ASCII case aside, at or after `from` that
/// starts a word, and its scheme's length with `://`. `lower` is the text
/// ASCII-lowercased, so its byte offsets are the text's own.
fn next_scheme(lower: &str, mut from: usize) -> Option<(usize, usize)> {
    while let Some(offset) = lower[from..].find("http") {
        let start = from + offset;
        from = start + 4;
        let after = &lower[from..];
        let scheme_len = if after.starts_with("://") {
            7
        } else if after.starts_with("s://") {
            8
        } else {
            continue;
        };
        let starts_word = lower[..start]
            .chars()
            .next_back()
            .is_none_or(|previous| !previous.is_alphanumeric());
        if starts_word {
            return Some((start, scheme_len));
        }
    }
    None
}

/// `link` without the punctuation a sentence puts after it, nor a closing
/// bracket it does not open itself. Each bracket pair is counted once, so a
/// long run of closers trims in linear time.
fn trim_link(mut link: &str) -> &str {
    const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
    let mut counts =
        PAIRS.map(|(open, close)| (link.matches(open).count(), link.matches(close).count()));
    loop {
        let Some(last) = link.chars().next_back() else {
            return link;
        };
        let bracket = PAIRS.iter().position(|(_, close)| *close == last);
        let trailing = match bracket {
            Some(index) => counts[index].0 < counts[index].1,
            None => matches!(
                last,
                '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '*' | '_' | '~'
            ),
        };
        if !trailing {
            return link;
        }
        if let Some(index) = bracket {
            counts[index].1 -= 1;
        }
        link = &link[..link.len() - last.len_utf8()];
    }
}

/// Whether `link` names a host after its scheme and fits [`MAX_LINK_BYTES`].
fn link_is_valid(link: &str, scheme_len: usize) -> bool {
    if link.len() > MAX_LINK_BYTES || link.len() <= scheme_len {
        return false;
    }
    let host = link[scheme_len..]
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    host.chars().any(char::is_alphanumeric) && !host.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_links_find_http_and_https_links_once_each() {
        assert_eq!(
            message_links(
                "see https://a.example/x and HTTP://B.example, again https://a.example/x \
                 or ftp://c.example"
            ),
            ["https://a.example/x", "HTTP://B.example"]
        );
        assert!(message_links("no links here").is_empty());
        assert!(message_links("nohttps://a.example").is_empty());
    }

    #[test]
    fn message_links_drop_trailing_punctuation_and_unbalanced_brackets() {
        assert_eq!(
            message_links("(see https://a.example/wiki/Rust_(language)). **https://b.example**"),
            [
                "https://a.example/wiki/Rust_(language)",
                "https://b.example"
            ]
        );
        assert_eq!(
            message_links("<https://a.example/x?y=1#z> \"https://b.example/\""),
            ["https://a.example/x?y=1#z", "https://b.example/"]
        );
    }

    #[test]
    fn message_links_refuse_links_without_a_host_and_cap_each_message() {
        assert!(message_links("https:// and http://. and https:///path").is_empty());
        let long = format!("https://a.example/{}", "p".repeat(MAX_LINK_BYTES));
        assert!(message_links(&long).is_empty());
        let many = (0..40)
            .map(|index| format!("https://host{index}.example"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(message_links(&many).len(), MAX_MESSAGE_LINKS);
        assert_eq!(
            message_links("\u{ff} https://\u{e4}.example \u{fc}"),
            ["https://\u{e4}.example"]
        );
    }

    /// App-content #4: a message of one link and thousands of closing brackets trims in
    /// linear time, to the link as before.
    #[test]
    fn a_long_run_of_closing_brackets_trims_quickly() {
        let text = format!("http://a.example/x{}", ")".repeat(16 * 1024));
        let started = std::time::Instant::now();
        assert_eq!(message_links(&text), ["http://a.example/x"]);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(
            message_links("https://a.example/(x)]. https://b.example/{y}}"),
            ["https://a.example/(x)", "https://b.example/{y}"]
        );
    }

    #[test]
    fn shared_content_kinds_split_media_from_other_files() {
        assert!(SharedContentKind::Media.holds_file("image/png"));
        assert!(SharedContentKind::Media.holds_file("VIDEO/mp4"));
        assert!(!SharedContentKind::Media.holds_file("audio/ogg"));
        assert!(SharedContentKind::Files.holds_file("application/pdf"));
        assert!(!SharedContentKind::Files.holds_file("image/webp"));
        assert!(!SharedContentKind::Links.holds_file("image/png"));
    }
}

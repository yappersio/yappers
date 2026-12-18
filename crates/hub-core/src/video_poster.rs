//! Sender-made video posters.
//!
//! The SENDER of a video draws its poster once, a small frame, and sends it with the message;
//! a reader shows it before the video is downloaded and never has to fetch the video to draw
//! one. It follows the link preview's thumbnail ([`crate::link_preview`]): the poster is no
//! inline bytes (a per-attachment extension region is tiny) but an extra attachment of the same
//! message, a JPEG of at most [`VIDEO_POSTER_EDGE`] pixels a side and [`VIDEO_POSTER_BYTES`]
//! bytes under [`VIDEO_POSTER_FILE_NAME`]. The message's own extension region (even field
//! [`VIDEO_POSTERS_FIELD`] of a DM with files and of a channel message) names the pairs by
//! index: one [`VideoPoster`] says which attachment is the video and which is its poster.
//!
//! A poster is sender-controlled content. A reader takes the pairs only through
//! [`readable_video_posters`], which applies [`validate_video_posters`] to the message's own
//! attachments: every index in range, each video a `video/*` file, each poster a JPEG of at
//! most [`VIDEO_POSTER_BYTES`] bytes, no index named twice. Any failure drops every poster,
//! never the message. The field is even, so an older build keeps it verbatim and shows the
//! poster as one more plain image.

use serde::{Deserialize, Serialize};

use crate::{bounded::BoundedVec, link_preview::PreviewAttachment};

/// The even extension field the pairs take in a DM with files' and a channel message's region.
pub const VIDEO_POSTERS_FIELD: u16 = 36;

/// The longest edge of a poster, in pixels.
pub const VIDEO_POSTER_EDGE: u32 = 480;
/// The largest poster, a JPEG.
pub const VIDEO_POSTER_BYTES: usize = 48 * 1024;
/// The media type a poster travels under.
pub const VIDEO_POSTER_MEDIA_TYPE: &str = "image/jpeg";
/// The file name a poster travels under.
pub const VIDEO_POSTER_FILE_NAME: &str = "poster.jpg";

/// The most pairs a message names: the attachment maximum of a message
/// ([`crate::channel_message_payload::CHANNEL_MESSAGE_ATTACHMENT_REFS`], the same as a DM's).
/// A pair takes two attachments, so a valid list is at most half as long.
/// bound: object -- one message's poster references, limited by its attachments.
pub const VIDEO_POSTERS_MAX: usize =
    crate::channel_message_payload::CHANNEL_MESSAGE_ATTACHMENT_REFS;

/// One encoded [`VideoPosters`]' worst case: a 1-byte count and two 1-byte indexes a pair.
pub const VIDEO_POSTERS_ENCODED_BYTES: usize = 1 + 2 * VIDEO_POSTERS_MAX;

/// A video and its poster: the indexes of two attachments of the same message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoPoster {
    pub video: u8,
    pub poster: u8,
}

/// The pairs of one message.
pub type VideoPosters = BoundedVec<VideoPoster, VIDEO_POSTERS_MAX>;

/// Why a message's posters are not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VideoPosterError {
    #[error("a poster pair names an attachment the message does not have")]
    IndexOutOfRange,
    #[error("a poster pair's video is not a video attachment")]
    NotAVideo,
    #[error("a poster pair's poster is not a JPEG of a poster's size")]
    InvalidPoster,
    #[error("an attachment is named by two poster pairs, or twice by one")]
    DuplicateIndex,
}

/// Whether `attachment` is a poster as it travels: an `image/jpeg` of 1 to
/// [`VIDEO_POSTER_BYTES`] bytes. Its pixel edge ([`VIDEO_POSTER_EDGE`]) is only known once the
/// bytes arrive; the reader's bounded image decode checks it then.
#[must_use]
pub fn is_poster(attachment: &PreviewAttachment<'_>) -> bool {
    attachment.media_type == VIDEO_POSTER_MEDIA_TYPE
        && (1..=VIDEO_POSTER_BYTES as u64).contains(&attachment.plaintext_bytes)
}

/// Whether `posters` is a valid list of pairs for a message with `attachments`. Every client
/// applies this same rule, so all agree on which posters a message carries.
pub fn validate_video_posters(
    posters: &[VideoPoster],
    attachments: &[PreviewAttachment<'_>],
) -> Result<(), VideoPosterError> {
    let mut used = [false; 256];
    for pair in posters {
        let video = attachments
            .get(usize::from(pair.video))
            .ok_or(VideoPosterError::IndexOutOfRange)?;
        let poster = attachments
            .get(usize::from(pair.poster))
            .ok_or(VideoPosterError::IndexOutOfRange)?;
        if !video.media_type.starts_with("video/") {
            return Err(VideoPosterError::NotAVideo);
        }
        if !is_poster(poster) {
            return Err(VideoPosterError::InvalidPoster);
        }
        for index in [pair.video, pair.poster] {
            if std::mem::replace(&mut used[usize::from(index)], true) {
                return Err(VideoPosterError::DuplicateIndex);
            }
        }
    }
    Ok(())
}

/// The pairs a reader shows for a message with `attachments`: the embedded ones when every pair
/// passes [`validate_video_posters`], else none. The message itself is never refused for it.
#[must_use]
pub fn readable_video_posters(
    posters: Option<&VideoPosters>,
    attachments: &[PreviewAttachment<'_>],
) -> Vec<VideoPoster> {
    posters
        .map(VideoPosters::as_slice)
        .filter(|posters| validate_video_posters(posters, attachments).is_ok())
        .map(<[VideoPoster]>::to_vec)
        .unwrap_or_default()
}

const _: () = assert!(
    // A full list, a full link preview, a forwarded label (2) and a poll marker (3), each with
    // its field number (1) and value length (2), fit a DM's 1,024-byte region with its 2-byte
    // prefix.
    2 + 3
        + crate::link_preview::LINK_PREVIEW_ENCODED_BYTES
        + 2
        + 3
        + 3
        + VIDEO_POSTERS_ENCODED_BYTES
        <= crate::limits::FRAME_EXTENSION_BYTES,
    "a full list of video posters fits a DM's extension region"
);

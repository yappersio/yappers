//! Private link previews (Signal model, plus a proxy).
//!
//! The SENDER builds a link's preview once and embeds it in its message; a reader never
//! contacts the linked site. The preview's text travels inline as one [`LinkPreview`] in the
//! message's extension region (even field [`LINK_PREVIEW_FIELD`] of a DM, a DM with files and a
//! channel message), at most [`LINK_PREVIEW_ENCODED_BYTES`] of it. Its thumbnail is not inline:
//! it is one of the message's own attachments, named by index, a JPEG of at most
//! [`LINK_PREVIEW_THUMBNAIL_EDGE`] pixels a side and [`LINK_PREVIEW_THUMBNAIL_BYTES`] bytes.
//!
//! The sender fetches a page only through its mailbox host's link preview service
//! ([`LinkPreviewRequest`] and [`LinkPreviewResponse`] on [`crate::ALPN_LINK_PREVIEW`]), never
//! directly, so neither the sender's nor any reader's address reaches the site.
//!
//! An embedded preview is sender-controlled content. A reader takes it only through
//! [`LinkPreview::for_message`]: every string is checked again, the url must be one written in
//! the message's own text, and the thumbnail must name an image attachment of the message.
//! Anything else drops the preview, never the message. The field is even, so an older build
//! keeps it verbatim and shows the message without the card.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString},
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, WireBody, private,
    },
    limits::FRAME_EXTENSION_BYTES,
    message::MessageType,
    wire::WireVersion,
};

/// The even extension field a preview takes in a DM's, a DM with files' and a channel
/// message's region.
pub const LINK_PREVIEW_FIELD: u16 = 34;

/// The longest url a preview names, in UTF-8 bytes. A longer link gets no preview.
pub const LINK_PREVIEW_URL_BYTES: usize = 480;
/// A preview's title, truncated to this many bytes.
pub const LINK_PREVIEW_TITLE_BYTES: usize = 160;
/// A preview's description, truncated to this many bytes.
pub const LINK_PREVIEW_DESCRIPTION_BYTES: usize = 240;
/// A preview's site name, truncated to this many bytes.
pub const LINK_PREVIEW_SITE_NAME_BYTES: usize = 48;
/// The longest edge of a preview thumbnail, in pixels.
pub const LINK_PREVIEW_THUMBNAIL_EDGE: u32 = 400;
/// The largest preview thumbnail, a re-encoded JPEG.
pub const LINK_PREVIEW_THUMBNAIL_BYTES: usize = 30 * 1024;
/// The media type a preview thumbnail travels under.
pub const LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE: &str = "image/jpeg";
/// The file name a preview thumbnail travels under.
pub const LINK_PREVIEW_THUMBNAIL_FILE_NAME: &str = "link-preview.jpg";

/// One encoded [`LinkPreview`]'s worst case: the url (2-byte varint + 480), the title, the
/// description (each an `Option` tag, a 2-byte varint and its bytes), the site name (a tag, a
/// 1-byte varint and 48) and the thumbnail index (a tag and one byte):
/// 482 + 163 + 243 + 50 + 2 = 940.
pub const LINK_PREVIEW_ENCODED_BYTES: usize = 2
    + LINK_PREVIEW_URL_BYTES
    + 3
    + LINK_PREVIEW_TITLE_BYTES
    + 3
    + LINK_PREVIEW_DESCRIPTION_BYTES
    + 2
    + LINK_PREVIEW_SITE_NAME_BYTES
    + 2;
const _: () = assert!(
    // The entry's field number (1) and value length (2) beside a full preview, a forwarded
    // label (2) and a poll marker (3) fit a DM's 1,024-byte region with its 2-byte prefix.
    2 + 3 + LINK_PREVIEW_ENCODED_BYTES + 2 + 3 <= FRAME_EXTENSION_BYTES,
    "a full link preview fits a DM's extension region"
);

pub type LinkPreviewUrl = BoundedString<LINK_PREVIEW_URL_BYTES>;
pub type LinkPreviewTitle = BoundedString<LINK_PREVIEW_TITLE_BYTES>;
pub type LinkPreviewDescription = BoundedString<LINK_PREVIEW_DESCRIPTION_BYTES>;
pub type LinkPreviewSiteName = BoundedString<LINK_PREVIEW_SITE_NAME_BYTES>;

/// A link's preview as its sender built it: the url as written in the message text, the
/// page's title, description and site name, each cleaned by [`clean_preview_text`], and the
/// index of the message attachment that is its thumbnail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: LinkPreviewUrl,
    pub title: Option<LinkPreviewTitle>,
    pub description: Option<LinkPreviewDescription>,
    pub site_name: Option<LinkPreviewSiteName>,
    pub thumbnail: Option<u8>,
}

/// Why a preview is not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LinkPreviewError {
    #[error("the preview's url is no http or https link")]
    InvalidUrl,
    #[error("the preview's url is not a link of the message text")]
    UrlNotInText,
    #[error("a preview text is empty or not clean")]
    InvalidText,
    #[error("the preview says nothing")]
    Empty,
    #[error("the thumbnail names no image attachment of the message")]
    InvalidThumbnail,
}

impl LinkPreview {
    /// Builds a preview from fetched parts: the url must pass [`preview_url_is_valid`]; every
    /// text is cleaned and truncated to its bound, and an empty one left out. A preview that
    /// would say nothing (no title, description or thumbnail) is [`LinkPreviewError::Empty`].
    pub fn from_parts(
        url: &str,
        title: Option<&str>,
        description: Option<&str>,
        site_name: Option<&str>,
        thumbnail: Option<u8>,
    ) -> Result<Self, LinkPreviewError> {
        if !preview_url_is_valid(url) {
            return Err(LinkPreviewError::InvalidUrl);
        }
        let clean =
            |text: Option<&str>, max: usize| text.and_then(|text| clean_preview_text(text, max));
        let preview = Self {
            url: BoundedString::new(url.to_owned()).map_err(|_| LinkPreviewError::InvalidUrl)?,
            title: clean(title, LINK_PREVIEW_TITLE_BYTES)
                .map(BoundedString::new)
                .transpose()
                .map_err(|_| LinkPreviewError::InvalidText)?,
            description: clean(description, LINK_PREVIEW_DESCRIPTION_BYTES)
                .map(BoundedString::new)
                .transpose()
                .map_err(|_| LinkPreviewError::InvalidText)?,
            site_name: clean(site_name, LINK_PREVIEW_SITE_NAME_BYTES)
                .map(BoundedString::new)
                .transpose()
                .map_err(|_| LinkPreviewError::InvalidText)?,
            thumbnail,
        };
        preview.validate_shape()?;
        Ok(preview)
    }

    /// The preview's own shape: a valid url, clean texts, and something to show.
    pub fn validate_shape(&self) -> Result<(), LinkPreviewError> {
        if !preview_url_is_valid(self.url.as_str()) {
            return Err(LinkPreviewError::InvalidUrl);
        }
        for text in [
            self.title.as_ref().map(BoundedString::as_str),
            self.description.as_ref().map(BoundedString::as_str),
            self.site_name.as_ref().map(BoundedString::as_str),
        ]
        .into_iter()
        .flatten()
        {
            if !is_clean_preview_text(text) {
                return Err(LinkPreviewError::InvalidText);
            }
        }
        if self.title.is_none() && self.description.is_none() && self.thumbnail.is_none() {
            return Err(LinkPreviewError::Empty);
        }
        Ok(())
    }

    /// The preview a reader takes for a message saying `text` with `attachments`, or why none
    /// is: its own shape, its url written in the text ([`url_in_text`]), and its thumbnail, when
    /// named, one of those attachments that is a preview thumbnail as every client sends one
    /// ([`PreviewAttachment::is_thumbnail`]). Every client applies the same rule, so all agree on
    /// which previews a message carries (review MEDIA-M2).
    pub fn for_message(
        &self,
        text: &str,
        attachments: &[PreviewAttachment<'_>],
    ) -> Result<(), LinkPreviewError> {
        self.validate_shape()?;
        if !url_in_text(text, self.url.as_str()) {
            return Err(LinkPreviewError::UrlNotInText);
        }
        if let Some(index) = self.thumbnail
            && !attachments
                .get(usize::from(index))
                .is_some_and(PreviewAttachment::is_thumbnail)
        {
            return Err(LinkPreviewError::InvalidThumbnail);
        }
        Ok(())
    }
}

/// What a reader checks of one attachment of a message with a preview: the sender's claims
/// about it, as the message carries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewAttachment<'a> {
    pub media_type: &'a str,
    pub file_name: &'a str,
    pub plaintext_bytes: u64,
}

impl PreviewAttachment<'_> {
    /// A preview thumbnail as it travels: a JPEG under [`LINK_PREVIEW_THUMBNAIL_FILE_NAME`] of 1
    /// to [`LINK_PREVIEW_THUMBNAIL_BYTES`] bytes. Its pixel edge
    /// ([`LINK_PREVIEW_THUMBNAIL_EDGE`]) is only known once the bytes arrive; the reader's
    /// bounded photo decode checks it then.
    #[must_use]
    pub fn is_thumbnail(&self) -> bool {
        self.media_type == LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE
            && self.file_name == LINK_PREVIEW_THUMBNAIL_FILE_NAME
            && (1..=LINK_PREVIEW_THUMBNAIL_BYTES as u64).contains(&self.plaintext_bytes)
    }
}

/// Whether `url` may be a preview's url: an absolute `http://` or `https://` link with a host,
/// no credentials, and no whitespace or control character, at most [`LINK_PREVIEW_URL_BYTES`].
#[must_use]
pub fn preview_url_is_valid(url: &str) -> bool {
    if url.is_empty() || url.len() > LINK_PREVIEW_URL_BYTES {
        return false;
    }
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty()
        && !authority.contains('@')
        && !url
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

/// Characters a preview text never holds: controls, bidirectional overrides and isolates, and
/// zero-width or invisible formatting characters.
fn is_unsafe_character(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{00ad}'
                | '\u{034f}'
                | '\u{061c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
        )
}

/// Whether `text` is one [`clean_preview_text`] could have made: not empty, no unsafe character,
/// no leading, trailing or doubled whitespace.
#[must_use]
pub fn is_clean_preview_text(text: &str) -> bool {
    !text.is_empty()
        && !text.chars().any(is_unsafe_character)
        && text.trim() == text
        && !text
            .chars()
            .zip(text.chars().skip(1))
            .any(|(first, second)| first.is_whitespace() && second.is_whitespace())
        && !text
            .chars()
            .any(|character| character.is_whitespace() && character != ' ')
}

/// The text a preview shows for a page's `input`: unsafe characters dropped, every run of
/// whitespace one space, trimmed, and cut at a character boundary to at most `max_bytes` UTF-8
/// bytes, an ellipsis ending a cut one. `None` when nothing is left.
#[must_use]
pub fn clean_preview_text(input: &str, max_bytes: usize) -> Option<String> {
    let mut clean = String::with_capacity(input.len().min(max_bytes + 4));
    let mut space = false;
    for character in input.chars() {
        if character.is_whitespace() {
            space = !clean.is_empty();
            continue;
        }
        if is_unsafe_character(character) {
            continue;
        }
        if space {
            clean.push(' ');
            space = false;
        }
        clean.push(character);
        if clean.len() > max_bytes + 4 {
            break;
        }
    }
    if clean.len() > max_bytes {
        const ELLIPSIS: char = '\u{2026}';
        let mut end = max_bytes.saturating_sub(ELLIPSIS.len_utf8());
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean.truncate(end);
        let trimmed = clean.trim_end().len();
        clean.truncate(trimmed);
        if clean.is_empty() {
            return None;
        }
        clean.push(ELLIPSIS);
    }
    (!clean.is_empty()).then_some(clean)
}

/// Whether `url` is written in `text` as a link of its own: a whitespace-separated word of the
/// text, optionally in angle brackets or followed by closing punctuation, that is exactly `url`.
#[must_use]
pub fn url_in_text(text: &str, url: &str) -> bool {
    if url.is_empty() {
        return false;
    }
    text.split(char::is_whitespace).any(|word| {
        let word = word.strip_prefix('<').unwrap_or(word);
        let word = word.strip_suffix('>').unwrap_or(word);
        let mut candidate = word;
        loop {
            if candidate == url {
                return true;
            }
            match candidate.strip_prefix(['(', '[', '"', '\'']) {
                Some(rest) => candidate = rest,
                None => break,
            }
        }
        let mut candidate = word.trim_start_matches(['(', '[', '"', '\'']);
        while let Some(rest) =
            candidate.strip_suffix(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\''])
        {
            candidate = rest;
            if candidate == url {
                return true;
            }
        }
        false
    })
}

/// Query parameter names (lowercase) that carry a secret or a one-time grant.
const PRIVATE_QUERY_NAMES: &[&str] = &[
    "token",
    "access_token",
    "id_token",
    "refresh_token",
    "code",
    "otp",
    "key",
    "apikey",
    "api_key",
    "sig",
    "signature",
    "x-amz-signature",
    "x-goog-signature",
    "auth",
    "password",
    "pass",
    "secret",
    "session",
    "sessionid",
    "ticket",
    "magic",
    "invite",
    "reset",
    "confirm",
    "verify",
];

/// Path segment prefixes (lowercase) of one-time or account action links.
const PRIVATE_PATH_PREFIXES: &[&str] = &[
    "reset",
    "password",
    "verify",
    "confirm",
    "unsubscribe",
    "magic",
    "login",
    "signin",
    "sign-in",
    "activate",
    "invite",
    "oauth",
    "callback",
];

/// Whether `url` is one a sender never asks a preview service about (RT-1). The service
/// fetches whatever it is asked, so a link whose address is itself a secret must not leave
/// the device before it is sent, and not at all for these: this app's own share and invite
/// links (a friend code, a Space code or a lookup code, usually in the fragment) and one-time
/// or token links (a password reset, a magic sign-in, a signed download).
#[must_use]
pub fn is_private_link(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if ["yappers:", "yapjoin1", "yapinvite1"]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return true;
    }
    let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    let (before_fragment, _) = rest.split_once('#').unwrap_or((rest, ""));
    let (location, query) = before_fragment
        .split_once('?')
        .unwrap_or((before_fragment, ""));
    let (authority, path) = location.split_once('/').unwrap_or((location, ""));
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default();
    let host = host.trim_end_matches('.');
    if ["yapp.contact", "yappers.io"]
        .iter()
        .any(|own| host == *own || host.ends_with(&format!(".{own}")))
    {
        return true;
    }
    if query.split('&').any(|pair| {
        let name = pair.split('=').next().unwrap_or_default();
        PRIVATE_QUERY_NAMES.contains(&name)
    }) {
        return true;
    }
    path.split('/').any(|segment| {
        PRIVATE_PATH_PREFIXES
            .iter()
            .any(|prefix| segment.starts_with(prefix))
    })
}

/// The part of `url` a preview service is asked about: the url without its fragment. A
/// fragment never reaches a server in a browser, so it never leaves the device here either.
#[must_use]
pub fn preview_request_url(url: &str) -> &str {
    url.split_once('#').map_or(url, |(before, _)| before)
}

/// The first link of `text` a sender previews: the first whitespace-separated word that is a
/// valid preview url once closing punctuation is trimmed and is not a private link
/// ([`is_private_link`]). A word in angle brackets asks for no preview, as it asks for no embed.
#[must_use]
pub fn first_previewable_url(text: &str) -> Option<&str> {
    text.split(char::is_whitespace).find_map(|word| {
        if word.starts_with('<') {
            return None;
        }
        let word = word.trim_start_matches(['(', '[', '"', '\'']);
        let start = word.find("http://").or_else(|| word.find("https://"))?;
        if start != 0 {
            return None;
        }
        let mut candidate = word;
        while let Some(rest) =
            candidate.strip_suffix(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\''])
        {
            // A wiki link's own closing parenthesis stays while the link opens as many.
            if candidate.ends_with(')')
                && candidate.matches(')').count() <= candidate.matches('(').count()
            {
                break;
            }
            candidate = rest;
        }
        (preview_url_is_valid(candidate) && !is_private_link(candidate)).then_some(candidate)
    })
}

/// How a link preview service answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LinkPreviewOutcome(pub u8);

impl LinkPreviewOutcome {
    /// The page's metadata, and its image when it has one.
    pub const PREVIEW: Self = Self(1);
    /// The url is refused: not http or https, credentials, a private or special address.
    pub const REFUSED: Self = Self(2);
    /// The page could not be fetched, or said nothing to preview.
    pub const UNAVAILABLE: Self = Self(3);
    /// The requester asked too often, or the service is busy: try later.
    pub const BUSY: Self = Self(4);
}

/// The request's worst case: version (1), request id (16), the url (2 + 480) and the region.
pub const LINK_PREVIEW_REQUEST_BODY_BYTES: usize =
    1 + 16 + 2 + LINK_PREVIEW_URL_BYTES + FRAME_EXTENSION_BYTES;
/// The response's worst case: version (1), request id (16), outcome (1), the three texts as a
/// [`LinkPreview`] carries them, the image (a tag, a 3-byte varint and its bytes) and the region.
pub const LINK_PREVIEW_RESPONSE_BODY_BYTES: usize = 1
    + 16
    + 1
    + 3
    + LINK_PREVIEW_TITLE_BYTES
    + 3
    + LINK_PREVIEW_DESCRIPTION_BYTES
    + 2
    + LINK_PREVIEW_SITE_NAME_BYTES
    + 4
    + LINK_PREVIEW_THUMBNAIL_BYTES
    + FRAME_EXTENSION_BYTES;

/// One preview asked of a link preview service. It names the url alone: no account,
/// conversation or message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkPreviewRequest {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub url: LinkPreviewUrl,
    pub ext: OpaqueExtensions,
}

/// The service's answer: for [`LinkPreviewOutcome::PREVIEW`] the page's cleaned texts and its
/// image, re-encoded as a JPEG thumbnail; nothing else for any other outcome. The requester
/// checks and re-encodes all of it again; nothing here is trusted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkPreviewResponse {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub outcome: LinkPreviewOutcome,
    pub title: Option<LinkPreviewTitle>,
    pub description: Option<LinkPreviewDescription>,
    pub site_name: Option<LinkPreviewSiteName>,
    pub image: Option<BoundedBytes<LINK_PREVIEW_THUMBNAIL_BYTES>>,
    pub ext: OpaqueExtensions,
}

impl LinkPreviewResponse {
    /// An answer carrying nothing but `outcome`.
    #[must_use]
    pub fn without_preview(request_id: [u8; 16], outcome: LinkPreviewOutcome) -> Self {
        Self {
            version: WireVersion::new(),
            request_id,
            outcome,
            title: None,
            description: None,
            site_name: None,
            image: None,
            ext: OpaqueExtensions::default(),
        }
    }
}

impl private::Sealed for LinkPreviewRequest {}
impl CanonicalBody for LinkPreviewRequest {
    const BODY_NAME: &'static str = "link-preview-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = LINK_PREVIEW_REQUEST_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16] {
            return Err(CanonicalShapeError::new("link preview request has no id"));
        }
        if !preview_url_is_valid(self.url.as_str()) {
            return Err(CanonicalShapeError::new(
                "link preview request url is invalid",
            ));
        }
        Ok(())
    }
}
impl WireBody for LinkPreviewRequest {
    const MESSAGE_TYPE: MessageType = MessageType::LinkPreviewRequest;
}

impl private::Sealed for LinkPreviewResponse {}
impl CanonicalBody for LinkPreviewResponse {
    const BODY_NAME: &'static str = "link-preview-response-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = LINK_PREVIEW_RESPONSE_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16] {
            return Err(CanonicalShapeError::new("link preview response has no id"));
        }
        let carries = self.title.is_some()
            || self.description.is_some()
            || self.site_name.is_some()
            || self.image.is_some();
        if self.outcome != LinkPreviewOutcome::PREVIEW && carries {
            return Err(CanonicalShapeError::new(
                "link preview refusal carries a preview",
            ));
        }
        if self
            .image
            .as_ref()
            .is_some_and(|image| image.as_slice().is_empty())
        {
            return Err(CanonicalShapeError::new("link preview image is empty"));
        }
        Ok(())
    }
}
impl WireBody for LinkPreviewResponse {
    const MESSAGE_TYPE: MessageType = MessageType::LinkPreviewResponse;
}

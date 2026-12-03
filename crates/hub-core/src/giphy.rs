//! The GIPHY reference a GIF message carries.
//!
//! A GIF is a reference, never bytes: an id, a title and two allowlisted
//! rendition URLs. Each viewer's webview loads the media directly from GIPHY's
//! CDN, so the URL grammar here is a security boundary: only the exact media
//! hosts, a fixed rendition path shape, no userinfo, port, query or fragment,
//! and no percent-encoding.
//!
//! The wire types keep a bounded string's shape only. URL and title rules are
//! checked by [`GiphyGif::validate`] at authoring time and again by a reader:
//! a sender's bad URL must make one message read as "GIF unavailable", not
//! make the whole message undecodable.

use serde::{Deserialize, Serialize};

use crate::{bounded::BoundedString, wire::WireVersion};

/// The GIPHY media hosts the webview may load an image from. The CSP
/// `img-src` list is exactly these, and a new GIPHY shard is refused until
/// the constant, the CSP and the drift test change together.
pub const GIPHY_MEDIA_HOSTS: [&str; 7] = [
    "media.giphy.com",
    "media0.giphy.com",
    "media1.giphy.com",
    "media2.giphy.com",
    "media3.giphy.com",
    "media4.giphy.com",
    "i.giphy.com",
];

/// The GIPHY API host the desktop host's provider command reaches with the
/// user's saved key. Never a media host, and never a host a GIF body may name.
pub const GIPHY_API_HOST: &str = "api.giphy.com";

/// The whole URL bound, also its Postcard string bound.
pub const GIPHY_MEDIA_URL_BYTES: usize = 512;

/// A GIF id's byte bound.
pub const GIPHY_GIF_ID_BYTES: usize = 64;

/// A GIF title's byte bound.
pub const GIPHY_GIF_TITLE_BYTES: usize = 200;

/// The largest claimed width or height of a rendition.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GIPHY_GIF_DIMENSION_MAX: u16 = 4_096;

/// The two rendition roles a GIF reference names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GiphyMediaKind {
    /// The animated image the card shows.
    Animated,
    /// The still image a reduced-motion or preview path may use.
    Still,
}

impl GiphyMediaKind {
    /// Whether a file extension names an image this role may use.
    fn accepts(self, extension: &str) -> bool {
        match self {
            Self::Animated => matches!(extension, "gif" | "webp"),
            Self::Still => matches!(extension, "gif" | "webp" | "png" | "jpg" | "jpeg"),
        }
    }
}

/// A bounded GIPHY media URL, kept as its canonical `https://<host><path>`
/// text. Its `Deserialize` accepts any string within the bound; callers use
/// [`Self::validate`] for the grammar, so a hostile URL is one invalid GIF,
/// not a malformed body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiphyMediaUrl(BoundedString<GIPHY_MEDIA_URL_BYTES>);

impl GiphyMediaUrl {
    /// Builds the canonical URL from GIPHY's response: the scheme and host are
    /// lowercased and a query or fragment is stripped. Any other deviation
    /// from the grammar is refused.
    pub fn parse(value: &str) -> Result<Self, GiphyUrlError> {
        let value = value.split(['?', '#']).next().unwrap_or_default();
        value
            .get(..8)
            .filter(|prefix| prefix.eq_ignore_ascii_case("https://"))
            .ok_or(GiphyUrlError::Scheme)?;
        let rest = &value[8..];
        let (authority, path) = rest.split_once('/').ok_or(GiphyUrlError::Path)?;
        let host = authority.to_ascii_lowercase();
        if !GIPHY_MEDIA_HOSTS.contains(&host.as_str()) {
            return Err(GiphyUrlError::Host);
        }
        let path = format!("/{path}");
        parse_path(&host, &path).ok_or(GiphyUrlError::Path)?;
        let canonical = format!("https://{host}{path}");
        let url = BoundedString::new(canonical).map_err(|_| GiphyUrlError::TooLong)?;
        Ok(Self(url))
    }

    /// The canonical URL text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Whether this value is the canonical form of a URL of `kind`: a
    /// non-canonical spelling (uppercase scheme, stripped query already gone)
    /// is refused at rest, so every accepted body re-encodes byte for byte.
    pub fn validate(&self, kind: GiphyMediaKind) -> Result<(), GiphyUrlError> {
        let parsed = Self::parse(self.0.as_str())?;
        if parsed != *self {
            return Err(GiphyUrlError::NotCanonical);
        }
        let extension = self
            .0
            .as_str()
            .rsplit_once('.')
            .map(|(_, extension)| extension)
            .unwrap_or_default();
        if !kind.accepts(extension) {
            return Err(GiphyUrlError::MediaKind);
        }
        Ok(())
    }
}

/// Parses the canonical path shape of one allowlisted host.
fn parse_path(host: &str, path: &str) -> Option<()> {
    if path
        .chars()
        .any(|character| character == '\\' || character == '%' || character.is_control())
    {
        return None;
    }
    let segments = path.strip_prefix('/')?.split('/').collect::<Vec<_>>();
    if segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    match (host, segments.as_slice()) {
        ("i.giphy.com", [file]) => parse_file(file),
        (_, ["media", segment, file]) if host != "api.giphy.com" => {
            parse_segment(segment)?;
            parse_file(file)
        }
        _ => None,
    }
}

/// A rendition id segment: 1..=128 URL-safe characters, never a dot segment.
fn parse_segment(segment: &str) -> Option<()> {
    let allowed =
        |character: char| character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-');
    (1..=128)
        .contains(&segment.len())
        .then_some(())
        .filter(|()| segment.chars().all(allowed))
        .filter(|()| !matches!(segment, "." | ".."))
}

/// A rendition file: 1..=64 URL-safe stem bytes, a dot, and an image suffix.
fn parse_file(file: &str) -> Option<()> {
    let (stem, extension) = file.rsplit_once('.')?;
    let allowed =
        |character: char| character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-');
    (1..=64)
        .contains(&stem.len())
        .then_some(())
        .filter(|()| stem.chars().all(allowed))
        .filter(|()| !matches!(stem, "." | ".."))?;
    extension
        .chars()
        .all(|character| character.is_ascii_alphanumeric())
        .then_some(())
        .filter(|()| matches!(extension, "gif" | "webp" | "png" | "jpg" | "jpeg"))
}

/// Why a URL is not a canonical GIPHY media URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GiphyUrlError {
    #[error("GIPHY media URL is not https")]
    Scheme,
    #[error("GIPHY media URL names no allowlisted host")]
    Host,
    #[error("GIPHY media URL path is not a rendition path")]
    Path,
    #[error("GIPHY media URL is longer than the bound")]
    TooLong,
    #[error("GIPHY media URL is not in canonical form")]
    NotCanonical,
    #[error("GIPHY media URL names a file the rendition role does not use")]
    MediaKind,
}

/// A bounded GIPHY GIF id: `[A-Za-z0-9]{1,64}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiphyGifId(BoundedString<GIPHY_GIF_ID_BYTES>);

impl GiphyGifId {
    pub fn parse(value: &str) -> Result<Self, GiphyGifError> {
        if value.is_empty()
            || !value
                .chars()
                .all(|character| character.is_ascii_alphanumeric())
        {
            return Err(GiphyGifError::Id);
        }
        BoundedString::new(value.to_owned())
            .map(Self)
            .map_err(|_| GiphyGifError::Id)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A bounded GIPHY title, at most 200 bytes, with control characters
/// replaced by spaces on construction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiphyTitle(BoundedString<GIPHY_GIF_TITLE_BYTES>);

impl GiphyTitle {
    /// Replaces every control character with a space and truncates to the byte
    /// bound on a character boundary.
    #[must_use]
    pub fn sanitized(title: &str) -> Self {
        let mut cleaned = title
            .chars()
            .map(|character| {
                if character.is_control() {
                    ' '
                } else {
                    character
                }
            })
            .collect::<String>();
        while cleaned.len() > GIPHY_GIF_TITLE_BYTES {
            cleaned.pop();
        }
        Self(BoundedString::new(cleaned).expect("a title cut to the bound fits it"))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// One GIPHY GIF a message carries: its id, a plain-text title and the two
/// allowlisted rendition URLs with the claimed pixel size of the animated one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiphyGif {
    pub id: GiphyGifId,
    pub title: GiphyTitle,
    pub animated_url: GiphyMediaUrl,
    pub still_url: GiphyMediaUrl,
    pub width: u16,
    pub height: u16,
}

impl GiphyGif {
    /// Checks the id, the title and both URLs against the wire grammar. A
    /// reader treats a failure as "GIF unavailable", never as a bad body.
    pub fn validate(&self) -> Result<(), GiphyGifError> {
        GiphyGifId::parse(self.id.as_str())?;
        if self.title.as_str().chars().any(char::is_control) {
            return Err(GiphyGifError::Title);
        }
        self.animated_url
            .validate(GiphyMediaKind::Animated)
            .map_err(|_| GiphyGifError::AnimatedUrl)?;
        self.still_url
            .validate(GiphyMediaKind::Still)
            .map_err(|_| GiphyGifError::StillUrl)?;
        if self.width == 0
            || self.height == 0
            || self.width > GIPHY_GIF_DIMENSION_MAX
            || self.height > GIPHY_GIF_DIMENSION_MAX
        {
            return Err(GiphyGifError::Dimensions);
        }
        Ok(())
    }
}

/// The largest canonical [`GiphyGif`]: id (1 + 64) + title (2 + 200) + two
/// URLs (2 + 512 each) + two dimensions (2 each) = 1,299 bytes.
pub const GIPHY_GIF_BYTES: usize = 1
    + GIPHY_GIF_ID_BYTES
    + 2
    + GIPHY_GIF_TITLE_BYTES
    + 2
    + GIPHY_MEDIA_URL_BYTES
    + 2
    + GIPHY_MEDIA_URL_BYTES
    + 2
    + 2;

/// A `[GiphyGif]` with its nested version and its extension region's shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMessageGif {
    pub version: WireVersion,
    pub gif: GiphyGif,
}

/// Why a GIF reference is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GiphyGifError {
    #[error("GIPHY GIF id is not bounded ASCII alphanumerics")]
    Id,
    #[error("GIPHY GIF title has a control character")]
    Title,
    #[error("GIPHY animated rendition URL is invalid")]
    AnimatedUrl,
    #[error("GIPHY still rendition URL is invalid")]
    StillUrl,
    #[error("GIPHY GIF dimensions are out of bounds")]
    Dimensions,
}

/// The open GIPHY content-rating code a Space stores: `G = 1`, `PG = 2`,
/// `PG_13 = 3`. An unknown code reads as the `pg-13` default, so a newer
/// build's rating never makes the Space unreadable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GiphyRating(u16);

impl GiphyRating {
    pub const G: Self = Self(1);
    pub const PG: Self = Self(2);
    pub const PG_13: Self = Self(3);

    /// The GIPHY parameter text for this rating.
    #[must_use]
    pub const fn as_api_value(self) -> &'static str {
        match self.effective() {
            Self::G => "g",
            Self::PG => "pg",
            _ => "pg-13",
        }
    }

    /// This code, or the `pg-13` default for a code this build does not know.
    #[must_use]
    pub const fn effective(self) -> Self {
        match self.0 {
            1 => Self::G,
            2 => Self::PG,
            _ => Self::PG_13,
        }
    }
}

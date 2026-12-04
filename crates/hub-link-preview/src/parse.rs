//! What a page says about itself: its Open Graph, Twitter and HTML head tags, or a known video
//! or music provider's oEmbed answer.
//!
//! Only bounded `<meta>` tags and the first `<title>` are read, from the page's valid UTF-8
//! prefix (a page cut at [`crate::PAGE_MAX_BYTES`] may end inside a character or a tag; a tag
//! the cut left open is skipped). Values are returned raw, entities decoded; the service cleans
//! them. oEmbed `html` is never read.

use url::Url;

use crate::fetch::MAX_URL_BYTES;

/// The most of one tag value kept, before cleaning.
const VALUE_MAX_BYTES: usize = 2 * 1024;
/// The longest `<meta>` tag read; a longer one is skipped.
const TAG_MAX_BYTES: usize = 2 * 1024;
/// The most `<meta` openings looked at in one page, read or skipped.
const MAX_META_TAGS: usize = 512;

/// A page's preview parts, as found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub site_name: Option<String>,
    /// An absolute http or https url without credentials.
    pub image_url: Option<String>,
}

/// The tags a preview reads, the first of each kept.
#[derive(Default)]
struct HeadTags {
    og_title: Option<String>,
    twitter_title: Option<String>,
    og_description: Option<String>,
    twitter_description: Option<String>,
    description: Option<String>,
    og_site_name: Option<String>,
    og_image_secure: Option<String>,
    og_image: Option<String>,
    twitter_image: Option<String>,
}

impl HeadTags {
    fn note(&mut self, key: &str, value: &str) {
        let slot = match key {
            "og:title" => &mut self.og_title,
            "twitter:title" => &mut self.twitter_title,
            "og:description" => &mut self.og_description,
            "twitter:description" => &mut self.twitter_description,
            "description" => &mut self.description,
            "og:site_name" => &mut self.og_site_name,
            "og:image:secure_url" => &mut self.og_image_secure,
            "og:image" | "og:image:url" => &mut self.og_image,
            "twitter:image" | "twitter:image:src" => &mut self.twitter_image,
            _ => return,
        };
        if slot.is_none() {
            let value = decode_entities(bounded(value));
            if !value.trim().is_empty() {
                *slot = Some(value);
            }
        }
    }
}

/// The preview parts of an HTML page (possibly only its first bytes) served from `base`: the
/// title from `og:title`, else `twitter:title`, else `<title>`; the description from
/// `og:description`, else `twitter:description`, else `<meta name="description">`; the site
/// name from `og:site_name`; the image from `og:image:secure_url`, `og:image` or
/// `twitter:image`, resolved against `base`.
#[must_use]
pub fn parse_page(bytes: &[u8], base: &Url) -> PageMetadata {
    let page = match std::str::from_utf8(bytes) {
        Ok(page) => page,
        Err(error) => bytes
            .get(..error.valid_up_to())
            .and_then(|valid| std::str::from_utf8(valid).ok())
            .unwrap_or_default(),
    };
    let lower = page.to_ascii_lowercase();
    let mut tags = HeadTags::default();
    for tag in meta_tags(page, &lower) {
        let attributes = attributes(tag);
        let key = attributes
            .iter()
            .find(|(name, _)| name == "property")
            .or_else(|| attributes.iter().find(|(name, _)| name == "name"))
            .map(|(_, value)| value.trim().to_ascii_lowercase());
        let content = attributes
            .iter()
            .find(|(name, _)| name == "content")
            .map(|(_, value)| *value);
        if let (Some(key), Some(content)) = (key, content) {
            tags.note(&key, content);
        }
    }
    let image_url = [tags.og_image_secure, tags.og_image, tags.twitter_image]
        .into_iter()
        .flatten()
        .find_map(|value| resolve_image(&value, base));
    PageMetadata {
        title: tags
            .og_title
            .or(tags.twitter_title)
            .or_else(|| title_element(page, &lower)),
        description: tags
            .og_description
            .or(tags.twitter_description)
            .or(tags.description),
        site_name: tags.og_site_name,
        image_url,
    }
}

/// The attribute text of each complete `<meta ...>` tag of `page` (`lower` is it lowercased),
/// without the `<meta` and the closing `>`.
fn meta_tags<'a>(page: &'a str, lower: &str) -> Vec<&'a str> {
    let mut tags = Vec::new();
    let mut cursor = 0;
    // Every opening counts, a skipped one too: a page of unclosed tags costs no more.
    for _ in 0..MAX_META_TAGS {
        let Some(offset) = lower.get(cursor..).and_then(|rest| rest.find("<meta")) else {
            break;
        };
        let start = cursor + offset + "<meta".len();
        cursor = start;
        let opens_tag = page
            .as_bytes()
            .get(start)
            .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'));
        if !opens_tag {
            continue;
        }
        let Some(window) = page.get(start..) else {
            break;
        };
        let Some(end) = tag_end(window) else {
            continue;
        };
        if let Some(tag) = window.get(..end) {
            tags.push(tag);
        }
        cursor = start + end + 1;
    }
    tags
}

/// Where `tag`'s closing `>` is, outside quotes, within [`TAG_MAX_BYTES`].
fn tag_end(tag: &str) -> Option<usize> {
    let mut quoted = None;
    for (index, byte) in tag.bytes().enumerate().take(TAG_MAX_BYTES) {
        match (quoted, byte) {
            (None, b'\'' | b'"') => quoted = Some(byte),
            (Some(quote), value) if quote == value => quoted = None,
            (None, b'>') => return Some(index),
            _ => {}
        }
    }
    None
}

/// A tag's attributes, each name lowercased, each value as written (quoted or not).
fn attributes(tag: &str) -> Vec<(String, &str)> {
    let bytes = tag.as_bytes();
    let mut attributes = Vec::new();
    let mut index = 0;
    let skip_space = |mut index: usize| {
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        index
    };
    while index < bytes.len() {
        while bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'/')
        {
            index += 1;
        }
        let name_start = index;
        while bytes
            .get(index)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'=' | b'/' | b'>'))
        {
            index += 1;
        }
        let name = tag
            .get(name_start..index)
            .unwrap_or_default()
            .to_ascii_lowercase();
        index = skip_space(index);
        if bytes.get(index) != Some(&b'=') {
            if name.is_empty() {
                // A stray character: step over it.
                index += 1;
            } else {
                attributes.push((name, ""));
            }
            continue;
        }
        index = skip_space(index + 1);
        let value = match bytes.get(index).copied() {
            Some(quote @ (b'"' | b'\'')) => {
                let start = index + 1;
                let end = tag
                    .get(start..)
                    .and_then(|rest| rest.find(char::from(quote)))
                    .map_or(bytes.len(), |offset| start + offset);
                index = end + 1;
                tag.get(start..end).unwrap_or_default()
            }
            _ => {
                let start = index;
                while bytes
                    .get(index)
                    .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                {
                    index += 1;
                }
                tag.get(start..index).unwrap_or_default()
            }
        };
        attributes.push((name, value));
    }
    attributes
}

/// The text of the page's first complete `<title>` element, entities decoded.
fn title_element(page: &str, lower: &str) -> Option<String> {
    let mut cursor = 0;
    let open = loop {
        let start = cursor + lower.get(cursor..)?.find("<title")? + "<title".len();
        let next = page.as_bytes().get(start)?;
        if next.is_ascii_whitespace() || *next == b'>' {
            break start;
        }
        cursor = start;
    };
    let text_start = open + lower.get(open..)?.find('>')? + 1;
    let text_end = text_start + lower.get(text_start..)?.find("</title")?;
    let text = decode_entities(bounded(page.get(text_start..text_end)?));
    (!text.trim().is_empty()).then_some(text)
}

/// `value`'s first [`VALUE_MAX_BYTES`], cut at a character boundary.
fn bounded(value: &str) -> &str {
    if value.len() <= VALUE_MAX_BYTES {
        return value;
    }
    let mut end = VALUE_MAX_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.get(..end).unwrap_or_default()
}

/// `value` with `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&nbsp;` and numeric `&#NN;` and
/// `&#xNN;` entities decoded, in one pass (`&amp;lt;` is `&lt;`). Anything else stays as
/// written.
#[must_use]
pub fn decode_entities(value: &str) -> String {
    let mut decoded = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        decoded.push_str(rest.get(..at).unwrap_or_default());
        let after = rest.get(at + 1..).unwrap_or_default();
        let entity = after
            .find(';')
            .filter(|end| *end <= 10)
            .and_then(|end| Some((entity_char(after.get(..end)?)?, end)));
        match entity {
            Some((character, end)) => {
                decoded.push(character);
                rest = after.get(end + 1..).unwrap_or_default();
            }
            None => {
                decoded.push('&');
                rest = after;
            }
        }
    }
    decoded.push_str(rest);
    decoded
}

fn entity_char(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) if hex.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
                    u32::from_str_radix(hex, 16).ok()?
                }
                Some(_) => return None,
                None if number.bytes().all(|byte| byte.is_ascii_digit()) => number.parse().ok()?,
                None => return None,
            };
            char::from_u32(code).filter(|character| *character != '\0')
        }
    }
}

/// `value` as an image url: resolved against `base` (a relative or `//` url), http or https,
/// with a host and no credentials, at most [`MAX_URL_BYTES`].
fn resolve_image(value: &str, base: &Url) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_URL_BYTES {
        return None;
    }
    let url = base.join(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.as_str().len() <= MAX_URL_BYTES)
        .then(|| url.into())
}

/// The oEmbed (or, for Streamable, API) url that describes `url`, when it is an https link to
/// one of the known providers on its default port: YouTube, Vimeo, SoundCloud, Spotify,
/// Dailymotion and Streamable.
#[must_use]
pub fn oembed_endpoint(url: &Url) -> Option<Url> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let endpoint = match url.host_str()? {
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "youtu.be" | "www.youtu.be" => {
            "https://www.youtube.com/oembed"
        }
        "vimeo.com" | "www.vimeo.com" => "https://vimeo.com/api/oembed.json",
        "soundcloud.com" | "www.soundcloud.com" => "https://soundcloud.com/oembed",
        "open.spotify.com" => "https://open.spotify.com/oembed",
        "dailymotion.com" | "www.dailymotion.com" | "dai.ly" => {
            "https://www.dailymotion.com/services/oembed"
        }
        "streamable.com" | "www.streamable.com" => {
            let id = url.path().trim_matches('/');
            if id.is_empty()
                || id.len() > 32
                || !id.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                return None;
            }
            return Url::parse(&format!("https://api.streamable.com/videos/{id}")).ok();
        }
        _ => return None,
    };
    let mut endpoint = Url::parse(endpoint).ok()?;
    endpoint
        .query_pairs_mut()
        .append_pair("url", url.as_str())
        .append_pair("format", "json");
    Some(endpoint)
}

/// The preview parts of an oEmbed answer fetched from `endpoint`: its `title`, its
/// `provider_name` as the site name, and its `thumbnail_url`. `None` when it is no JSON object
/// or names neither a title nor a thumbnail. Its `html` is never read.
#[must_use]
pub fn parse_oembed(bytes: &[u8], endpoint: &Url) -> Option<PageMetadata> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(bounded)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    };
    let metadata = PageMetadata {
        title: text("title"),
        description: None,
        site_name: text("provider_name"),
        image_url: value
            .get("thumbnail_url")
            .and_then(serde_json::Value::as_str)
            .and_then(|thumbnail| resolve_image(thumbnail, endpoint)),
    };
    (metadata.title.is_some() || metadata.image_url.is_some()).then_some(metadata)
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;

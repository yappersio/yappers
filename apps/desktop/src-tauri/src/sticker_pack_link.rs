//! Importing a sticker pack from a link: a GitHub repository (or a folder of
//! one) or a direct `https://…/pack.json`. The pack format is the one the
//! built-in packs use (`docs/design/sticker-packs.md`).
//!
//! The fetch runs here, never in the webview, so the CSP stays tight:
//! - only https, to the host the user typed, with no redirect followed (a
//!   redirect is refused, so it can never change the scheme or the host);
//! - only public addresses, through the same pinned resolver as link images;
//! - bounded: the manifest at [`PACK_MANIFEST_MAX_BYTES`], every image at
//!   [`PACK_IMAGE_MAX_BYTES`] before conversion, [`PACK_MAX_STICKERS`]
//!   stickers, and a timeout on every request; the renderer holds the whole
//!   pack to 30 MiB of converted stickers as it downloads;
//! - image paths are relative to the manifest and may not leave its folder
//!   (no `..`, no absolute paths, no URLs, no other host);
//! - every image goes through the sticker import pipeline
//!   ([`hub_app::import_sticker`]): the bounded decoder, then a canonical WebP.

use std::{net::IpAddr, sync::Arc, time::Duration};

use reqwest::{Client, Url, redirect};
use serde::Serialize;
use serde_json::Value;

/// The largest `pack.json` read.
pub(crate) const PACK_MANIFEST_MAX_BYTES: usize = 64 * 1024;
/// The largest image read, before it is converted.
pub(crate) const PACK_IMAGE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// The most stickers one pack lists.
pub(crate) const PACK_MAX_STICKERS: usize = 120;
/// The pack format this build reads.
pub(crate) const PACK_FORMAT_VERSION: u64 = 1;
/// One request's time bound.
const PACK_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const PACK_TEXT_BYTES: usize = 64;
const PACK_LINK_MAX_BYTES: usize = 2_048;

/// Why a pack link does not import, in words the UI shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum PackLinkError {
    #[error("the link is not a GitHub repository or an https pack.json")]
    InvalidLink,
    #[error("nothing was found at the link")]
    NotFound,
    #[error("the pack or one of its images is too large")]
    TooLarge,
    #[error("the file is not a sticker pack")]
    NotAPack,
    #[error("the pack needs a newer version of the app")]
    NewerVersion,
    #[error("the pack points outside itself or at something unsafe")]
    Unsafe,
    #[error("the host could not be reached")]
    Unavailable,
}

impl PackLinkError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InvalidLink => "sticker_pack_invalid_link",
            Self::NotFound => "sticker_pack_not_found",
            Self::TooLarge => "sticker_pack_too_large",
            Self::NotAPack => "sticker_pack_not_a_pack",
            Self::NewerVersion => "sticker_pack_newer_version",
            Self::Unsafe => "sticker_pack_unsafe",
            Self::Unavailable => "sticker_pack_unavailable",
        }
    }
}

/// The `pack.json` a link names: a GitHub repository URL (optionally with
/// `/tree/<ref>/<path>`) becomes its raw file on `raw.githubusercontent.com`
/// at that ref, or `HEAD`; an https URL ending in `/pack.json` is kept.
pub(crate) fn resolve_manifest_url(input: &str) -> Result<Url, PackLinkError> {
    let input = input.trim();
    if input.len() > PACK_LINK_MAX_BYTES {
        return Err(PackLinkError::InvalidLink);
    }
    let url = Url::parse(input).map_err(|_| PackLinkError::InvalidLink)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(PackLinkError::InvalidLink);
    }
    let host = url.host_str().ok_or(PackLinkError::InvalidLink)?;
    let segments: Vec<&str> = url
        .path_segments()
        .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
        .unwrap_or_default();
    if segments.iter().any(|segment| !safe_segment(segment)) {
        return Err(PackLinkError::Unsafe);
    }
    if host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com") {
        let (owner, repo, reference, folder) = match segments.as_slice() {
            [owner, repo] => (*owner, *repo, "HEAD", &[][..]),
            [owner, repo, "tree", reference, folder @ ..] => (*owner, *repo, *reference, folder),
            _ => return Err(PackLinkError::InvalidLink),
        };
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        let mut path = format!("https://raw.githubusercontent.com/{owner}/{repo}/{reference}");
        for segment in folder {
            path.push('/');
            path.push_str(segment);
        }
        if folder.last() != Some(&"pack.json") {
            path.push_str("/pack.json");
        }
        return Url::parse(&path).map_err(|_| PackLinkError::InvalidLink);
    }
    if segments.last() != Some(&"pack.json") {
        return Err(PackLinkError::InvalidLink);
    }
    Ok(url)
}

/// One path segment that stays where it is: no `.`/`..`, no separators or
/// percent-encoded tricks, no drive letters.
pub(crate) fn safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment.len() <= 255
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// The URL of image `file`, a path relative to the manifest that stays in
/// the manifest's folder and on its host.
pub(crate) fn resolve_file_url(manifest: &Url, file: &str) -> Result<Url, PackLinkError> {
    if file.is_empty()
        || file.len() > 255
        || file.starts_with('/')
        || file.contains('\\')
        || file.contains(':')
        || !file.split('/').all(safe_segment)
    {
        return Err(PackLinkError::Unsafe);
    }
    let resolved = manifest.join(file).map_err(|_| PackLinkError::Unsafe)?;
    let folder = manifest.join(".").map_err(|_| PackLinkError::Unsafe)?;
    if resolved.scheme() != "https"
        || resolved.host_str() != manifest.host_str()
        || resolved.port() != manifest.port()
        || !resolved.path().starts_with(folder.path())
    {
        return Err(PackLinkError::Unsafe);
    }
    Ok(resolved)
}

/// One sticker a linked pack lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackLinkSticker {
    pub(crate) file: String,
    pub(crate) title: String,
    pub(crate) emoji: Vec<String>,
}

/// A linked pack's manifest, as the preview shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackLinkManifest {
    pub(crate) id: String,
    /// The title by language tag; `en` at least, or the first one given.
    pub(crate) title: Vec<(String, String)>,
    pub(crate) author: String,
    pub(crate) license: String,
    pub(crate) cover: Option<String>,
    pub(crate) stickers: Vec<PackLinkSticker>,
}

fn text(value: Option<&Value>) -> Result<String, PackLinkError> {
    let text = value
        .and_then(Value::as_str)
        .ok_or(PackLinkError::NotAPack)?
        .trim();
    if text.is_empty() || text.len() > PACK_TEXT_BYTES || text.chars().any(char::is_control) {
        return Err(PackLinkError::NotAPack);
    }
    Ok(text.to_owned())
}

/// Reads a `pack.json`: version 1 (or none), the fields the format names,
/// unknown fields ignored, a newer version refused as such.
pub(crate) fn parse_manifest(bytes: &[u8]) -> Result<PackLinkManifest, PackLinkError> {
    if bytes.len() > PACK_MANIFEST_MAX_BYTES {
        return Err(PackLinkError::TooLarge);
    }
    let body: Value = serde_json::from_slice(bytes).map_err(|_| PackLinkError::NotAPack)?;
    let body = body.as_object().ok_or(PackLinkError::NotAPack)?;
    match body.get("version") {
        None => {}
        Some(version) => match version.as_u64() {
            Some(PACK_FORMAT_VERSION) => {}
            Some(newer) if newer > PACK_FORMAT_VERSION => return Err(PackLinkError::NewerVersion),
            _ => return Err(PackLinkError::NotAPack),
        },
    }
    let id = text(body.get("id"))?;
    let title = match body.get("title") {
        Some(Value::String(_)) => vec![("en".to_owned(), text(body.get("title"))?)],
        Some(Value::Object(map)) => {
            let mut titles = Vec::new();
            for (language, value) in map.iter().take(16) {
                if language.len() <= 16
                    && let Ok(value) = text(Some(value))
                {
                    titles.push((language.clone(), value));
                }
            }
            titles
        }
        _ => Vec::new(),
    };
    let author = text(body.get("author"))?;
    let license = text(body.get("license"))?;
    let stickers = body
        .get("stickers")
        .and_then(Value::as_array)
        .ok_or(PackLinkError::NotAPack)?;
    if stickers.is_empty() {
        return Err(PackLinkError::NotAPack);
    }
    if stickers.len() > PACK_MAX_STICKERS {
        return Err(PackLinkError::TooLarge);
    }
    let mut parsed = Vec::with_capacity(stickers.len());
    for sticker in stickers {
        let sticker = sticker.as_object().ok_or(PackLinkError::NotAPack)?;
        let file = sticker
            .get("file")
            .and_then(Value::as_str)
            .ok_or(PackLinkError::NotAPack)?;
        if parsed
            .iter()
            .any(|entry: &PackLinkSticker| entry.file == file)
        {
            return Err(PackLinkError::NotAPack);
        }
        let emoji = sticker
            .get("emoji")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .filter(|emoji| !emoji.is_empty() && emoji.len() <= 32)
                    .take(8)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        parsed.push(PackLinkSticker {
            file: file.to_owned(),
            title: text(sticker.get("title")).unwrap_or_default(),
            emoji,
        });
    }
    // The cover names one of the pack's own stickers, never an arbitrary string.
    let cover = body
        .get("cover")
        .and_then(Value::as_str)
        .filter(|cover| parsed.iter().any(|sticker| sticker.file == *cover))
        .map(str::to_owned);
    Ok(PackLinkManifest {
        id,
        title,
        author,
        license,
        cover,
        stickers: parsed,
    })
}

/// What the import dialog previews: the host it contacted and the manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackLinkPreview {
    pub(crate) host: String,
    pub(crate) manifest: PackLinkManifest,
}

/// Where a pack's bytes come from: the network, or a test's fake server.
pub(crate) trait PackSource {
    fn get(
        &self,
        url: &Url,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, PackLinkError>> + Send;
}

/// The network: https only, public addresses only, no redirects, bounded.
pub(crate) struct HttpsPackSource {
    client: Client,
}

impl HttpsPackSource {
    pub(crate) fn new() -> Result<Self, PackLinkError> {
        let tls =
            hub_net::endpoint::web_tls_client_config().map_err(|_| PackLinkError::Unavailable)?;
        let client = Client::builder()
            .tls_backend_preconfigured(tls)
            .dns_resolver(Arc::new(crate::link_image::AllowedAddressResolver {
                allowed: hub_net::is_public_address as fn(IpAddr) -> bool,
            }))
            .redirect(redirect::Policy::none())
            .timeout(PACK_REQUEST_TIMEOUT)
            .no_proxy()
            .referer(false)
            .user_agent("Mozilla/5.0 (compatible)")
            .https_only(true)
            .build()
            .map_err(|_| PackLinkError::Unavailable)?;
        Ok(Self { client })
    }
}

impl PackSource for HttpsPackSource {
    async fn get(&self, url: &Url, limit: usize) -> Result<Vec<u8>, PackLinkError> {
        let mut response = self
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(|_| PackLinkError::Unavailable)?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(PackLinkError::NotFound);
        }
        if status.is_redirection() {
            return Err(PackLinkError::Unsafe);
        }
        if !status.is_success() {
            return Err(PackLinkError::Unavailable);
        }
        if response
            .content_length()
            .is_some_and(|length| length > limit as u64)
        {
            return Err(PackLinkError::TooLarge);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| PackLinkError::Unavailable)?
        {
            if bytes.len() + chunk.len() > limit {
                return Err(PackLinkError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

/// Fetches and reads the manifest `link` names.
pub(crate) async fn fetch_manifest<S: PackSource>(
    source: &S,
    link: &str,
) -> Result<(Url, PackLinkManifest), PackLinkError> {
    let url = resolve_manifest_url(link)?;
    let bytes = source.get(&url, PACK_MANIFEST_MAX_BYTES).await?;
    Ok((url.clone(), parse_manifest(&bytes)?))
}

/// Fetches image `file` of the pack `link` names and converts it into a
/// canonical sticker. Blocking work (the decode and encode) runs on the
/// blocking pool.
pub(crate) async fn fetch_sticker<S: PackSource>(
    source: &S,
    link: &str,
    file: &str,
) -> Result<hub_app::ImportedSticker, PackLinkError> {
    let manifest = resolve_manifest_url(link)?;
    let url = resolve_file_url(&manifest, file)?;
    let bytes = source.get(&url, PACK_IMAGE_MAX_BYTES).await?;
    tokio::task::spawn_blocking(move || hub_app::import_sticker(&bytes, ""))
        .await
        .map_err(|_| PackLinkError::Unavailable)?
        .map_err(|error| match error {
            hub_app::StickerImportError::TooLarge => PackLinkError::TooLarge,
            hub_app::StickerImportError::Invalid | hub_app::StickerImportError::Animated => {
                PackLinkError::Unsafe
            }
        })
}

#[cfg(test)]
#[path = "sticker_pack_link_tests.rs"]
mod tests;

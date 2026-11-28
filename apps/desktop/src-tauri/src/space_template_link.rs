//! Fetch a shared Space template (`docs/space-templates.md`). The renderer
//! never contacts the network: this uses the sticker pack link fetcher's
//! https-only, public-address, no-redirect client, with a 20-second timeout
//! and the same 1 MiB bound as a local file.

use reqwest::Url;

use crate::sticker_pack_link::{HttpsPackSource, PackLinkError, PackSource};

pub(crate) const SPACE_TEMPLATE_MAX_BYTES: usize = 1024 * 1024;
const LINK_MAX_BYTES: usize = 2_048;
const DEFAULT_FILE: &str = "space-template.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SpaceTemplateLinkError {
    #[error("the link is not a GitHub path or an https JSON file")]
    InvalidLink,
    #[error("nothing was found at the link")]
    NotFound,
    #[error("the template is too large")]
    TooLarge,
    #[error("the link points outside itself or at something unsafe")]
    Unsafe,
    #[error("the host could not be reached")]
    Unavailable,
    #[error("the file is not UTF-8 JSON")]
    NotUtf8,
}

impl SpaceTemplateLinkError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InvalidLink => "space_template_link_invalid",
            Self::NotFound => "space_template_link_not_found",
            Self::TooLarge => "space_template_link_too_large",
            Self::Unsafe => "space_template_link_unsafe",
            Self::Unavailable => "space_template_link_offline",
            Self::NotUtf8 => "space_template_link_not_utf8",
        }
    }
}

impl From<PackLinkError> for SpaceTemplateLinkError {
    fn from(error: PackLinkError) -> Self {
        match error {
            PackLinkError::InvalidLink | PackLinkError::NotAPack | PackLinkError::NewerVersion => {
                Self::InvalidLink
            }
            PackLinkError::NotFound => Self::NotFound,
            PackLinkError::TooLarge => Self::TooLarge,
            PackLinkError::Unsafe => Self::Unsafe,
            PackLinkError::Unavailable => Self::Unavailable,
        }
    }
}

fn safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment.len() <= 255
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn file_or_default(segments: &[&str]) -> Option<String> {
    if segments.is_empty() {
        return Some(DEFAULT_FILE.to_owned());
    }
    if !segments.iter().all(|segment| safe_segment(segment)) {
        return None;
    }
    let last = segments.last()?;
    let mut path = segments.join("/");
    if !last.ends_with(".json") {
        path.push('/');
        path.push_str(DEFAULT_FILE);
    }
    Some(path)
}

/// The actual https URL a link names: a GitHub repository/folder/blob or a
/// direct JSON URL. No request is made here.
pub(crate) fn resolve_template_url(input: &str) -> Result<Url, SpaceTemplateLinkError> {
    let input = input.trim();
    if input.is_empty() || input.len() > LINK_MAX_BYTES {
        return Err(SpaceTemplateLinkError::InvalidLink);
    }
    if let Some(rest) = input.strip_prefix("github:") {
        let segments: Vec<&str> = rest
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() < 2 || !segments.iter().all(|segment| safe_segment(segment)) {
            return Err(SpaceTemplateLinkError::Unsafe);
        }
        let owner = segments[0];
        let repo = segments[1].strip_suffix(".git").unwrap_or(segments[1]);
        let path = file_or_default(&segments[2..]).ok_or(SpaceTemplateLinkError::Unsafe)?;
        return Url::parse(&format!(
            "https://raw.githubusercontent.com/{owner}/{repo}/HEAD/{path}"
        ))
        .map_err(|_| SpaceTemplateLinkError::InvalidLink);
    }

    if input
        .split(['?', '#'])
        .next()
        .unwrap_or(input)
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(SpaceTemplateLinkError::Unsafe);
    }
    let url = Url::parse(input).map_err(|_| SpaceTemplateLinkError::InvalidLink)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(SpaceTemplateLinkError::InvalidLink);
    }
    let host = url.host_str().ok_or(SpaceTemplateLinkError::InvalidLink)?;
    let segments: Vec<&str> = url
        .path_segments()
        .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
        .unwrap_or_default();
    if segments.iter().any(|segment| !safe_segment(segment)) {
        return Err(SpaceTemplateLinkError::Unsafe);
    }
    if host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com") {
        let (owner, repo, ref_name, path_segments) = match segments.as_slice() {
            [owner, repo] => (*owner, *repo, "HEAD", &[][..]),
            [owner, repo, "tree", ref_name, rest @ ..] => (*owner, *repo, *ref_name, rest),
            [owner, repo, "blob", ref_name, rest @ ..] => (*owner, *repo, *ref_name, rest),
            _ => return Err(SpaceTemplateLinkError::InvalidLink),
        };
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        let path = file_or_default(path_segments).ok_or(SpaceTemplateLinkError::Unsafe)?;
        return Url::parse(&format!(
            "https://raw.githubusercontent.com/{owner}/{repo}/{ref_name}/{path}"
        ))
        .map_err(|_| SpaceTemplateLinkError::InvalidLink);
    }
    if !segments
        .last()
        .is_some_and(|segment| segment.ends_with(".json"))
    {
        return Err(SpaceTemplateLinkError::InvalidLink);
    }
    Ok(url)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpaceTemplateLink {
    pub(crate) host: String,
    pub(crate) text: String,
}

/// Reads the template a link names, bounded and in UTF-8.
pub(crate) async fn fetch_template(
    link: &str,
) -> Result<SpaceTemplateLink, SpaceTemplateLinkError> {
    let url = resolve_template_url(link)?;
    let host = url.host_str().unwrap_or_default().to_owned();
    let source = HttpsPackSource::new()?;
    let bytes = source.get(&url, SPACE_TEMPLATE_MAX_BYTES).await?;
    let text = String::from_utf8(bytes).map_err(|_| SpaceTemplateLinkError::NotUtf8)?;
    Ok(SpaceTemplateLink { host, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_github_paths_and_direct_json() {
        assert_eq!(
            resolve_template_url("github:owner/repo").unwrap().as_str(),
            "https://raw.githubusercontent.com/owner/repo/HEAD/space-template.json"
        );
        assert_eq!(
            resolve_template_url("github:owner/repo/templates/book")
                .unwrap()
                .as_str(),
            "https://raw.githubusercontent.com/owner/repo/HEAD/templates/book/space-template.json"
        );
        assert_eq!(
            resolve_template_url("https://github.com/owner/repo/tree/main/templates/book")
                .unwrap()
                .as_str(),
            "https://raw.githubusercontent.com/owner/repo/main/templates/book/space-template.json"
        );
        assert_eq!(
            resolve_template_url("https://github.com/owner/repo/blob/main/templates/book.json")
                .unwrap()
                .as_str(),
            "https://raw.githubusercontent.com/owner/repo/main/templates/book.json"
        );
        assert_eq!(
            resolve_template_url("https://example.com/templates/book.json")
                .unwrap()
                .as_str(),
            "https://example.com/templates/book.json"
        );
    }

    #[test]
    fn refuses_other_schemes_hosts_and_paths() {
        for link in [
            "http://example.com/book.json",
            "https://example.com/book.txt",
            "https://user@example.com/book.json",
            "https://example.com/book.json?download=1",
            "github:owner",
            "github:../repo",
            "https://github.com/owner/repo/tree/main/../book",
        ] {
            assert!(resolve_template_url(link).is_err(), "{link}");
        }
    }
}

//! The one way a preview reaches the web: a GET to a checked address, under caps.
//!
//! - http and https only, with a host and no credentials, at most [`MAX_URL_BYTES`], on the
//!   default web ports only (none, 80 or 443), so the service is never a port scanner;
//! - only addresses `allowed` accepts ([`hub_net::is_public_address`] in production): an
//!   address in the url itself is checked, and a name resolves only to the addresses it accepts
//!   ([`AllowedAddressResolver`]), so the connection only ever goes to a checked address -- a
//!   name cannot resolve one way when checked and another when dialed;
//! - at most [`MAX_REDIRECTS`] redirects, every hop checked the same way;
//! - a connect timeout and a whole-request timeout ([`FetchConfig`]);
//! - an HTML page read to at most [`PAGE_MAX_BYTES`], its prefix kept past it (its head holds
//!   the tags a preview needs); an image at most [`IMAGE_MAX_BYTES`], refused past it, and a
//!   PNG, JPEG, GIF or WebP by its declared type and by its bytes; oEmbed JSON at most
//!   [`PAGE_MAX_BYTES`];
//! - no cookies, no proxy, no referrer, and a generic user agent.
//!
//! TLS verifies against the roots iroh trusts for its relays
//! (`hub_net::endpoint::web_tls_client_config`).

use std::{
    error::Error as StdError,
    future::Future,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::{
    Client, Response,
    dns::{Addrs, Name, Resolve, Resolving},
    header, redirect,
};
use url::Url;

/// The most of an HTML page (or an oEmbed answer) that is read.
pub const PAGE_MAX_BYTES: usize = 256 * 1024;
/// The largest image fetched.
pub const IMAGE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// The most redirects one fetch follows.
pub const MAX_REDIRECTS: usize = 3;
/// The longest url fetched, an image's or a redirect's included.
pub const MAX_URL_BYTES: usize = 4 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "Mozilla/5.0 (compatible)";
const PAGE_ACCEPT: &str =
    "text/html,application/xhtml+xml,image/png,image/jpeg,image/gif,image/webp";
const IMAGE_ACCEPT: &str = "image/png,image/jpeg,image/gif,image/webp";
const JSON_ACCEPT: &str = "application/json,text/json";
const HTML_TYPES: [&str; 2] = ["text/html", "application/xhtml+xml"];
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const JSON_TYPES: [&str; 2] = ["application/json", "text/json"];

/// Why nothing was fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("the url is not an http or https url with a host and no credentials")]
    InvalidUrl,
    #[error("the url leads to a private or special address")]
    PrivateAddress,
    #[error("the url redirects too often")]
    TooManyRedirects,
    #[error("the answer is too large")]
    TooLarge,
    #[error("the answer is not of a type fetched here")]
    UnsupportedType,
    #[error("the server did not answer with success")]
    HttpStatus,
    #[error("the url could not be fetched")]
    Unavailable,
}

impl FetchError {
    /// Whether the url itself was refused -- its form, its address or its redirects -- rather
    /// than the fetch failing.
    #[must_use]
    pub const fn is_refusal(self) -> bool {
        matches!(
            self,
            Self::InvalidUrl | Self::PrivateAddress | Self::TooManyRedirects
        )
    }
}

/// Where a fetcher may connect and how long it waits.
#[derive(Clone, Copy, Debug)]
pub struct FetchConfig {
    /// The addresses a fetch may reach.
    pub allowed: fn(IpAddr) -> bool,
    /// How long connecting to one address may take.
    pub connect_timeout: Duration,
    /// How long one whole fetch may take, redirects and body included.
    pub request_timeout: Duration,
    /// Whether a url may name a port other than 80 and 443; only a loopback test server's.
    pub any_port: bool,
}

impl FetchConfig {
    /// Public addresses only, 5 s to connect and 10 s for a whole fetch.
    #[must_use]
    pub const fn production() -> Self {
        Self {
            allowed: hub_net::is_public_address,
            connect_timeout: CONNECT_TIMEOUT,
            request_timeout: REQUEST_TIMEOUT,
            any_port: false,
        }
    }
}

/// A fetched page: the url it was finally served from, after redirects, and its body.
#[derive(Debug)]
pub struct Page {
    pub url: Url,
    pub body: PageBody,
}

/// What a page is.
#[derive(Debug, PartialEq, Eq)]
pub enum PageBody {
    /// An HTML or XHTML page, at most [`PAGE_MAX_BYTES`] of it.
    Html(Vec<u8>),
    /// The url is an image itself: its bytes, a PNG, JPEG, GIF or WebP.
    Image(Vec<u8>),
}

/// Fetches under the module doc's rules.
#[derive(Debug)]
pub struct SafeFetcher {
    client: Client,
    allowed: fn(IpAddr) -> bool,
    any_port: bool,
    request_timeout: Duration,
}

impl SafeFetcher {
    /// A fetcher with its own client and connection pool.
    pub fn new(config: FetchConfig) -> Result<Self, FetchError> {
        let tls =
            hub_net::endpoint::web_tls_client_config().map_err(|_| FetchError::Unavailable)?;
        let allowed = config.allowed;
        let any_port = config.any_port;
        let policy = redirect::Policy::custom(move |attempt| {
            // `previous` holds the original url and every hop followed so far.
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error(FetchError::TooManyRedirects);
            }
            match check_url(attempt.url(), allowed, any_port) {
                Ok(()) => attempt.follow(),
                Err(error) => attempt.error(error),
            }
        });
        let client = Client::builder()
            .tls_backend_preconfigured(tls)
            .dns_resolver(Arc::new(AllowedAddressResolver { allowed }))
            .redirect(policy)
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .no_proxy()
            .referer(false)
            .user_agent(USER_AGENT)
            .build()
            .map_err(|_| FetchError::Unavailable)?;
        Ok(Self {
            client,
            allowed,
            any_port,
            request_timeout: config.request_timeout,
        })
    }

    /// The page `url` names: an HTML page's first [`PAGE_MAX_BYTES`], or an image's bytes when
    /// the url is an image. Any other type is [`FetchError::UnsupportedType`].
    pub async fn fetch_page(&self, url: &str) -> Result<Page, FetchError> {
        self.within_deadline(async {
            let response = self.send(url, PAGE_ACCEPT).await?;
            let final_url = response.url().clone();
            let declared = declared_type(&response);
            let body = if HTML_TYPES.contains(&declared.as_str()) {
                PageBody::Html(read_prefix(response, PAGE_MAX_BYTES).await?)
            } else if IMAGE_TYPES.contains(&declared.as_str()) {
                PageBody::Image(read_image(response).await?)
            } else {
                return Err(FetchError::UnsupportedType);
            };
            Ok(Page {
                url: final_url,
                body,
            })
        })
        .await
    }

    /// The image `url` names: a PNG, JPEG, GIF or WebP of at most [`IMAGE_MAX_BYTES`].
    pub async fn fetch_image(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        self.within_deadline(async {
            let response = self.send(url, IMAGE_ACCEPT).await?;
            if !IMAGE_TYPES.contains(&declared_type(&response).as_str()) {
                return Err(FetchError::UnsupportedType);
            }
            read_image(response).await
        })
        .await
    }

    /// The JSON `url` answers with (an oEmbed provider's), at most [`PAGE_MAX_BYTES`].
    pub async fn fetch_json(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        self.within_deadline(async {
            let response = self.send(url, JSON_ACCEPT).await?;
            if !JSON_TYPES.contains(&declared_type(&response).as_str()) {
                return Err(FetchError::UnsupportedType);
            }
            read_capped(response, PAGE_MAX_BYTES).await
        })
        .await
    }

    /// `work` within the whole-request deadline, which also bounds reading the body.
    async fn within_deadline<T>(
        &self,
        work: impl Future<Output = Result<T, FetchError>>,
    ) -> Result<T, FetchError> {
        tokio::time::timeout(self.request_timeout, work)
            .await
            .map_err(|_| FetchError::Unavailable)?
    }

    /// The successful response to one checked GET of `url`, before its body.
    async fn send(&self, url: &str, accept: &'static str) -> Result<Response, FetchError> {
        if url.len() > MAX_URL_BYTES {
            return Err(FetchError::InvalidUrl);
        }
        let url = Url::parse(url).map_err(|_| FetchError::InvalidUrl)?;
        check_url(&url, self.allowed, self.any_port)?;
        let response = self
            .client
            .get(url)
            .header(header::ACCEPT, accept)
            .send()
            .await
            .map_err(request_error)?;
        if !response.status().is_success() {
            return Err(FetchError::HttpStatus);
        }
        Ok(response)
    }
}

/// The media type a response declares, lowercased, without its parameters.
fn declared_type(response: &Response) -> String {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// At most `limit` bytes of the body: a longer one keeps its first `limit` and is not read on.
async fn read_prefix(mut response: Response, limit: usize) -> Result<Vec<u8>, FetchError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        let room = limit.saturating_sub(bytes.len());
        if chunk.len() >= room {
            bytes.extend_from_slice(chunk.get(..room).unwrap_or_default());
            break;
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// The whole body, refused as [`FetchError::TooLarge`] when it declares or reaches more than
/// `limit` bytes; the read stops there.
async fn read_capped(mut response: Response, limit: usize) -> Result<Vec<u8>, FetchError> {
    let max = u64::try_from(limit).unwrap_or(u64::MAX);
    if response.content_length().is_some_and(|length| length > max) {
        return Err(FetchError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if bytes.len() + chunk.len() > limit {
            return Err(FetchError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// An image's bytes, at most [`IMAGE_MAX_BYTES`], that start as a PNG, JPEG, GIF or WebP.
async fn read_image(response: Response) -> Result<Vec<u8>, FetchError> {
    let bytes = read_capped(response, IMAGE_MAX_BYTES).await?;
    if !is_image(&bytes) {
        return Err(FetchError::UnsupportedType);
    }
    Ok(bytes)
}

/// Whether `bytes` start as a PNG, JPEG, GIF or WebP. The declared type may name another of
/// the four: the bytes are decoded by their own type and re-encoded anyway.
fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()))
}

/// Refuses a url that is not http or https, names no host, carries credentials, is longer
/// than [`MAX_URL_BYTES`], or names an address `allowed` refuses.
fn check_url(url: &Url, allowed: fn(IpAddr) -> bool, any_port: bool) -> Result<(), FetchError> {
    let web = matches!(url.scheme(), "http" | "https");
    // `Url::port` is `None` for the scheme's own default port.
    let web_port = any_port || url.port().is_none_or(|port| port == 80 || port == 443);
    if !web
        || !web_port
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > MAX_URL_BYTES
    {
        return Err(FetchError::InvalidUrl);
    }
    let host = url.host_str().ok_or(FetchError::InvalidUrl)?;
    // GIPHY bytes are loaded only by the picker's or a GIF card's own <img>; no preview
    // fetches one, on the url itself or a redirect.
    if host.eq_ignore_ascii_case("giphy.com") || host.to_ascii_lowercase().ends_with(".giphy.com") {
        return Err(FetchError::InvalidUrl);
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    match bare.parse::<IpAddr>() {
        Ok(address) if !allowed(address) => Err(FetchError::PrivateAddress),
        _ => Ok(()),
    }
}

/// Resolves a name to the addresses `allowed` accepts, refusing it when none is left.
#[derive(Clone, Copy, Debug)]
pub struct AllowedAddressResolver {
    pub allowed: fn(IpAddr) -> bool,
}

impl Resolve for AllowedAddressResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(resolve_allowed(name.as_str().to_owned(), self.allowed))
    }
}

async fn resolve_allowed(
    host: String,
    allowed: fn(IpAddr) -> bool,
) -> Result<Addrs, Box<dyn StdError + Send + Sync>> {
    let resolved = tokio::net::lookup_host((host.as_str(), 0)).await?;
    let addresses: Vec<SocketAddr> = resolved.filter(|address| allowed(address.ip())).collect();
    if addresses.is_empty() {
        return Err(Box::new(FetchError::PrivateAddress));
    }
    Ok(Box::new(addresses.into_iter()))
}

/// Our own refusal, when one stopped the request -- the resolver's or the redirect policy's --
/// else [`FetchError::Unavailable`].
fn request_error(error: reqwest::Error) -> FetchError {
    let mut source: Option<&(dyn StdError + 'static)> = Some(&error);
    while let Some(current) = source {
        if let Some(refusal) = current.downcast_ref::<FetchError>() {
            return *refusal;
        }
        source = current.source();
    }
    FetchError::Unavailable
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;

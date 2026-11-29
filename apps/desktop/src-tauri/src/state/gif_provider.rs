//! The user's own GIF provider key, and the GIPHY calls made with it.
//!
//! GIPHY refused a production key; the beta key cannot serve a public release,
//! so every account may keep its own key. The key is a secret: it lives only in
//! this account's data directory (`gif-provider-settings.json`), is never
//! exported with an account backup, is never written to a log, and is removed
//! with the rest of the account when the account is removed.
//!
//! The HTTP calls run here in Rust, not in the webview: the key never crosses
//! the IPC boundary after it is saved. The webview only asks for a page and
//! receives the same bounded GIF references a message would carry.

use std::{
    fmt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::giphy::{GIPHY_API_HOST, GiphyGifId, GiphyMediaKind, GiphyMediaUrl, GiphyTitle};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};

use super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};
use super::{DesktopState, DesktopStateError};

/// The settings file's name. Deliberately not one of the files a backup exports.
pub(crate) const GIF_PROVIDER_SETTINGS_FILE: &str = "gif-provider-settings.json";
/// The providers this build offers. A second provider is one entry here plus its
/// implementation in the frontend registry.
pub(crate) const GIF_PROVIDERS: [&str; 1] = ["giphy"];
/// The key's byte bound, more than any provider issues.
const API_KEY_MAX_BYTES: usize = 256;
/// One page of GIF results.
const PAGE_SIZE: u64 = 24;
/// The query's character bound, as the API takes it.
const MAX_QUERY_CHARS: usize = 100;
/// The API's answer may not exceed this before parsing.
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// The whole call's timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest a provider's `Retry-After` holds the picker back.
const MAX_RETRY_AFTER_SECS: u64 = 60 * 60;

/// The stored key file: one key per provider id.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GifProviderSettings {
    providers: std::collections::BTreeMap<String, GifProviderSecret>,
}

/// One provider's saved key. `Debug` never prints the key.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GifProviderSecret {
    api_key: String,
}

impl fmt::Debug for GifProviderSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GifProviderSecret")
            .field("apiKey", &"[REDACTED]")
            .finish()
    }
}

impl fmt::Debug for GifProviderSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let providers: Vec<_> = self
            .providers
            .iter()
            .map(|(provider, secret)| {
                (
                    provider.as_str(),
                    if secret.api_key.is_empty() {
                        "unset"
                    } else {
                        "set"
                    },
                )
            })
            .collect();
        formatter
            .debug_struct("GifProviderSettings")
            .field("providers", &providers)
            .finish()
    }
}

/// Which GIPHY endpoint a page asks.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GifPageMode {
    Search,
    Trending,
}

/// One page request from the picker.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GifPageRequest {
    provider: String,
    mode: GifPageMode,
    query: String,
    offset: u64,
    rating: String,
    locale: String,
}

/// One bounded GIF the picker may show.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GifItemDto {
    id: String,
    title: String,
    animated_url: String,
    still_url: String,
    width: u16,
    height: u16,
}

/// A page's outcome. `unavailable` also means no key is saved.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GifPageResponse {
    Ready {
        items: Vec<GifItemDto>,
        next_offset: Option<u64>,
    },
    Empty,
    Offline,
    Unavailable,
    RateLimited {
        retry_at_ms: u64,
    },
}

/// What one test call to the provider says about a candidate key.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GifKeyTestResponse {
    outcome: GifKeyOutcome,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GifKeyOutcome {
    Ok,
    Invalid,
    RateLimited,
    Offline,
    Unavailable,
}

fn provider_known(provider: &str) -> bool {
    GIF_PROVIDERS.contains(&provider)
}

fn normalized_key(key: &str) -> Result<String, DesktopStateError> {
    let key = key.trim();
    if key.is_empty() || key.len() > API_KEY_MAX_BYTES || key.chars().any(char::is_control) {
        return Err(DesktopStateError::GifProviderInvalid);
    }
    Ok(key.to_owned())
}

fn read_settings(path: &Path) -> Result<GifProviderSettings, DesktopStateError> {
    read_sealed_settings_file(path)
        .map(Option::unwrap_or_default)
        .map_err(|_| DesktopStateError::GifProviderUnavailable)
}

fn write_settings(path: &Path, settings: &GifProviderSettings) -> Result<(), DesktopStateError> {
    write_sealed_settings_file(path, settings)
        .map_err(|_| DesktopStateError::GifProviderUnavailable)
}

impl DesktopState {
    fn gif_provider_settings_path(&self) -> PathBuf {
        self.app.store().data_dir().join(GIF_PROVIDER_SETTINGS_FILE)
    }

    /// Saves this account's key for `provider`; an empty or unbounded key is refused.
    pub fn gif_provider_key_set(&self, provider: &str, key: &str) -> Result<(), DesktopStateError> {
        if !provider_known(provider) {
            return Err(DesktopStateError::GifProviderInvalid);
        }
        let key = normalized_key(key)?;
        let path = self.gif_provider_settings_path();
        let mut settings = read_settings(&path)?;
        settings
            .providers
            .insert(provider.to_owned(), GifProviderSecret { api_key: key });
        write_settings(&path, &settings)
    }

    /// Whether this account saved a key for `provider`.
    pub fn gif_provider_key_presence(&self, provider: &str) -> Result<bool, DesktopStateError> {
        if !provider_known(provider) {
            return Err(DesktopStateError::GifProviderInvalid);
        }
        let settings = read_settings(&self.gif_provider_settings_path())?;
        Ok(settings
            .providers
            .get(provider)
            .is_some_and(|secret| !secret.api_key.is_empty()))
    }

    /// Removes this account's saved key for `provider`.
    pub fn gif_provider_key_clear(&self, provider: &str) -> Result<(), DesktopStateError> {
        if !provider_known(provider) {
            return Err(DesktopStateError::GifProviderInvalid);
        }
        let path = self.gif_provider_settings_path();
        let mut settings = match read_settings(&path) {
            Ok(settings) => settings,
            Err(DesktopStateError::GifProviderUnavailable)
                if !path.try_exists().unwrap_or(true) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if settings.providers.remove(provider).is_none() {
            return Ok(());
        }
        write_settings(&path, &settings)
    }

    /// One trending or search page. No saved key makes no request at all.
    pub async fn gif_provider_page(
        &self,
        request: GifPageRequest,
    ) -> Result<GifPageResponse, DesktopStateError> {
        if !provider_known(&request.provider) {
            return Err(DesktopStateError::GifProviderInvalid);
        }
        let settings = read_settings(&self.gif_provider_settings_path())?;
        let Some(secret) = settings.providers.get(&request.provider) else {
            return Ok(GifPageResponse::Unavailable);
        };
        if secret.api_key.is_empty() {
            return Ok(GifPageResponse::Unavailable);
        }
        let rating = match request.rating.as_str() {
            "g" | "pg" | "pg-13" => request.rating,
            _ => return Err(DesktopStateError::GifProviderInvalid),
        };
        let query: String = request.query.chars().take(MAX_QUERY_CHARS).collect();
        let searching = request.mode == GifPageMode::Search && query.chars().count() >= 2;
        let offset = request.offset.to_string();
        let mut params = vec![
            ("api_key", secret.api_key.as_str()),
            ("limit", "24"),
            ("offset", offset.as_str()),
            ("rating", rating.as_str()),
        ];
        if searching {
            params.push(("q", query.as_str()));
        }
        let language = giphy_language(&request.locale);
        if let Some(language) = language {
            params.push(("lang", language));
        }
        let endpoint = if searching { "search" } else { "trending" };
        let Some(response) = giphy_get(endpoint, &params).await else {
            return Ok(GifPageResponse::Offline);
        };
        parse_page(response, request.offset).await
    }

    /// Sends one test search with `key`, without saving it.
    pub async fn gif_provider_key_test(
        &self,
        provider: &str,
        key: &str,
    ) -> Result<GifKeyTestResponse, DesktopStateError> {
        if !provider_known(provider) {
            return Err(DesktopStateError::GifProviderInvalid);
        }
        let key = normalized_key(key)?;
        let params = [
            ("api_key", key.as_str()),
            ("limit", "1"),
            ("offset", "0"),
            ("rating", "pg-13"),
        ];
        let Some(response) = giphy_get("trending", &params).await else {
            return Ok(GifKeyTestResponse {
                outcome: GifKeyOutcome::Offline,
            });
        };
        let outcome = match response.status() {
            StatusCode::OK => match read_json(response).await {
                Some(body) if body_status_ok(&body) => GifKeyOutcome::Ok,
                Some(_) => GifKeyOutcome::Unavailable,
                None => GifKeyOutcome::Unavailable,
            },
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::BAD_REQUEST => {
                GifKeyOutcome::Invalid
            }
            StatusCode::TOO_MANY_REQUESTS => GifKeyOutcome::RateLimited,
            status if status.is_server_error() => GifKeyOutcome::Offline,
            _ => GifKeyOutcome::Unavailable,
        };
        Ok(GifKeyTestResponse { outcome })
    }
}

fn giphy_language(locale: &str) -> Option<&'static str> {
    match locale.to_ascii_lowercase().split('-').next()? {
        "en" => Some("en"),
        "tr" => Some("tr"),
        "de" => Some("de"),
        "es" => Some("es"),
        "fr" => Some("fr"),
        "pt" => Some("pt"),
        _ => None,
    }
}

fn gif_client() -> Option<Client> {
    let tls = hub_net::endpoint::web_tls_client_config().ok()?;
    Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REQUEST_TIMEOUT)
        .no_proxy()
        .referer(false)
        .user_agent(concat!("Yappers/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()
}

async fn giphy_get(endpoint: &str, params: &[(&str, &str)]) -> Option<Response> {
    let mut url =
        reqwest::Url::parse(&format!("https://{GIPHY_API_HOST}/v1/gifs/{endpoint}")).ok()?;
    url.query_pairs_mut().extend_pairs(params);
    let response = gif_client()?.get(url).send().await.ok()?;
    Some(response)
}

/// The body as JSON, read a chunk at a time: one past [`MAX_RESPONSE_BYTES`] is dropped as soon as
/// it is, declared length or not.
async fn read_json(mut response: Response) -> Option<serde_json::Value> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

fn body_status_ok(body: &serde_json::Value) -> bool {
    body.get("meta")
        .and_then(|meta| meta.get("status"))
        .and_then(serde_json::Value::as_u64)
        == Some(200)
}

fn page_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

async fn parse_page(response: Response, offset: u64) -> Result<GifPageResponse, DesktopStateError> {
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
            .unwrap_or(60)
            .min(MAX_RETRY_AFTER_SECS);
        return Ok(GifPageResponse::RateLimited {
            retry_at_ms: page_now_ms().saturating_add(retry_after * 1_000),
        });
    }
    if response.status() == StatusCode::FORBIDDEN {
        return Ok(GifPageResponse::Unavailable);
    }
    if !response.status().is_success() {
        return Ok(if response.status().is_server_error() {
            GifPageResponse::Offline
        } else {
            GifPageResponse::Unavailable
        });
    }
    let Some(body) = read_json(response).await else {
        return Ok(GifPageResponse::Unavailable);
    };
    Ok(parse_page_body(&body, offset))
}

fn parse_page_body(body: &serde_json::Value, offset: u64) -> GifPageResponse {
    let status = body
        .get("meta")
        .and_then(|meta| meta.get("status"))
        .and_then(serde_json::Value::as_u64);
    let message = body
        .get("meta")
        .and_then(|meta| meta.get("msg"))
        .and_then(serde_json::Value::as_str);
    if status == Some(429) || message == Some("RATE_LIMIT_EXCEEDED") {
        return GifPageResponse::RateLimited {
            retry_at_ms: page_now_ms() + 60_000,
        };
    }
    let Some(data) = body.get("data").and_then(serde_json::Value::as_array) else {
        return GifPageResponse::Unavailable;
    };
    if status != Some(200) {
        return GifPageResponse::Unavailable;
    }
    let items: Vec<_> = data.iter().filter_map(parse_item).collect();
    if items.is_empty() && !data.is_empty() {
        return GifPageResponse::Unavailable;
    }
    if items.is_empty() {
        return GifPageResponse::Empty;
    }
    GifPageResponse::Ready {
        items,
        next_offset: (data.len() as u64 == PAGE_SIZE).then_some(offset + PAGE_SIZE),
    }
}

fn parse_item(value: &serde_json::Value) -> Option<GifItemDto> {
    let id = GiphyGifId::parse(value.get("id")?.as_str()?).ok()?;
    let title = GiphyTitle::sanitized(
        value
            .get("title")
            .and_then(|title| title.as_str())
            .unwrap_or(""),
    );
    let images = value.get("images")?.as_object()?;
    let animated = images.get("fixed_height")?.as_object()?;
    let still = images.get("fixed_height_still")?.as_object()?;
    let animated_url = GiphyMediaUrl::parse(animated.get("url")?.as_str()?).ok()?;
    animated_url.validate(GiphyMediaKind::Animated).ok()?;
    let still_url = GiphyMediaUrl::parse(still.get("url")?.as_str()?).ok()?;
    still_url.validate(GiphyMediaKind::Still).ok()?;
    let width = dimension(animated.get("width"))?;
    let height = dimension(animated.get("height"))?;
    Some(GifItemDto {
        id: id.as_str().to_owned(),
        title: title.as_str().to_owned(),
        animated_url: animated_url.as_str().to_owned(),
        still_url: still_url.as_str().to_owned(),
        width,
        height,
    })
}

fn dimension(value: Option<&serde_json::Value>) -> Option<u16> {
    let value = value?;
    let number = value
        .as_u64()
        .or_else(|| value.as_str()?.parse::<u64>().ok())?;
    (1..=u64::from(hub_core::giphy::GIPHY_GIF_DIMENSION_MAX))
        .contains(&number)
        .then_some(number as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::account_state_export::EXPORTED_NATIVE_SETTINGS_FILES;

    const SECRET: &str = "test-giphy-key-never-log-this";

    fn page_request(mode: GifPageMode, query: &str) -> GifPageRequest {
        GifPageRequest {
            provider: "giphy".to_owned(),
            mode,
            query: query.to_owned(),
            offset: 0,
            rating: "pg-13".to_owned(),
            locale: "en".to_owned(),
        }
    }

    fn item(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "title": "A waving crab",
            "images": {
                "fixed_height": {
                    "url": format!("https://media.giphy.com/media/{id}/giphy.gif?cid=tracking"),
                    "width": "480",
                    "height": "270"
                },
                "fixed_height_still": {
                    "url": format!("https://media.giphy.com/media/{id}/giphy_s.gif")
                }
            }
        })
    }

    #[tokio::test]
    async fn a_key_round_trips_in_this_accounts_settings_store() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        assert!(!state.gif_provider_key_presence("giphy").unwrap());
        state.gif_provider_key_set("giphy", SECRET).unwrap();
        assert!(state.gif_provider_key_presence("giphy").unwrap());
        let path = state.gif_provider_settings_path();
        assert!(path.exists());
        // The key is sealed at rest (ADR 0067): the file never holds it in clear.
        let raw = std::fs::read(&path).unwrap();
        assert!(
            !raw.windows(SECRET.len())
                .any(|window| window == SECRET.as_bytes())
        );
        let stored: GifProviderSettings = read_sealed_settings_file(&path).unwrap().unwrap();
        assert_eq!(stored.providers["giphy"].api_key, SECRET);
        state.gif_provider_key_clear("giphy").unwrap();
        assert!(!state.gif_provider_key_presence("giphy").unwrap());
        state.gif_provider_key_clear("giphy").unwrap();
    }

    #[tokio::test]
    async fn the_saved_key_is_never_printed_or_exported() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.gif_provider_key_set("giphy", SECRET).unwrap();
        let stored: GifProviderSettings =
            read_sealed_settings_file(&state.gif_provider_settings_path())
                .unwrap()
                .unwrap();
        let debug = format!("{stored:?}");
        assert!(!debug.contains(SECRET), "the key must not print");
        assert!(debug.contains("set"));
        let secret_debug = format!("{:?}", stored.providers["giphy"]);
        assert!(!secret_debug.contains(SECRET));
        assert!(secret_debug.contains("REDACTED"));
        assert!(
            !EXPORTED_NATIVE_SETTINGS_FILES
                .iter()
                .any(|(_, file)| *file == GIF_PROVIDER_SETTINGS_FILE)
        );
        assert!(
            !crate::state::account_state_import::FRONTEND_DOCUMENTS
                .contains(&"gif-provider-settings")
        );
    }

    #[tokio::test]
    async fn no_saved_key_makes_no_page_request() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        assert_eq!(
            state
                .gif_provider_page(page_request(GifPageMode::Trending, ""))
                .await
                .unwrap(),
            GifPageResponse::Unavailable
        );
    }

    #[tokio::test]
    async fn a_page_keeps_good_items_and_canonicalizes_their_urls() {
        let body = serde_json::json!({
            "meta": { "status": 200 },
            "data": [item("abc123"), { "id": "bad id" }]
        });
        let page = parse_page_body(&body, 0);
        let GifPageResponse::Ready { items, next_offset } = page else {
            panic!("a valid item must make a ready page");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].animated_url,
            "https://media.giphy.com/media/abc123/giphy.gif"
        );
        assert_eq!(
            items[0].still_url,
            "https://media.giphy.com/media/abc123/giphy_s.gif"
        );
        assert_eq!((items[0].width, items[0].height), (480, 270));
        assert_eq!(next_offset, None);
    }

    #[tokio::test]
    async fn malformed_only_and_rate_limited_pages_are_named() {
        let all_bad = serde_json::json!({
            "meta": { "status": 200 },
            "data": [{ "id": "bad id" }, { "id": "x" }]
        });
        assert_eq!(parse_page_body(&all_bad, 0), GifPageResponse::Unavailable);
        let limited = serde_json::json!({
            "meta": { "status": 429, "msg": "RATE_LIMIT_EXCEEDED" },
            "data": []
        });
        assert!(matches!(
            parse_page_body(&limited, 0),
            GifPageResponse::RateLimited { .. }
        ));
    }

    #[test]
    fn the_provider_and_language_lists_are_small_and_exact() {
        assert!(provider_known("giphy"));
        assert!(!provider_known("other"));
        assert_eq!(giphy_language("pt-BR"), Some("pt"));
        assert_eq!(giphy_language("ja"), None);
        assert!(normalized_key("  key  ").is_ok());
        assert!(normalized_key("   ").is_err());
        assert!(normalized_key(&"x".repeat(API_KEY_MAX_BYTES + 1)).is_err());
    }
    /// A response from a one-request plain HTTP server that writes `head`, then, when `chunk` is
    /// given, 128 copies of it with no closing chunk, and keeps the connection open: a body that
    /// never ends, yet one that a reader buffering it whole holds only a few megabytes of.
    async fn served(head: &'static [u8], chunk: Option<Vec<u8>>) -> Response {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = socket.read(&mut request).await;
            if socket.write_all(head).await.is_err() {
                return;
            }
            if let Some(chunk) = chunk {
                let mut framed = format!("{:x}\r\n", chunk.len()).into_bytes();
                framed.extend_from_slice(&chunk);
                framed.extend_from_slice(b"\r\n");
                for _ in 0..128 {
                    if socket.write_all(&framed).await.is_err() {
                        return;
                    }
                }
                // Neither the closing chunk nor a hang-up: only the reader ends it.
                let _ = socket.read(&mut request).await;
            }
        });
        gif_client()
            .unwrap()
            .get(format!("http://{address}/"))
            .send()
            .await
            .unwrap()
    }

    /// M20: a huge `Retry-After` neither overflows nor pushes the retry past a bound.
    #[tokio::test]
    async fn a_huge_retry_after_is_bounded_and_never_overflows() {
        let response = served(
            b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 18446744073709551615\r\n\
              Content-Length: 0\r\n\r\n",
            None,
        )
        .await;
        let before = page_now_ms();
        let GifPageResponse::RateLimited { retry_at_ms } = parse_page(response, 0).await.unwrap()
        else {
            panic!("a 429 is rate limited");
        };
        assert!(retry_at_ms >= before);
        assert!(retry_at_ms <= page_now_ms() + MAX_RETRY_AFTER_SECS * 1_000);
    }

    /// M20: a body without a length that never ends is cut at the bound, not read whole.
    #[tokio::test]
    async fn an_endless_chunked_body_is_cut_at_the_bound() {
        let response = served(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            Some(vec![b' '; 64 * 1024]),
        )
        .await;
        assert_eq!(response.content_length(), None);
        // Under the client's own request timeout, which would end a whole-body read too.
        const { assert!(REQUEST_TIMEOUT.as_secs() > 10) };
        let read = tokio::time::timeout(Duration::from_secs(10), read_json(response)).await;
        assert!(matches!(read, Ok(None)), "the read stops at the bound");
    }
}

//! The catalog's only network code: two small GETs on a user action and one
//! capped download. No prefetch, no cache, no renderer-supplied URL.

use std::time::Duration;

use reqwest::{Client, Response, Url};

use crate::signed_catalog::{self, MAX_SIGNATURE_BYTES};
use crate::webxdc_catalog::format::{
    self, CatalogApp, CatalogError, MAX_APP_BYTES, MAX_CATALOG_BYTES,
};

/// The catalog release location on our own domain; no renderer input can
/// change either URL.
pub(crate) const CATALOG_JSON_URL: &str = "https://yappers.io/yapps/catalog.json";
pub(crate) const CATALOG_SIG_URL: &str = "https://yappers.io/yapps/catalog.sig";

const CATALOG_HOSTS: &[&str] = &["yappers.io"];
/// The connect and idle-read bound. The catalog adds a total deadline on top;
/// the download does not, so a slow but progressing 10 MiB body can finish.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// A redirect is followed only within the allowlist. Each hop is checked
/// before it is requested, so a compromised redirect cannot leak a request to
/// an arbitrary host.
const MAX_REDIRECTS: usize = 5;

/// Whether `url`, on our own domain, answers 200 itself: one request, no redirect followed. The
/// site redirects the whole domain elsewhere until it is published, so a redirect (or any failure)
/// means "not there yet".
pub(crate) async fn answers_directly(url: &str) -> bool {
    let Ok(target) = Url::parse(url) else {
        return false;
    };
    if !catalog_host(&target) {
        return false;
    }
    let Ok(client) = catalog_client() else {
        return false;
    };
    match client.get(target).send().await {
        Ok(response) => {
            response.status() == reqwest::StatusCode::OK && catalog_host(response.url())
        }
        Err(_) => false,
    }
}

/// Fetch and verify the catalog. The pinned keys are checked before any socket
/// is opened, so an unconfigured build leaks nothing.
pub(crate) async fn fetch_catalog(
    min_generation: u64,
) -> Result<(format::VerifiedCatalog, String, String), CatalogError> {
    let keys = signed_catalog::pinned_keys();
    if keys.is_empty() {
        return Err(CatalogError::NotConfigured);
    }
    let client = catalog_client()?;
    // The site redirects the whole domain elsewhere until it is published: the catalog is then
    // simply not available yet, which is not a broken catalog.
    let bytes = get_bytes(
        &client,
        CATALOG_JSON_URL,
        MAX_CATALOG_BYTES,
        catalog_host,
        CatalogError::OversizeCatalog,
    )
    .await
    .map_err(|error| match error {
        CatalogError::WrongHost => CatalogError::Unavailable,
        other => other,
    })?;
    let signature = get_bytes(
        &client,
        CATALOG_SIG_URL,
        MAX_SIGNATURE_BYTES,
        catalog_host,
        CatalogError::OversizeSignature,
    )
    .await?;
    let verified = format::verify_catalog(&bytes, &signature, &keys, min_generation)?;
    let fingerprint = signed_catalog::fingerprint(&verified.key);
    Ok((verified, signed_catalog::sha256_hex(&bytes), fingerprint))
}

/// Download one app from the URL inside the signed entry, then require the
/// signed size and SHA-256. The bytes are returned only after both match.
pub(crate) async fn download_app(app: &CatalogApp) -> Result<Vec<u8>, CatalogError> {
    let client = download_client()?;
    let bytes = get_bytes(
        &client,
        &app.url,
        MAX_APP_BYTES as usize,
        format::is_release_asset,
        CatalogError::TooLarge,
    )
    .await?;
    check_download(&bytes, app)?;
    Ok(bytes)
}

/// Download a Yapp link's bundle under the catalog's asset rule, at most `cap` bytes.
pub(crate) async fn download_bounded(url: &str, cap: usize) -> Result<Vec<u8>, CatalogError> {
    get_bytes(
        &download_client()?,
        url,
        cap,
        format::is_release_asset,
        CatalogError::TooLarge,
    )
    .await
}

/// Download a small file (a Yapp link's update document) under the catalog's asset rule.
pub(crate) async fn download_small(url: &str, cap: usize) -> Result<Vec<u8>, CatalogError> {
    get_bytes(
        &catalog_client()?,
        url,
        cap,
        format::is_release_asset,
        CatalogError::OversizeCatalog,
    )
    .await
}

fn check_download(bytes: &[u8], app: &CatalogApp) -> Result<(), CatalogError> {
    if bytes.len() as u64 != app.size {
        return Err(CatalogError::SizeMismatch);
    }
    if signed_catalog::sha256_hex(bytes) != app.sha256 {
        return Err(CatalogError::HashMismatch);
    }
    Ok(())
}

/// The two small catalog files have a short total deadline.
fn catalog_client() -> Result<Client, CatalogError> {
    catalog_client_within(REQUEST_TIMEOUT)
}

/// The catalog client with `deadline` as its total bound; the product uses
/// `REQUEST_TIMEOUT`, the tests a short real-time one.
fn catalog_client_within(deadline: Duration) -> Result<Client, CatalogError> {
    client(Some(deadline), None)
}

/// The app body is capped at 10 MiB. Only the connect and each idle read are
/// bounded, so a slow link that keeps making progress can finish.
fn download_client() -> Result<Client, CatalogError> {
    download_client_idle(REQUEST_TIMEOUT)
}

/// The download client with `idle` as its per-read bound and no total one.
fn download_client_idle(idle: Duration) -> Result<Client, CatalogError> {
    client(None, Some(idle))
}

fn client(total: Option<Duration>, read: Option<Duration>) -> Result<Client, CatalogError> {
    let tls = hub_net::endpoint::web_tls_client_config().map_err(|_| CatalogError::Offline)?;
    let mut builder = Client::builder()
        .tls_backend_preconfigured(tls)
        .no_proxy()
        .connect_timeout(REQUEST_TIMEOUT)
        .user_agent(concat!("Yappers/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(total) = total {
        builder = builder.timeout(total);
    }
    if let Some(read) = read {
        builder = builder.read_timeout(read);
    }
    builder.build().map_err(|_| CatalogError::Offline)
}

fn catalog_host(url: &Url) -> bool {
    signed_catalog::is_https_on(url, CATALOG_HOSTS)
}

async fn get_bytes(
    client: &Client,
    url: &str,
    cap: usize,
    allow: fn(&Url) -> bool,
    over_cap: CatalogError,
) -> Result<Vec<u8>, CatalogError> {
    let mut current = Url::parse(url).map_err(|_| CatalogError::WrongHost)?;
    if !allow(&current) {
        return Err(CatalogError::WrongHost);
    }
    for _ in 0..=MAX_REDIRECTS {
        let response = client
            .get(current.clone())
            .send()
            .await
            .map_err(|_| CatalogError::Offline)?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok());
            current = checked_redirect(&current, location, allow)?;
            continue;
        }
        if !response.status().is_success() {
            return Err(CatalogError::Offline);
        }
        if !allow(response.url()) {
            return Err(CatalogError::WrongHost);
        }
        return read_bounded(response, cap, over_cap).await;
    }
    Err(CatalogError::Offline)
}

fn checked_redirect(
    current: &Url,
    location: Option<&str>,
    allow: fn(&Url) -> bool,
) -> Result<Url, CatalogError> {
    let next = current
        .join(location.ok_or(CatalogError::Offline)?)
        .map_err(|_| CatalogError::WrongHost)?;
    if !allow(&next) {
        return Err(CatalogError::WrongHost);
    }
    Ok(next)
}

/// Keep at most `cap` body bytes. A longer `Content-Length` is refused before
/// the body is read; a longer stream is refused on the chunk that crosses it.
async fn read_bounded(
    mut response: Response,
    cap: usize,
    over_cap: CatalogError,
) -> Result<Vec<u8>, CatalogError> {
    if response
        .content_length()
        .is_some_and(|length| length > cap as u64)
    {
        return Err(over_cap);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| CatalogError::Offline)? {
        if chunk.len() > cap.saturating_sub(bytes.len()) {
            return Err(over_cap);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::webxdc_catalog::format::Localized;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Run `build` while the proxy variables point at `proxy`, then restore
    /// them. Reqwest reads the environment when it builds the client.
    fn with_proxy_env<T>(proxy: &str, build: impl FnOnce() -> T) -> T {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let http = std::env::var_os("HTTP_PROXY");
        let https = std::env::var_os("HTTPS_PROXY");
        let no_proxy = std::env::var_os("NO_PROXY");
        unsafe {
            std::env::set_var("HTTP_PROXY", proxy);
            std::env::set_var("HTTPS_PROXY", proxy);
            std::env::set_var("NO_PROXY", "");
        }
        let value = build();
        unsafe {
            match http {
                Some(value) => std::env::set_var("HTTP_PROXY", value),
                None => std::env::remove_var("HTTP_PROXY"),
            }
            match https {
                Some(value) => std::env::set_var("HTTPS_PROXY", value),
                None => std::env::remove_var("HTTPS_PROXY"),
            }
            match no_proxy {
                Some(value) => std::env::set_var("NO_PROXY", value),
                None => std::env::remove_var("NO_PROXY"),
            }
        }
        value
    }

    fn app_with(sha256: String, size: u64) -> CatalogApp {
        CatalogApp {
            id: "org.yappers.checklist".to_owned(),
            name: Localized(std::collections::BTreeMap::from([
                ("en".to_owned(), "Checklist".to_owned()),
                ("tr".to_owned(), "Yapılacaklar".to_owned()),
            ])),
            description: Localized(std::collections::BTreeMap::from([
                ("en".to_owned(), "A shared list.".to_owned()),
                ("tr".to_owned(), "Ortak bir liste.".to_owned()),
            ])),
            icon: "https://yappers.io/yapps/icons/checklist.png".to_owned(),
            version: "1.0.0".to_owned(),
            url: "https://yappers.io/yapps/a.xdc".to_owned(),
            sha256,
            size,
            licence: "MIT".to_owned(),
            source: "https://github.com/yappersio/yappers-official-yapps".to_owned(),
            min_api: 1,
        }
    }

    #[test]
    fn the_catalog_lives_on_our_own_domain() {
        assert_eq!(CATALOG_JSON_URL, "https://yappers.io/yapps/catalog.json");
        assert_eq!(CATALOG_SIG_URL, "https://yappers.io/yapps/catalog.sig");
        assert!(catalog_host(&Url::parse(CATALOG_JSON_URL).unwrap()));
        assert!(catalog_host(&Url::parse(CATALOG_SIG_URL).unwrap()));
        assert!(!catalog_host(
            &Url::parse("https://raw.githubusercontent.com/yappers/yappers-apps/main/catalog.json")
                .unwrap()
        ));
    }

    #[test]
    fn a_download_must_match_the_signed_size_and_hash() {
        let bytes = b"xdc bytes";
        let good = app_with(signed_catalog::sha256_hex(bytes), bytes.len() as u64);
        assert_eq!(check_download(bytes, &good), Ok(()));

        let wrong_size = app_with(signed_catalog::sha256_hex(bytes), bytes.len() as u64 + 1);
        assert_eq!(
            check_download(bytes, &wrong_size),
            Err(CatalogError::SizeMismatch)
        );

        let wrong_hash = app_with("a".repeat(64), bytes.len() as u64);
        assert_eq!(
            check_download(bytes, &wrong_hash),
            Err(CatalogError::HashMismatch)
        );
    }

    #[test]
    fn a_redirect_is_checked_before_it_is_requested() {
        let github = Url::parse("https://yappers.io/yapps/a.xdc").unwrap();
        let relative =
            checked_redirect(&github, Some("/yapps/v2/b.xdc"), format::is_release_asset).unwrap();
        assert_eq!(relative.host_str(), Some("yappers.io"));
        assert_eq!(
            checked_redirect(
                &github,
                Some("https://objects.githubusercontent.com/x"),
                format::is_release_asset
            ),
            Err(CatalogError::WrongHost)
        );
        assert_eq!(
            checked_redirect(
                &github,
                Some("https://example.com/x"),
                format::is_release_asset
            ),
            Err(CatalogError::WrongHost)
        );
        assert_eq!(
            checked_redirect(&github, None, format::is_release_asset),
            Err(CatalogError::Offline)
        );
    }

    #[tokio::test]
    async fn the_catalog_client_does_not_use_an_environment_proxy() {
        let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_address = origin.local_addr().unwrap();
        let origin_task = tokio::spawn(async move {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut request = [0; 2048];
            let read = socket.read(&mut request).await.unwrap();
            assert!(read > 0, "the request must have a header");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        });

        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = proxy.local_addr().unwrap();
        let proxy_hit = Arc::new(AtomicBool::new(false));
        let proxy_flag = Arc::clone(&proxy_hit);
        let proxy_task = tokio::spawn(async move {
            let accepted = tokio::time::timeout(Duration::from_millis(500), proxy.accept()).await;
            if let Ok(Ok((mut socket, _))) = accepted {
                proxy_flag.store(true, Ordering::SeqCst);
                socket
                    .write_all(
                        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
            }
        });

        let client = with_proxy_env(&format!("http://{proxy_address}"), catalog_client).unwrap();
        let result = get_bytes(
            &client,
            &format!("http://{origin_address}/"),
            16,
            |_| true,
            CatalogError::TooLarge,
        )
        .await;
        assert_eq!(result, Ok(b"ok".to_vec()));
        assert!(
            !proxy_hit.load(Ordering::SeqCst),
            "the catalog client must not use an environment proxy"
        );
        origin_task.await.unwrap();
        proxy_task.await.unwrap();
    }

    /// The deadline tests run on real time with short bounds: a paused clock
    /// jumps past a bound while a real loopback socket is still connecting
    /// (seen on macOS), and then one test hung. The body below takes
    /// `TRICKLE_BYTES * TRICKLE_GAP` (2 s): four times the catalog bound, while
    /// each gap is a fifteenth of the download's idle-read bound.
    const TRICKLE_BYTES: usize = 20;
    const TRICKLE_GAP: Duration = Duration::from_millis(100);
    const SHORT_TOTAL: Duration = Duration::from_millis(500);
    const SHORT_IDLE: Duration = Duration::from_millis(1_500);
    /// A hard real-time limit, so neither test can hang a run.
    const HARD_LIMIT: Duration = Duration::from_secs(20);

    /// Serve one byte every `TRICKLE_GAP`, so the body outlasts a total
    /// deadline while every read is still prompt.
    async fn trickle_body(bytes: usize) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            let read = socket.read(&mut request).await.unwrap();
            assert!(read > 0, "the request must have a header");
            let headers =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {bytes}\r\nConnection: close\r\n\r\n");
            socket.write_all(headers.as_bytes()).await.unwrap();
            for _ in 0..bytes {
                tokio::time::sleep(TRICKLE_GAP).await;
                if socket.write_all(b"x").await.is_err() {
                    return;
                }
            }
        });
        (address, server)
    }

    #[tokio::test]
    async fn a_progressing_download_is_not_cut_off_by_a_total_deadline() {
        tokio::time::timeout(HARD_LIMIT, async {
            let (address, server) = trickle_body(TRICKLE_BYTES).await;
            let client = download_client_idle(SHORT_IDLE).unwrap();
            let started = std::time::Instant::now();
            let result = get_bytes(
                &client,
                &format!("http://{address}/"),
                64,
                |_| true,
                CatalogError::TooLarge,
            )
            .await;
            assert_eq!(result, Ok(vec![b'x'; TRICKLE_BYTES]));
            assert!(
                started.elapsed() > SHORT_IDLE,
                "the body must outlast one idle bound to prove no total deadline applies"
            );
            server.await.unwrap();
        })
        .await
        .expect("the download test must finish within its hard limit");
    }

    #[tokio::test]
    async fn the_catalog_client_keeps_its_total_deadline() {
        tokio::time::timeout(HARD_LIMIT, async {
            let (address, server) = trickle_body(TRICKLE_BYTES).await;
            let client = catalog_client_within(SHORT_TOTAL).unwrap();
            let result = get_bytes(
                &client,
                &format!("http://{address}/"),
                64,
                |_| true,
                CatalogError::TooLarge,
            )
            .await;
            assert_eq!(result, Err(CatalogError::Offline));
            server.await.unwrap();
        })
        .await
        .expect("the catalog test must finish within its hard limit");
    }

    /// Answer with a declared body length and no body; the client refuses on
    /// `Content-Length` alone.
    async fn content_length_only(
        length: usize,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            let read = socket.read(&mut request).await.unwrap();
            assert!(read > 0, "the request must have a header");
            let headers =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            socket.write_all(headers.as_bytes()).await.unwrap();
        });
        (address, server)
    }

    #[tokio::test]
    async fn a_catalog_or_signature_over_cap_is_not_an_app_too_large() {
        for (cap, over) in [
            (MAX_CATALOG_BYTES, CatalogError::OversizeCatalog),
            (MAX_SIGNATURE_BYTES, CatalogError::OversizeSignature),
        ] {
            let (address, server) = content_length_only(cap + 1).await;
            let client = catalog_client().unwrap();
            let result =
                get_bytes(&client, &format!("http://{address}/"), cap, |_| true, over).await;
            assert_eq!(result, Err(over));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_body_over_the_cap_is_refused_and_the_exact_cap_is_kept() {
        for (body, cap, expected) in [
            (
                "Content-Length: 9\r\nConnection: close\r\n\r\n123456789",
                8,
                Err(CatalogError::TooLarge),
            ),
            (
                "Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\n1234\r\n5\r\n56789\r\n0\r\n\r\n",
                8,
                Err(CatalogError::TooLarge),
            ),
            (
                "Content-Length: 8\r\nConnection: close\r\n\r\n12345678",
                8,
                Ok(b"12345678".to_vec()),
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 2048];
                let mut received = 0;
                while !request[..received].ends_with(b"\r\n\r\n") {
                    let read = socket.read(&mut request[received..]).await.unwrap();
                    assert!(read > 0, "request ended before its headers");
                    received += read;
                    assert!(
                        received < request.len(),
                        "request headers exceed fixture buffer"
                    );
                }
                socket
                    .write_all(format!("HTTP/1.1 200 OK\r\n{body}").as_bytes())
                    .await
                    .unwrap();
            });
            let response = reqwest::Client::builder()
                .tls_backend_preconfigured(
                    hub_net::endpoint::web_tls_client_config().expect("test TLS config"),
                )
                .no_proxy()
                .build()
                .unwrap()
                .get(format!("http://{address}"))
                .send()
                .await
                .unwrap();
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                read_bounded(response, cap, CatalogError::TooLarge),
            )
            .await
            .unwrap();
            assert_eq!(result, expected);
            tokio::time::timeout(std::time::Duration::from_secs(3), server)
                .await
                .unwrap()
                .unwrap();
        }
    }
}

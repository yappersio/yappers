//! The safe fetch against loopback servers (`crate::test_server`): the production address rule,
//! redirects, the caps, the type checks, the timeout and the request's own headers.

use std::{sync::atomic::Ordering, time::Instant};

use super::*;
use crate::test_server::{self, PNG_MAGIC};

fn fetcher() -> SafeFetcher {
    SafeFetcher::new(test_server::fetch_config()).unwrap()
}

#[test]
fn the_production_rule_refuses_every_special_address() {
    for address in [
        "127.0.0.1",
        "10.0.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "::1",
        "0.0.0.0",
        "100.64.0.1",
        "::ffff:127.0.0.1",
    ] {
        let address: IpAddr = address.parse().unwrap();
        assert!(!hub_net::is_public_address(address), "{address}");
    }
    assert!(hub_net::is_public_address("93.184.215.14".parse().unwrap()));
}

/// Nothing is dialed: a literal private address is refused before a connection, and a name
/// that resolves only to loopback leaves the resolver nothing to connect to.
#[tokio::test]
async fn a_production_fetcher_refuses_private_addresses_and_names_resolving_to_them() {
    let fetcher = SafeFetcher::new(FetchConfig::production()).unwrap();
    for url in [
        "http://127.0.0.1/",
        "http://10.0.0.1/",
        "http://192.168.1.1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://[::1]/",
        "http://0.0.0.0/",
        "http://100.64.0.1/",
        "http://[::ffff:127.0.0.1]/",
        "http://localhost:9/",
    ] {
        assert_eq!(
            fetcher.fetch_page(url).await.unwrap_err(),
            FetchError::PrivateAddress,
            "{url}"
        );
    }
}

#[tokio::test]
async fn other_schemes_and_credentials_are_refused() {
    let server = test_server::start().await;
    let fetcher = fetcher();
    for url in [
        "ftp://127.0.0.1/".to_owned(),
        "file:///etc/passwd".to_owned(),
        "javascript:alert(1)".to_owned(),
        format!("http://user:pass@{}/headers", server.address),
        format!("http://user@{}/headers", server.address),
        "not a url".to_owned(),
        format!("{}/{}", server.url(""), "a".repeat(MAX_URL_BYTES)),
        "https://media.giphy.com/media/abc/giphy.gif".to_owned(),
    ] {
        assert_eq!(
            fetcher.fetch_page(&url).await.unwrap_err(),
            FetchError::InvalidUrl,
            "{url}"
        );
    }
    for path in ["/to-ftp", "/to-credentials"] {
        assert_eq!(
            fetcher.fetch_page(&server.url(path)).await.unwrap_err(),
            FetchError::InvalidUrl,
            "{path}"
        );
    }
    assert_eq!(server.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_redirect_to_a_refused_address_is_refused_and_never_followed() {
    let server = test_server::start().await;
    let fetcher = fetcher();
    for path in ["/to-loopback-two", "/to-private"] {
        assert_eq!(
            fetcher.fetch_page(&server.url(path)).await.unwrap_err(),
            FetchError::PrivateAddress,
            "{path}"
        );
    }
    assert_eq!(server.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn three_redirects_are_followed_and_a_fourth_is_refused() {
    let server = test_server::start().await;
    let fetcher = fetcher();
    let page = fetcher
        .fetch_page(&server.url("/redirect/3"))
        .await
        .unwrap();
    assert_eq!(page.url.path(), "/redirect/0");
    assert_eq!(page.body, PageBody::Html(b"<title>end</title>".to_vec()));
    assert_eq!(
        fetcher
            .fetch_page(&server.url("/redirect/4"))
            .await
            .unwrap_err(),
        FetchError::TooManyRedirects
    );
}

/// The server answers `/headers` only for a request without a cookie or a referrer and with
/// the generic agent; a cookie set on the redirect before it is not sent back.
#[tokio::test]
async fn a_request_carries_no_cookie_or_referrer_and_the_generic_agent() {
    let server = test_server::start().await;
    let fetcher = fetcher();
    for path in ["/headers", "/set-cookie", "/redirect/0"] {
        assert!(
            matches!(
                fetcher.fetch_page(&server.url(path)).await,
                Ok(Page {
                    body: PageBody::Html(_),
                    ..
                })
            ),
            "{path}"
        );
    }
    // The cookie the redirect set is not sent on a later request either.
    assert!(fetcher.fetch_page(&server.url("/headers")).await.is_ok());
}

#[tokio::test]
async fn a_page_past_the_cap_keeps_its_prefix_and_its_head_tags() {
    let server = test_server::start().await;
    let page = fetcher()
        .fetch_page(&server.url("/big-page"))
        .await
        .unwrap();
    let PageBody::Html(bytes) = page.body else {
        panic!("a page");
    };
    assert_eq!(bytes.len(), PAGE_MAX_BYTES);
    let metadata = crate::parse::parse_page(&bytes, &page.url);
    assert_eq!(metadata.title.as_deref(), Some("Head"));
    assert_eq!(metadata.description, None);
}

#[tokio::test]
async fn an_image_past_the_cap_is_refused_declared_or_streamed() {
    let server = test_server::start().await;
    let fetcher = fetcher();
    assert_eq!(
        fetcher
            .fetch_image(&server.url("/big-image"))
            .await
            .unwrap_err(),
        FetchError::TooLarge
    );
    assert_eq!(
        fetcher
            .fetch_page(&server.url("/big-image"))
            .await
            .unwrap_err(),
        FetchError::TooLarge
    );
    let streaming = test_server::start_streaming_image().await;
    let url = format!("http://{streaming}/image.png");
    assert_eq!(
        fetcher.fetch_image(&url).await.unwrap_err(),
        FetchError::TooLarge
    );
    assert_eq!(
        fetcher.fetch_page(&url).await.unwrap_err(),
        FetchError::TooLarge
    );
}

#[tokio::test]
async fn only_html_and_real_images_are_taken() {
    let server = test_server::start().await;
    let fetcher = fetcher();
    for path in ["/fake-image", "/text"] {
        assert_eq!(
            fetcher.fetch_page(&server.url(path)).await.unwrap_err(),
            FetchError::UnsupportedType,
            "{path}"
        );
        assert_eq!(
            fetcher.fetch_image(&server.url(path)).await.unwrap_err(),
            FetchError::UnsupportedType,
            "{path}"
        );
    }
    // A page is no image, and no JSON.
    assert_eq!(
        fetcher
            .fetch_image(&server.url("/headers"))
            .await
            .unwrap_err(),
        FetchError::UnsupportedType
    );
    assert_eq!(
        fetcher
            .fetch_json(&server.url("/headers"))
            .await
            .unwrap_err(),
        FetchError::UnsupportedType
    );
    let image = fetcher
        .fetch_image(&server.url("/image.png"))
        .await
        .unwrap();
    assert!(image.starts_with(PNG_MAGIC));
    let page = fetcher
        .fetch_page(&server.url("/image.png"))
        .await
        .unwrap();
    assert_eq!(page.body, PageBody::Image(image));
    assert_eq!(
        fetcher
            .fetch_page(&server.url("/missing"))
            .await
            .unwrap_err(),
        FetchError::HttpStatus
    );
}

#[tokio::test]
async fn a_stalled_server_is_unavailable_within_the_timeout() {
    let (address, _announced) = test_server::start_stalled().await;
    let fetcher = SafeFetcher::new(FetchConfig {
        request_timeout: Duration::from_millis(500),
        ..test_server::fetch_config()
    })
    .unwrap();
    let started = Instant::now();
    assert_eq!(
        fetcher
            .fetch_page(&format!("http://{address}/"))
            .await
            .unwrap_err(),
        FetchError::Unavailable
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn only_the_four_image_types_are_sniffed() {
    assert!(is_image(PNG_MAGIC));
    assert!(is_image(&[0xFF, 0xD8, 0xFF, 0xE0]));
    assert!(is_image(b"GIF89a...."));
    assert!(is_image(b"RIFF\0\0\0\0WEBPVP8L"));
    assert!(!is_image(b"RIFF\0\0\0\0WAVEfmt "));
    assert!(!is_image(b"<svg xmlns='http://www.w3.org/2000/svg'/>"));
    assert!(!is_image(b""));
}

/// The service is never a port scanner: a url naming any port but 80 or 443 is refused before
/// anything is resolved or dialed.
#[tokio::test]
async fn a_production_fetcher_refuses_ports_other_than_the_web_ones() {
    let fetcher = SafeFetcher::new(FetchConfig::production()).unwrap();
    for url in [
        "http://example.com:8080/",
        "https://example.com:22/",
        "http://example.com:6379/",
        "https://example.com:9464/stats",
    ] {
        assert_eq!(
            fetcher.fetch_page(url).await.unwrap_err(),
            FetchError::InvalidUrl,
            "{url}"
        );
    }
}

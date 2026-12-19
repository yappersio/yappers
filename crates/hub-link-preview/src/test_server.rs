//! Loopback HTTP servers for this crate's tests: an axum server with the routes below, a raw
//! one that streams an image without a declared length, and one that never answers. The
//! fetchers here may reach `127.0.0.1` only ([`only_loopback_one`]), so a redirect to another
//! loopback or private address is refused as a public fetcher refuses every one of them.

use std::{
    io::Cursor,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::Path,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

use crate::fetch::{FetchConfig, IMAGE_MAX_BYTES};

pub(crate) const USER_AGENT: &[u8] = b"Mozilla/5.0 (compatible)";
pub(crate) const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

pub(crate) fn only_loopback_one(address: IpAddr) -> bool {
    address == IpAddr::V4(Ipv4Addr::LOCALHOST)
}

/// A fetcher config for the loopback servers, with short timeouts.
pub(crate) fn fetch_config() -> FetchConfig {
    FetchConfig {
        allowed: only_loopback_one,
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(3),
        any_port: true,
    }
}

/// A real PNG of `width` x `height` pixels.
pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

pub(crate) struct TestServer {
    pub(crate) address: SocketAddr,
    /// Requests `/hit` answered.
    pub(crate) hits: Arc<AtomicUsize>,
}

impl TestServer {
    pub(crate) fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
}

fn html(body: impl Into<String>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body.into(),
    )
        .into_response()
}

fn typed(content_type: &'static str, body: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

fn found(location: String) -> Response {
    (StatusCode::FOUND, [(header::LOCATION, location)]).into_response()
}

/// A page only when the request carries no cookie and no referrer and the generic agent.
async fn clean_headers(headers: HeaderMap) -> Response {
    let generic_agent = headers
        .get(header::USER_AGENT)
        .is_some_and(|agent| agent.as_bytes() == USER_AGENT);
    if headers.contains_key(header::COOKIE) || headers.contains_key(header::REFERER) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !generic_agent {
        return StatusCode::FORBIDDEN.into_response();
    }
    html("<title>clean</title>")
}

async fn redirect(Path(count): Path<u32>) -> Response {
    if count == 0 {
        html("<title>end</title>")
    } else {
        found(format!("/redirect/{}", count - 1))
    }
}

/// The routes: pages, images, a page with an image, redirect chains and redirects to refused
/// targets, a too-large page and image, bytes mislabelled as an image, and plain text.
pub(crate) async fn start() -> TestServer {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let port = address.port();
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&hits);
    let big_page = format!(
        "<html><head><meta property=\"og:title\" content=\"Head\">{}\
         <meta property=\"og:description\" content=\"Tail\"></head></html>",
        "x".repeat(300 * 1024)
    );
    let mut big_image = PNG_MAGIC.to_vec();
    big_image.resize(IMAGE_MAX_BYTES + 1024, 0);
    let router = Router::new()
        .route("/headers", get(clean_headers))
        .route(
            "/set-cookie",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [
                        (header::SET_COOKIE, "session=secret; Path=/"),
                        (header::LOCATION, "/headers"),
                    ],
                )
            }),
        )
        .route("/redirect/{count}", get(redirect))
        .route(
            "/to-loopback-two",
            get(move || async move { found(format!("http://127.0.0.2:{port}/hit")) }),
        )
        .route(
            "/to-private",
            get(move || async move { found(format!("http://10.0.0.1:{port}/hit")) }),
        )
        .route(
            "/to-ftp",
            get(move || async move { found(format!("ftp://127.0.0.1:{port}/hit")) }),
        )
        .route(
            "/to-credentials",
            get(move || async move { found(format!("http://user:pass@127.0.0.1:{port}/hit")) }),
        )
        .route(
            "/hit",
            get(move || async move {
                counted.fetch_add(1, Ordering::SeqCst);
                html("<title>hit</title>")
            }),
        )
        .route(
            "/big-page",
            get(move || {
                let page = big_page.clone();
                async move { html(page) }
            }),
        )
        .route(
            "/big-image",
            get(move || {
                let image = big_image.clone();
                async move { typed("image/png", image) }
            }),
        )
        .route(
            "/fake-image",
            get(|| async { typed("image/png", b"<html>not an image</html>".to_vec()) }),
        )
        .route(
            "/text",
            get(|| async { typed("text/plain", b"plain words".to_vec()) }),
        )
        .route(
            "/image.png",
            get(|| async { typed("image/png", png(64, 48)) }),
        )
        .route(
            "/page-with-image",
            get(|| async {
                html(
                    "<html><head><title>Fallback</title>\
                     <meta property=\"og:title\" content=\"Hello &amp; welcome\">\
                     <meta property=\"og:description\" content=\"A   page\">\
                     <meta property=\"og:image\" content=\"/image.png\">\
                     </head></html>",
                )
            }),
        )
        .route(
            "/page-with-broken-image",
            get(|| async {
                html(
                    "<html><head><meta property=\"og:title\" content=\"Text only\">\
                     <meta property=\"og:image\" content=\"/fake-image\"></head></html>",
                )
            }),
        )
        .route(
            "/empty",
            get(|| async { html("<html><body>nothing here</body></html>") }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    TestServer { address, hits }
}

/// Reads one request's head from `stream`.
async fn read_request(stream: &mut TcpStream) -> bool {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return false,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    }
    true
}

/// A server that answers every request with an image declared without a length, streaming
/// more than [`IMAGE_MAX_BYTES`] of it.
pub(crate) async fn start_streaming_image() -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                if !read_request(&mut stream).await {
                    return;
                }
                let head: &[u8] =
                    b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n";
                for part in [head, PNG_MAGIC] {
                    if stream.write_all(part).await.is_err() {
                        return;
                    }
                }
                let chunk = vec![0_u8; 64 * 1024];
                for _ in 0..(3 * IMAGE_MAX_BYTES / chunk.len()) {
                    if stream.write_all(&chunk).await.is_err() {
                        return;
                    }
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    address
}

/// A server that reads every request and never answers; each request read is announced.
pub(crate) async fn start_stalled() -> (SocketAddr, mpsc::UnboundedReceiver<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let (seen, announced) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((mut stream, _)) = listener.accept().await {
            if read_request(&mut stream).await {
                let _ = seen.send(());
            }
            held.push(stream);
        }
    });
    (address, announced)
}

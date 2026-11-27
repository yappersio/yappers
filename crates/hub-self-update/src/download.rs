//! HTTP client and bounded streaming downloads.
//!
//! TLS uses the same rustls `ring` provider and webpki roots as the rest of the
//! workspace's web clients. Nothing installs a process-wide provider, so the
//! client is handed a fully built configuration.

use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{MAX_BINARY_BYTES, UpdateError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// A reqwest client over the platform's web roots with `ring`.
pub(crate) fn client() -> Result<reqwest::Client, UpdateError> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|error| UpdateError::Tls(error.to_string()))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(concat!(
            "yappers-server-updater/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .map_err(UpdateError::Http)
}

/// Download a binary into `file`, hashing it for signature verification.
pub(crate) async fn download_binary(
    response: reqwest::Response,
    file: &mut std::fs::File,
    name: &str,
) -> Result<[u8; 32], UpdateError> {
    let mut hasher = Sha256::new();
    stream_bounded(response, MAX_BINARY_BYTES, name, |chunk| {
        hasher.update(chunk);
        file.write_all(chunk)
    })
    .await?;
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(&digest);
    Ok(bytes)
}

/// Read a small response body, refusing anything above `limit`.
pub(crate) async fn read_bounded(
    response: reqwest::Response,
    limit: u64,
    name: &str,
) -> Result<Vec<u8>, UpdateError> {
    let mut bytes = Vec::new();
    stream_bounded(response, limit, name, |chunk| {
        bytes.extend_from_slice(chunk);
        Ok(())
    })
    .await?;
    Ok(bytes)
}

async fn stream_bounded(
    mut response: reqwest::Response,
    limit: u64,
    name: &str,
    mut sink: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<u64, UpdateError> {
    if let Some(length) = response.content_length()
        && length > limit
    {
        return Err(UpdateError::AssetTooLarge {
            name: name.to_owned(),
            limit,
        });
    }
    let mut written = 0_u64;
    while let Some(chunk) = response.chunk().await? {
        written = written.saturating_add(chunk.len() as u64);
        if written > limit {
            return Err(UpdateError::AssetTooLarge {
                name: name.to_owned(),
                limit,
            });
        }
        sink(&chunk).map_err(UpdateError::Io)?;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn response(body: &'static str) -> reqwest::Response {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            let mut received = 0;
            while !request[..received].ends_with(b"\r\n\r\n") {
                let read = socket.read(&mut request[received..]).await.unwrap();
                assert!(read > 0, "request ended before its headers");
                received += read;
                assert!(received < request.len(), "request headers too large");
            }
            socket.write_all(body.as_bytes()).await.unwrap();
        });
        client()
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn size_bound_rejects_declared_and_streamed_overflow() {
        for (body, accepted) in [
            ("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n", false),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n1234\r\n5\r\n56789\r\n0\r\n\r\n",
                false,
            ),
            ("HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\n12345678", true),
        ] {
            let mut received = Vec::new();
            let result = read_bounded(response(body).await, 8, "test asset").await;
            assert_eq!(result.is_ok(), accepted, "{body:?}");
            if let Ok(bytes) = result {
                received = bytes;
            }
            assert_eq!(
                received,
                if accepted {
                    b"12345678".to_vec()
                } else {
                    Vec::new()
                }
            );
        }
    }
}

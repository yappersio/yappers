//! Enforce limits before allocating/retaining update package bytes.
// Recorded installers: 56,277,246 and 56,334,025 bytes
// (internal notes).
// 256 MiB gives about 4.7x headroom for platform differences and growth.
pub(super) const MAX_UPDATE_PACKAGE_BYTES: usize = 256 * 1024 * 1024;

pub(super) async fn read(
    mut response: reqwest::Response,
    cap: usize,
    mut progress: impl FnMut(usize, Option<u64>),
) -> Result<Vec<u8>, &'static str> {
    let total = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if total.is_some_and(|length| length > cap as u64) {
        return Err("update_invalid");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "update_offline")? {
        if chunk.len() > cap.saturating_sub(bytes.len()) {
            // Returning drops the response and cancels the transfer immediately.
            return Err("update_invalid");
        }
        bytes.extend_from_slice(&chunk);
        progress(bytes.len(), total);
        // Give the outer cancellation select a turn even when chunks are ready together.
        tokio::task::yield_now().await;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn rejects_oversized_headers_and_streams_and_accepts_exact_cap() {
        for (body, valid) in [
            ("Content-Length: 9\r\n\r\n", false), // Refuse without waiting for a body.
            ("Connection: close\r\n\r\n123456789", false),
            (
                "Transfer-Encoding: chunked\r\n\r\n4\r\n1234\r\n5\r\n56789\r\n0\r\n\r\n",
                false,
            ),
            ("Content-Length: 8\r\n\r\n12345678", true),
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
                if body == "Content-Length: 9\r\n\r\n" {
                    let mut end = [0; 1];
                    // A header-only rejection must close the connection, not await these bytes.
                    assert_eq!(socket.read(&mut end).await.unwrap(), 0);
                }
            });
            let response = reqwest::Client::builder()
                .tls_backend_preconfigured(hub_net::endpoint::web_tls_client_config().unwrap())
                .no_proxy()
                .build()
                .unwrap()
                .get(format!("http://{address}"))
                .send()
                .await
                .unwrap();
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                read(response, 8, |downloaded, _| assert!(downloaded <= 8)),
            )
            .await
            .unwrap();
            assert_eq!(result.is_ok(), valid);
            if valid {
                assert_eq!(result.unwrap(), b"12345678");
            }
            tokio::time::timeout(std::time::Duration::from_secs(3), server)
                .await
                .unwrap()
                .unwrap();
        }
    }
}

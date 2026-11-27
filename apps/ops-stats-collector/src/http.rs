//! Loopback-only HTTP fetches for the local stats sources.

/// Largest accepted local stats body; the stock Prometheus text is far smaller.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Fetches one local URL body. Only `http://` loopback URLs are accepted.
pub async fn get(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let parsed = url::Url::parse(url).map_err(|_| format!("{url}: invalid URL"))?;
    let host = parsed.host_str().unwrap_or("");
    if host != "127.0.0.1" && host != "::1" && host != "localhost" {
        return Err(format!("{url}: only a loopback URL is allowed"));
    }
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_BODY_BYTES as u64)
    {
        return Err(format!("{url}: body exceeds {MAX_BODY_BYTES} bytes"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("{url}: {error}"))?
    {
        if body
            .len()
            .checked_add(chunk.len())
            .is_none_or(|length| length > MAX_BODY_BYTES)
        {
            return Err(format!("{url}: body exceeds {MAX_BODY_BYTES} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| format!("{url}: body is not UTF-8"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[tokio::test]
    async fn public_urls_are_refused_before_any_request() {
        let client = reqwest::Client::new();
        assert!(
            get(&client, "http://10.0.0.1:9090/metrics")
                .await
                .unwrap_err()
                .contains("loopback")
        );
    }
}

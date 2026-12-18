//! Loopback-only HTTP fetches for the local stats sources.

/// Largest accepted local stats body; the stock Prometheus text is far smaller.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Checks that `url` is a plain `http://` URL on a loopback host: an IPv4 or IPv6 loopback
/// address, or `localhost`.
fn loopback_url(url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url).map_err(|_| format!("{url}: invalid URL"))?;
    if parsed.scheme() != "http" {
        return Err(format!("{url}: only an http:// loopback URL is allowed"));
    }
    let loopback = match parsed.host() {
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    };
    if !loopback {
        return Err(format!("{url}: only a loopback URL is allowed"));
    }
    Ok(())
}

/// Fetches one local URL body. Only `http://` loopback URLs are accepted.
pub async fn get(client: &reqwest::Client, url: &str) -> Result<String, String> {
    loopback_url(url)?;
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
        let client = crate::scrape_client().unwrap();
        assert!(
            get(&client, "http://10.0.0.1:9090/metrics")
                .await
                .unwrap_err()
                .contains("loopback")
        );
    }

    #[test]
    fn only_http_loopback_urls_pass() {
        assert!(loopback_url("http://127.0.0.1:9090/metrics").is_ok());
        assert!(loopback_url("http://[::1]:9090/metrics").is_ok());
        assert!(loopback_url("http://localhost:9090/metrics").is_ok());
        assert!(loopback_url("https://127.0.0.1:9090/metrics").is_err());
        assert!(loopback_url("file:///etc/passwd").is_err());
        assert!(loopback_url("http://10.0.0.1:9090/metrics").is_err());
        assert!(loopback_url("http://localhost.example.com/metrics").is_err());
    }
}

//! Loopback-only HTTP fetches for the local stats sources.

/// Fetches one local URL body. Only `http://` loopback URLs are accepted.
pub async fn get(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let parsed = url::Url::parse(url).map_err(|_| format!("{url}: invalid URL"))?;
    let host = parsed.host_str().unwrap_or("");
    if host != "127.0.0.1" && host != "::1" && host != "localhost" {
        return Err(format!("{url}: only a loopback URL is allowed"));
    }
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status()));
    }
    response
        .text()
        .await
        .map_err(|error| format!("{url}: {error}"))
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

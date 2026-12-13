//! Whether the yappers.io video wrapper page is really there. On macOS the app's own origin gives
//! YouTube no usable Referer, so YouTube plays inside an https wrapper page on our domain; until
//! that page is published the domain redirects elsewhere and the player must open the browser
//! instead. The bridge coalesces requests and retries failures. Never follow redirects.
//! Nothing here creates a webview: the wrapper is an ordinary iframe in the page.

/// The isolated player resolves the name itself, so this rejects private or
/// mixed answers at admission time, without promising DNS pinning in WebKit.
/// The trusted pane passes a host only after video consent. Never accept a URL.
#[tauri::command]
pub async fn link_video_public_host(host: String) -> bool {
    if host.len() > 253
        || !host.contains('.')
        || host.parse::<std::net::IpAddr>().is_ok()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return false;
    }
    let Ok(Ok(addresses)) = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((host.as_str(), 443)),
    )
    .await
    else {
        return false;
    };
    public_only(addresses.map(|address| address.ip()))
}

fn public_only(mut addresses: impl Iterator<Item = std::net::IpAddr>) -> bool {
    addresses.next().is_some_and(hub_net::is_public_address)
        && addresses.all(hub_net::is_public_address)
}

/// The wrapper page, on the catalog's own host.
const WRAPPER_URL: &str = "https://yappers.io/embed/video/";

/// Whether the wrapper answers 200 on our own host (not a redirect).
#[tauri::command]
pub async fn link_video_wrapper_available() -> bool {
    crate::webxdc_catalog::answers_directly(WRAPPER_URL).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_empty_and_mixed_dns_answers() {
        let public = std::net::IpAddr::from([93, 184, 215, 14]);
        let private = std::net::IpAddr::from([10, 0, 0, 1]);
        assert!(public_only([public].into_iter()));
        assert!(!public_only([public, private].into_iter()));
        assert!(!public_only(std::iter::empty()));
    }
}

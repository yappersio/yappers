//! The community list's only network code: two small plain GETs of fixed
//! files in the public releases repository. No query, cookie, referer, proxy
//! or redirect; bounded reads; nothing the renderer supplies reaches a URL.

use std::time::Duration;

use reqwest::{Client, Response, Url};

use crate::community_catalog::format::{CommunityCatalogError, MAX_CATALOG_BYTES};
use crate::signed_catalog::{MAX_SIGNATURE_BYTES, is_https_on};

/// The one place the list lives: a folder of the public `yappersio/yappers-releases`
/// repository, served raw by GitHub. `catalog.json` and `catalog.sig` sit in it.
pub(crate) const COMMUNITY_CATALOG_BASE: &str =
    "https://raw.githubusercontent.com/yappersio/yappers-releases/main/community/";
const CATALOG_FILE: &str = "catalog.json";
const SIGNATURE_FILE: &str = "catalog.sig";
const CATALOG_HOSTS: &[&str] = &["raw.githubusercontent.com"];

/// Connect and idle-read bound, and the whole fetch's deadline.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const FETCH_TIMEOUT: Duration = Duration::from_secs(40);

/// Where the two files come from: the network, or a test's fake.
pub(crate) trait CommunityCatalogSource {
    fn get(
        &self,
        url: &Url,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, CommunityCatalogError>> + Send;
}

/// The two fixed URLs.
pub(crate) fn catalog_urls() -> (Url, Url) {
    let base = Url::parse(COMMUNITY_CATALOG_BASE).expect("the community catalog base is a URL");
    (
        base.join(CATALOG_FILE).expect("a file below the base"),
        base.join(SIGNATURE_FILE).expect("a file below the base"),
    )
}

fn is_catalog_url(url: &Url) -> bool {
    let (catalog, signature) = catalog_urls();
    is_https_on(url, CATALOG_HOSTS) && (url == &catalog || url == &signature)
}

/// Both files, each within its bound, inside one deadline.
pub(crate) async fn fetch_files<S: CommunityCatalogSource>(
    source: &S,
) -> Result<(Vec<u8>, Vec<u8>), CommunityCatalogError> {
    let (catalog, signature) = catalog_urls();
    tokio::time::timeout(FETCH_TIMEOUT, async {
        let bytes = source.get(&catalog, MAX_CATALOG_BYTES).await?;
        let signature = source.get(&signature, MAX_SIGNATURE_BYTES).await?;
        Ok((bytes, signature))
    })
    .await
    .map_err(|_| CommunityCatalogError::Offline)?
}

/// The network: https to the fixed host only, bounded.
pub(crate) struct HttpsCommunitySource {
    client: Client,
}

impl HttpsCommunitySource {
    pub(crate) fn new() -> Result<Self, CommunityCatalogError> {
        let tls = hub_net::endpoint::web_tls_client_config()
            .map_err(|_| CommunityCatalogError::Offline)?;
        let client = Client::builder()
            .tls_backend_preconfigured(tls)
            .no_proxy()
            .connect_timeout(REQUEST_TIMEOUT)
            .read_timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("Yappers/", env!("CARGO_PKG_VERSION")))
            .referer(false)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| CommunityCatalogError::Offline)?;
        Ok(Self { client })
    }
}

impl CommunityCatalogSource for HttpsCommunitySource {
    async fn get(&self, url: &Url, limit: usize) -> Result<Vec<u8>, CommunityCatalogError> {
        if !is_catalog_url(url) {
            return Err(CommunityCatalogError::Offline);
        }
        let response = self
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(|_| CommunityCatalogError::Offline)?;
        if !response.status().is_success() {
            return Err(CommunityCatalogError::Offline);
        }
        read_bounded(response, limit).await
    }
}

async fn read_bounded(
    mut response: Response,
    cap: usize,
) -> Result<Vec<u8>, CommunityCatalogError> {
    if response
        .content_length()
        .is_some_and(|length| length > cap as u64)
    {
        return Err(CommunityCatalogError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| CommunityCatalogError::Offline)?
    {
        if chunk.len() > cap.saturating_sub(bytes.len()) {
            return Err(CommunityCatalogError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_fixed_files_are_ever_requested() {
        let (catalog, signature) = catalog_urls();
        assert_eq!(
            catalog.as_str(),
            "https://raw.githubusercontent.com/yappersio/yappers-releases/main/community/catalog.json"
        );
        assert!(is_catalog_url(&catalog));
        assert!(is_catalog_url(&signature));
        for other in [
            "https://raw.githubusercontent.com/yappersio/yappers-releases/main/community/other.json",
            "http://raw.githubusercontent.com/yappersio/yappers-releases/main/community/catalog.json",
            "https://example.org/community/catalog.json",
            "https://raw.githubusercontent.com/yappersio/yappers-releases/main/community/catalog.json?x=1",
        ] {
            assert!(!is_catalog_url(&Url::parse(other).unwrap()), "{other}");
        }
    }
}

//! The sticker catalog's only network code: two small GETs on a person's
//! action, plus the files of one chosen pack. No prefetch, no cache, no
//! renderer-supplied URL. Plain GETs carry no query, cookie or referer.

use std::time::Duration;

use ed25519_dalek::VerifyingKey;
use reqwest::{Client, Response, Url};

use crate::signed_catalog::{MAX_SIGNATURE_BYTES, sha256_hex};
use crate::sticker_catalog::format::{
    self, CatalogPack, CatalogSticker, DownloadedFile, MAX_CATALOG_BYTES, StickerCatalogError,
    VerifiedCatalog, check_file, is_catalog_asset,
};

/// The catalog on our own domain; no renderer input can change either URL.
pub(crate) const CATALOG_JSON_URL: &str = "https://yappers.io/stickers/catalog.json";
pub(crate) const CATALOG_SIG_URL: &str = "https://yappers.io/stickers/catalog.sig";

/// The connect and idle-read bound. The two catalog GETs add a total deadline
/// on top; a pack file is allowed to keep making progress as long as no read
/// stalls.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The two small catalog files must both finish within this.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(45);

/// Where a catalog or pack file comes from: the network, or a test's fake.
pub(crate) trait StickerCatalogSource {
    fn get(
        &self,
        url: &Url,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, StickerCatalogError>> + Send;
}

/// The network: https on our own domain, no proxy, no redirect, bounded.
pub(crate) struct HttpsStickerSource {
    client: Client,
}

impl HttpsStickerSource {
    pub(crate) fn new() -> Result<Self, StickerCatalogError> {
        let tls =
            hub_net::endpoint::web_tls_client_config().map_err(|_| StickerCatalogError::Offline)?;
        let client = Client::builder()
            .tls_backend_preconfigured(tls)
            .no_proxy()
            .connect_timeout(REQUEST_TIMEOUT)
            .read_timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("Yappers/", env!("CARGO_PKG_VERSION")))
            .referer(false)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| StickerCatalogError::Offline)?;
        Ok(Self { client })
    }
}

impl StickerCatalogSource for HttpsStickerSource {
    async fn get(&self, url: &Url, limit: usize) -> Result<Vec<u8>, StickerCatalogError> {
        if !is_catalog_asset(url) {
            return Err(StickerCatalogError::InvalidJson);
        }
        let response = self
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(|_| StickerCatalogError::Offline)?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(StickerCatalogError::NotPublished);
        }
        if response.status().is_redirection() || !response.status().is_success() {
            return Err(StickerCatalogError::Offline);
        }
        read_bounded(response, limit).await
    }
}

/// Fetch and verify the catalog. An unconfirmed account returns before a
/// request is even constructed, so a test's source records no call.
pub(crate) async fn load_catalog<S: StickerCatalogSource>(
    source: &S,
    confirmed: bool,
    min_generation: u64,
) -> Result<(VerifiedCatalog, String, String), StickerCatalogError> {
    load_catalog_with_keys(
        source,
        confirmed,
        min_generation,
        &crate::signed_catalog::pinned_keys(),
    )
    .await
}

/// The same load with explicit keys, so a test can sign its fixture.
pub(crate) async fn load_catalog_with_keys<S: StickerCatalogSource>(
    source: &S,
    confirmed: bool,
    min_generation: u64,
    keys: &[VerifyingKey],
) -> Result<(VerifiedCatalog, String, String), StickerCatalogError> {
    if !confirmed {
        return Err(StickerCatalogError::PrivacyRequired);
    }
    fetch_catalog(source, min_generation, keys).await
}

async fn fetch_catalog<S: StickerCatalogSource>(
    source: &S,
    min_generation: u64,
    keys: &[VerifyingKey],
) -> Result<(VerifiedCatalog, String, String), StickerCatalogError> {
    let bytes = tokio::time::timeout(
        CATALOG_TIMEOUT,
        source.get(
            &Url::parse(CATALOG_JSON_URL).map_err(|_| StickerCatalogError::Offline)?,
            MAX_CATALOG_BYTES,
        ),
    )
    .await
    .map_err(|_| StickerCatalogError::Offline)??;
    let signature = tokio::time::timeout(
        CATALOG_TIMEOUT,
        source.get(
            &Url::parse(CATALOG_SIG_URL).map_err(|_| StickerCatalogError::Offline)?,
            MAX_SIGNATURE_BYTES,
        ),
    )
    .await
    .map_err(|_| StickerCatalogError::Offline)??;
    let verified = format::verify_catalog(&bytes, &signature, keys, min_generation)?;
    let fingerprint = crate::signed_catalog::fingerprint(&verified.key);
    Ok((verified, sha256_hex(&bytes), fingerprint))
}

/// Download every file of `pack`, requiring each signed size and SHA-256.
/// Nothing is returned unless the whole pack matches.
pub(crate) async fn download_pack<S: StickerCatalogSource>(
    source: &S,
    pack: &CatalogPack,
) -> Result<Vec<DownloadedFile>, StickerCatalogError> {
    let mut files = Vec::with_capacity(pack.stickers.len());
    for sticker in &pack.stickers {
        let bytes = download_sticker(source, sticker).await?;
        files.push(DownloadedFile {
            sticker: sticker.clone(),
            bytes,
        });
    }
    Ok(files)
}

/// Download just the pack's cover sticker, checked the same way.
pub(crate) async fn download_cover<S: StickerCatalogSource>(
    source: &S,
    pack: &CatalogPack,
) -> Result<Vec<u8>, StickerCatalogError> {
    download_sticker(source, pack.cover_sticker()).await
}

async fn download_sticker<S: StickerCatalogSource>(
    source: &S,
    sticker: &CatalogSticker,
) -> Result<Vec<u8>, StickerCatalogError> {
    let url = Url::parse(&sticker.url).map_err(|_| StickerCatalogError::InvalidJson)?;
    // The signed size is the cap, not the generic file bound: a server that
    // sends even one more byte is refused before the body is kept.
    let bytes = source
        .get(&url, sticker.size as usize)
        .await
        .map_err(|error| match error {
            StickerCatalogError::OversizeCatalog => StickerCatalogError::TooLarge,
            other => other,
        })?;
    check_file(sticker, &bytes)?;
    Ok(bytes)
}

async fn read_bounded(mut response: Response, cap: usize) -> Result<Vec<u8>, StickerCatalogError> {
    if response
        .content_length()
        .is_some_and(|length| length > cap as u64)
    {
        return Err(StickerCatalogError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| StickerCatalogError::Offline)?
    {
        if chunk.len() > cap.saturating_sub(bytes.len()) {
            return Err(StickerCatalogError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use ed25519_dalek::{Signer, SigningKey};

    use super::*;
    use crate::signed_catalog::{STICKER_CATALOG_DOMAIN, domain_message};
    use crate::sticker_catalog::format::{CatalogPack, MAX_FILE_BYTES, MAX_PACK_STICKERS};

    /// A source that records every URL and answers from a fixed map.
    #[derive(Default)]
    struct FakeSource {
        calls: Mutex<Vec<String>>,
        limits: Mutex<Vec<usize>>,
        responses: BTreeMap<String, Vec<u8>>,
    }

    impl FakeSource {
        fn with(mut self, url: &str, bytes: Vec<u8>) -> Self {
            self.responses.insert(url.to_owned(), bytes);
            self
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn limits(&self) -> Vec<usize> {
            self.limits.lock().unwrap().clone()
        }
    }

    impl StickerCatalogSource for FakeSource {
        async fn get(&self, url: &Url, limit: usize) -> Result<Vec<u8>, StickerCatalogError> {
            self.calls.lock().unwrap().push(url.to_string());
            self.limits.lock().unwrap().push(limit);
            let bytes = self
                .responses
                .get(url.as_str())
                .cloned()
                .ok_or(StickerCatalogError::Offline)?;
            if bytes.len() > limit {
                return Err(StickerCatalogError::TooLarge);
            }
            Ok(bytes)
        }
    }

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn file_pack(data: &[u8]) -> (CatalogPack, Vec<u8>, Vec<u8>) {
        let hash = sha256_hex(data);
        let id = "example";
        let version = "1.0.0";
        let file = "one.webp";
        let url = format::pack_file_url(id, version, file);
        let (bytes, signature) = {
            let catalog = serde_json::json!({
                "generation": 1,
                "packs": [{
                    "id": id,
                    "version": version,
                    "title": {"en": "Dots"},
                    "author": "Yappers",
                    "license": "CC0-1.0",
                    "cover": file,
                    "stickers": [{
                        "file": file,
                        "title": "One",
                        "emoji": ["1️⃣"],
                        "sha256": hash,
                        "size": data.len(),
                    }],
                    "totalSize": data.len(),
                }]
            });
            let bytes = serde_json::to_vec(&catalog).unwrap();
            let signature = signing_key().sign(&domain_message(STICKER_CATALOG_DOMAIN, &bytes));
            let signature = data_encoding::HEXLOWER
                .encode(signature.to_bytes().as_ref())
                .into_bytes();
            (bytes, signature)
        };
        let verified =
            format::verify_catalog(&bytes, &signature, &[signing_key().verifying_key()], 0)
                .unwrap();
        let pack = verified.packs.into_iter().next().unwrap();
        assert_eq!(pack.stickers[0].url, url);
        (pack, bytes, signature)
    }

    #[tokio::test]
    async fn an_unconfirmed_account_sends_no_request() {
        let source = FakeSource::default();
        assert_eq!(
            load_catalog(&source, false, 0).await,
            Err(StickerCatalogError::PrivacyRequired)
        );
        assert!(source.calls().is_empty());
    }

    #[tokio::test]
    async fn a_catalog_is_fetched_then_verified() {
        let (pack, bytes, signature) = file_pack(b"sticker bytes");
        let source = FakeSource::default()
            .with(CATALOG_JSON_URL, bytes)
            .with(CATALOG_SIG_URL, signature);
        let (verified, digest, fingerprint) =
            load_catalog_with_keys(&source, true, 0, &[signing_key().verifying_key()])
                .await
                .unwrap();
        assert_eq!(verified.packs[0].id, pack.id);
        assert_eq!(digest, sha256_hex(&source.responses[CATALOG_JSON_URL]));
        assert_eq!(
            fingerprint,
            crate::signed_catalog::fingerprint(&signing_key().verifying_key())
        );
        assert_eq!(source.calls(), [CATALOG_JSON_URL, CATALOG_SIG_URL]);
    }

    #[tokio::test]
    async fn a_pack_with_one_wrong_file_is_refused_whole() {
        let (pack, _bytes, _signature) = file_pack(b"sticker bytes");
        let source = FakeSource::default().with(&pack.stickers[0].url, b"wrong".to_vec());
        assert_eq!(
            download_pack(&source, &pack).await,
            Err(StickerCatalogError::SizeMismatch)
        );

        let same_size = vec![b'x'; pack.stickers[0].size as usize];
        let source = FakeSource::default().with(&pack.stickers[0].url, same_size);
        assert_eq!(
            download_pack(&source, &pack).await,
            Err(StickerCatalogError::HashMismatch)
        );
    }

    #[tokio::test]
    async fn a_file_over_its_signed_size_is_refused_before_it_is_kept() {
        let (pack, _bytes, _signature) = file_pack(b"abc");
        let source = FakeSource::default().with(&pack.stickers[0].url, b"abcd".to_vec());
        assert_eq!(
            download_pack(&source, &pack).await,
            Err(StickerCatalogError::TooLarge)
        );
        assert_eq!(source.limits(), [3]);
    }

    #[tokio::test]
    async fn a_pack_download_uses_the_signed_urls_only() {
        let data = b"sticker bytes";
        let (pack, _bytes, _signature) = file_pack(data);
        let source = FakeSource::default().with(&pack.stickers[0].url, data.to_vec());
        let files = download_pack(&source, &pack).await.unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].bytes, data);
        assert_eq!(source.calls(), [pack.stickers[0].url.clone()]);
        let cover = download_cover(&source, &pack).await.unwrap();
        assert_eq!(cover, data);
    }

    #[test]
    fn the_catalog_lives_on_our_own_domain() {
        assert_eq!(CATALOG_JSON_URL, "https://yappers.io/stickers/catalog.json");
        assert_eq!(CATALOG_SIG_URL, "https://yappers.io/stickers/catalog.sig");
        assert!(is_catalog_asset(&Url::parse(CATALOG_JSON_URL).unwrap()));
        assert!(!is_catalog_asset(
            &Url::parse("https://example.com/stickers/catalog.json").unwrap()
        ));
    }

    #[test]
    fn a_pack_may_carry_up_to_the_catalog_bound() {
        assert_eq!(MAX_PACK_STICKERS, 60);
        assert_eq!(MAX_FILE_BYTES, 512 * 1024);
    }
}

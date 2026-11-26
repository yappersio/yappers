//! The catalog format and its verifier. Everything here is pure: bytes in,
//! verified apps out. The network and command layers live in `fetch.rs` and
//! `mod.rs`.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::{Signature, VerifyingKey};
use hub_core::webxdc::MINIAPP_HOST_API;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The signed `catalog.json` byte bound.
pub(crate) const MAX_CATALOG_BYTES: usize = 256 * 1024;
/// The `catalog.sig` file bound; the signature itself is 128 hex characters.
pub(crate) const MAX_SIGNATURE_BYTES: usize = 512;
/// The number of app entries one catalog may carry.
pub(crate) const MAX_CATALOG_APPS: usize = 500;
/// The S2 archive bound, compressed.
pub(crate) const MAX_APP_BYTES: u64 = 10 * 1024 * 1024;
/// The host's `webxdc.yappers.api`.
pub(crate) const MAX_API: u16 = 1_000;

const MAX_ID_BYTES: usize = 64;
const MAX_NAME_CHARS: usize = 80;
const MAX_NAME_BYTES: usize = 240;
const MAX_DESCRIPTION_CHARS: usize = 500;
const MAX_DESCRIPTION_BYTES: usize = 2_000;
const MAX_VERSION_BYTES: usize = 32;
const MAX_URL_BYTES: usize = 2_048;
const MAX_LICENCE_BYTES: usize = 64;
const MAX_LANGUAGES: usize = 16;

/// Every catalog-supplied icon and bundle is on our own domain, the one the privacy notice names:
/// no third party sees which Yapp a person looks at or downloads.
const ASSET_HOSTS: &[&str] = &["yappers.io"];
/// The only path prefix `yappers.io` may serve an icon or a bundle from.
const YAPPERS_APP_PREFIX: &str = "/yapps/";

/// The catalog's localized text: a map of BCP-47-ish language key to text.
/// `en` is required; any other language is kept, and the renderer picks the
/// person's locale with English as the fallback.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Localized(pub(crate) BTreeMap<String, String>);

/// One signed catalog entry. Unknown fields are ignored: a later catalog may
/// add `permissions`, a BLAKE3 hash or another language without breaking this
/// host. The download URL, size and hash are authoritative because they
/// arrived inside the signed bytes.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogApp {
    pub(crate) id: String,
    pub(crate) name: Localized,
    pub(crate) description: Localized,
    pub(crate) icon: String,
    pub(crate) version: String,
    pub(crate) url: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
    pub(crate) licence: String,
    pub(crate) source: String,
    pub(crate) min_api: u16,
}

/// What the renderer receives: the signed fields plus the host's API decision.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogAppView {
    pub(crate) id: String,
    pub(crate) name: Localized,
    pub(crate) description: Localized,
    pub(crate) icon: String,
    pub(crate) version: String,
    pub(crate) url: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
    pub(crate) licence: String,
    pub(crate) source: String,
    pub(crate) min_api: u16,
    pub(crate) supported: bool,
}

impl From<&CatalogApp> for CatalogAppView {
    fn from(app: &CatalogApp) -> Self {
        Self {
            id: app.id.clone(),
            name: app.name.clone(),
            description: app.description.clone(),
            icon: app.icon.clone(),
            version: app.version.clone(),
            url: app.url.clone(),
            sha256: app.sha256.clone(),
            size: app.size,
            licence: app.licence.clone(),
            source: app.source.clone(),
            min_api: app.min_api,
            supported: app.min_api <= MINIAPP_HOST_API,
        }
    }
}

/// One refusal reason, mapped to a renderer error code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CatalogError {
    NotConfigured,
    PrivacyRequired,
    NotFetched,
    UnknownApp,
    NeedsNewerApp,
    Offline,
    TooLarge,
    SizeMismatch,
    HashMismatch,
    OversizeCatalog,
    OversizeSignature,
    BadSignature,
    InvalidJson,
    TooManyApps,
    InvalidApp,
    WrongHost,
    /// A validly signed catalog older than one this account already accepted: a replay or a
    /// downgrade (a stale cache, an intercepted or an old pair served again).
    Stale,
}

impl CatalogError {
    /// The stable command error code the renderer shows.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotConfigured => "webxdc_catalog_not_configured",
            Self::PrivacyRequired => "webxdc_catalog_privacy_required",
            Self::NotFetched => "webxdc_catalog_not_fetched",
            Self::UnknownApp => "webxdc_catalog_unknown_app",
            Self::NeedsNewerApp => "webxdc_catalog_needs_newer_app",
            Self::Offline => "webxdc_catalog_offline",
            Self::TooLarge => "webxdc_catalog_too_large",
            Self::SizeMismatch => "webxdc_catalog_size_mismatch",
            Self::HashMismatch => "webxdc_catalog_sha_mismatch",
            Self::Stale => "webxdc_catalog_stale",
            Self::BadSignature | Self::OversizeSignature => "webxdc_catalog_signature",
            Self::OversizeCatalog
            | Self::InvalidJson
            | Self::TooManyApps
            | Self::InvalidApp
            | Self::WrongHost => "webxdc_catalog_invalid",
        }
    }
}

/// A verified catalog: its valid apps, the key that signed it and its signed generation.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct VerifiedCatalog {
    pub(crate) apps: Vec<CatalogApp>,
    pub(crate) key: VerifyingKey,
    pub(crate) generation: u64,
}

/// Verify the exact catalog bytes against any pinned key (main or backup),
/// then keep every valid app. The signature is checked before any JSON is
/// parsed; a broken or invalid entry is skipped alone, never the whole catalog.
/// The signed `generation` only grows: a catalog older than `min_generation`
/// (the highest this account accepted) is refused whole, so an old signed pair
/// cannot bring back a Yapp the catalog has since dropped or replaced. The
/// same generation is accepted again (a plain re-fetch).
pub(crate) fn verify_catalog(
    bytes: &[u8],
    signature: &[u8],
    keys: &[VerifyingKey],
    min_generation: u64,
) -> Result<VerifiedCatalog, CatalogError> {
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(CatalogError::OversizeCatalog);
    }
    let signature = decode_signature(signature)?;
    let key = keys
        .iter()
        .find(|key| key.verify_strict(bytes, &signature).is_ok())
        .ok_or(CatalogError::BadSignature)?;

    #[derive(Deserialize)]
    struct CatalogFile {
        generation: u64,
        apps: Vec<serde_json::Value>,
    }
    let file: CatalogFile = serde_json::from_slice(bytes).map_err(|_| CatalogError::InvalidJson)?;
    if file.generation < min_generation {
        return Err(CatalogError::Stale);
    }
    if file.apps.len() > MAX_CATALOG_APPS {
        return Err(CatalogError::TooManyApps);
    }
    let mut ids = BTreeSet::new();
    let mut kept = Vec::new();
    for value in file.apps {
        let Ok(mut app) = serde_json::from_value::<CatalogApp>(value) else {
            continue;
        };
        sanitize_localized(&mut app.name);
        sanitize_localized(&mut app.description);
        if validate_app(&app).is_err() || !ids.insert(app.id.clone()) {
            continue;
        }
        kept.push(app);
    }
    Ok(VerifiedCatalog {
        apps: kept,
        key: *key,
        generation: file.generation,
    })
}

/// `catalog.sig` is 128 lowercase hex characters and may end with whitespace.
fn decode_signature(bytes: &[u8]) -> Result<Signature, CatalogError> {
    if bytes.len() > MAX_SIGNATURE_BYTES {
        return Err(CatalogError::OversizeSignature);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| CatalogError::BadSignature)?;
    let text = text.trim_end_matches(['\r', '\n']);
    if text.len() != 128
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(CatalogError::BadSignature);
    }
    let decoded = data_encoding::HEXLOWER
        .decode(text.as_bytes())
        .map_err(|_| CatalogError::BadSignature)?;
    let decoded: [u8; 64] = decoded.try_into().map_err(|_| CatalogError::BadSignature)?;
    Ok(Signature::from_bytes(&decoded))
}

fn validate_app(app: &CatalogApp) -> Result<(), CatalogError> {
    if !valid_id(&app.id) {
        return Err(CatalogError::InvalidApp);
    }
    if !valid_localized(&app.name, MAX_NAME_CHARS, MAX_NAME_BYTES)
        || !valid_localized(
            &app.description,
            MAX_DESCRIPTION_CHARS,
            MAX_DESCRIPTION_BYTES,
        )
    {
        return Err(CatalogError::InvalidApp);
    }
    if !valid_icon_url(&app.icon) || !valid_release_url(&app.url) {
        return Err(CatalogError::WrongHost);
    }
    if !valid_version(&app.version) {
        return Err(CatalogError::InvalidApp);
    }
    if !valid_sha256(&app.sha256) {
        return Err(CatalogError::InvalidApp);
    }
    if !(1..=MAX_APP_BYTES).contains(&app.size) {
        return Err(CatalogError::InvalidApp);
    }
    if !valid_licence(&app.licence) {
        return Err(CatalogError::InvalidApp);
    }
    if !valid_source_url(&app.source) {
        return Err(CatalogError::WrongHost);
    }
    if !(1..=MAX_API).contains(&app.min_api) {
        return Err(CatalogError::InvalidApp);
    }
    Ok(())
}

pub(crate) fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_ID_BYTES {
        return false;
    }
    let allowed = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    };
    let edge = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    edge(bytes[0]) && edge(bytes[bytes.len() - 1]) && bytes.iter().copied().all(allowed)
}

fn bounded_text(value: &str, max_chars: usize, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.chars().count() <= max_chars
        && value.len() <= max_bytes
        && !value.chars().any(char::is_control)
}

/// Keep English and as many other valid-tag languages as the cap allows. Extra
/// languages and bad tags are dropped silently; text bounds are checked when
/// the app is validated, so a bad `en` makes the app invalid.
fn sanitize_localized(value: &mut Localized) {
    let mut kept = BTreeMap::new();
    if let Some(en) = value.0.remove("en") {
        kept.insert("en".to_owned(), en);
    }
    for (language, text) in std::mem::take(&mut value.0) {
        if kept.len() >= MAX_LANGUAGES {
            break;
        }
        if valid_language(&language) {
            kept.insert(language, text);
        }
    }
    value.0 = kept;
}

/// Every language's text obeys the same bound; `en` must be present and every
/// key is one BCP-47-ish tag. A future `de` or `pt-BR` is just another entry.
fn valid_localized(value: &Localized, max_chars: usize, max_bytes: usize) -> bool {
    (1..=MAX_LANGUAGES).contains(&value.0.len())
        && value
            .0
            .get("en")
            .is_some_and(|text| bounded_text(text, max_chars, max_bytes))
        && value.0.iter().all(|(language, text)| {
            valid_language(language) && bounded_text(text, max_chars, max_bytes)
        })
}

fn valid_language(value: &str) -> bool {
    let bytes = value.as_bytes();
    (2..=35).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

pub(crate) fn valid_version(value: &str) -> bool {
    if value.len() > MAX_VERSION_BYTES || value.chars().any(char::is_control) {
        return false;
    }
    let (core, pre_release) = match value.split_once('-') {
        Some((core, pre_release)) => (core, Some(pre_release)),
        None => (value, None),
    };
    if let Some(pre_release) = pre_release
        && (pre_release.is_empty()
            || pre_release.len() > 16
            || !pre_release
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-')))
    {
        return false;
    }
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty() && part.len() <= 5 && part.bytes().all(|byte| byte.is_ascii_digit())
        })
}

pub(crate) fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_licence(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_LICENCE_BYTES
        && value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

fn valid_icon_url(value: &str) -> bool {
    parse_https(value).is_some_and(|url| {
        url.fragment().is_none() && https_host(&url, ASSET_HOSTS) && yappers_path(&url)
    })
}

fn valid_source_url(value: &str) -> bool {
    parse_https(value).is_some()
}

/// Only a file under `yappers.io/yapps/` may serve a `.xdc`; the check is applied
/// again to the final URL after redirects.
pub(crate) fn valid_release_url(value: &str) -> bool {
    parse_https(value).is_some_and(|url| is_release_asset(&url))
}

pub(crate) fn is_release_asset(url: &Url) -> bool {
    is_https_on(url, ASSET_HOSTS) && yappers_path(url)
}

/// `yappers.io` serves a Yapp or its icon only below `/yapps/`.
fn yappers_path(url: &Url) -> bool {
    url.path().starts_with(YAPPERS_APP_PREFIX) && url.path().len() > YAPPERS_APP_PREFIX.len()
}

/// Whether `url` is `https` on one of `hosts`, at the default port, without
/// credentials or a fragment.
pub(crate) fn is_https_on(url: &Url, hosts: &[&str]) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none_or(|port| port == 443)
        && https_host(url, hosts)
}

pub(crate) fn https_host(url: &Url, hosts: &[&str]) -> bool {
    url.fragment().is_none() && url.host_str().is_some_and(|host| hosts.contains(&host))
}

fn parse_https(value: &str) -> Option<Url> {
    if value.is_empty() || value.len() > MAX_URL_BYTES || value.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
        || url.port().is_some_and(|port| port != 443)
    {
        return None;
    }
    Some(url)
}

/// Lowercase SHA-256 hex of arbitrary bytes.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    fn signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn localized(en: &str, tr: &str) -> Localized {
        Localized(BTreeMap::from([
            ("en".to_owned(), en.to_owned()),
            ("tr".to_owned(), tr.to_owned()),
        ]))
    }

    fn sample_app(id: &str) -> CatalogApp {
        CatalogApp {
            id: id.to_owned(),
            name: localized("Checklist", "Yapılacaklar"),
            description: localized("A shared list.", "Ortak bir liste."),
            icon: "https://yappers.io/yapps/icons/checklist.png".to_owned(),
            version: "1.0.0".to_owned(),
            url: "https://yappers.io/yapps/checklist.xdc".to_owned(),
            sha256: "a".repeat(64),
            size: 62_743,
            licence: "MIT".to_owned(),
            source: "https://github.com/yappersio/yappers-official-yapps".to_owned(),
            min_api: 1,
        }
    }

    fn signed(apps: &[CatalogApp]) -> (Vec<u8>, Vec<u8>) {
        signed_json(serde_json::json!({ "generation": 1, "apps": apps }))
    }

    fn signed_json(value: serde_json::Value) -> (Vec<u8>, Vec<u8>) {
        let bytes = serde_json::to_vec(&value).unwrap();
        let signature = signing_key(7).sign(&bytes);
        let signature = data_encoding::HEXLOWER.encode(signature.to_bytes().as_ref());
        (bytes, signature.into_bytes())
    }

    #[test]
    fn an_older_catalog_generation_is_refused() {
        let key = [signing_key(7).verifying_key()];
        let at = |generation: u64| {
            signed_json(serde_json::json!({
                "generation": generation,
                "apps": [sample_app("org.yappers.checklist")],
            }))
        };
        let (newer, newer_signature) = at(2);
        let accepted = verify_catalog(&newer, &newer_signature, &key, 0).unwrap();
        assert_eq!(accepted.generation, 2);
        // A replayed older pair is still validly signed, and still refused once 2 was accepted.
        let (older, older_signature) = at(1);
        assert_eq!(
            verify_catalog(&older, &older_signature, &key, accepted.generation),
            Err(CatalogError::Stale)
        );
        // The same generation again is a plain re-fetch.
        assert!(verify_catalog(&newer, &newer_signature, &key, accepted.generation).is_ok());
        // A catalog without a signed generation is not a catalog.
        let (bare, bare_signature) =
            signed_json(serde_json::json!({ "apps": [sample_app("org.yappers.checklist")] }));
        assert_eq!(
            verify_catalog(&bare, &bare_signature, &key, 0),
            Err(CatalogError::InvalidJson)
        );
    }

    #[test]
    fn a_catalog_signed_by_the_test_key_verifies() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let (bytes, signature) = signed(&apps);
        let verified = verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
            .unwrap()
            .apps;
        assert_eq!(verified.len(), 1);
        assert_eq!(verified[0].id, "org.yappers.checklist");
    }

    #[test]
    fn one_changed_catalog_byte_is_refused() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let (mut bytes, signature) = signed(&apps);
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert_eq!(
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0),
            Err(CatalogError::BadSignature)
        );
    }

    #[test]
    fn a_signature_from_another_key_is_refused() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let (bytes, signature) = signed(&apps);
        assert_eq!(
            verify_catalog(&bytes, &signature, &[signing_key(8).verifying_key()], 0),
            Err(CatalogError::BadSignature)
        );
    }

    #[test]
    fn a_catalog_verifies_under_the_main_or_the_backup_key() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let main = signing_key(7);
        let backup = signing_key(8);
        let (bytes, signature) = signed(&apps);
        let keys = [main.verifying_key(), backup.verifying_key()];
        assert_eq!(
            verify_catalog(&bytes, &signature, &keys, 0).unwrap().key,
            main.verifying_key()
        );
        let backup_signature = data_encoding::HEXLOWER
            .encode(backup.sign(&bytes).to_bytes().as_ref())
            .into_bytes();
        assert_eq!(
            verify_catalog(&bytes, &backup_signature, &keys, 0)
                .unwrap()
                .key,
            backup.verifying_key()
        );
    }

    #[test]
    fn a_signature_under_neither_pinned_key_is_refused() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let (bytes, _signature) = signed(&apps);
        let keys = [
            signing_key(7).verifying_key(),
            signing_key(8).verifying_key(),
        ];
        let stranger = data_encoding::HEXLOWER
            .encode(signing_key(9).sign(&bytes).to_bytes().as_ref())
            .into_bytes();
        assert_eq!(
            verify_catalog(&bytes, &stranger, &keys, 0),
            Err(CatalogError::BadSignature)
        );
    }

    #[test]
    fn no_configured_key_refuses_the_catalog() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let (bytes, signature) = signed(&apps);
        assert_eq!(
            verify_catalog(&bytes, &signature, &[], 0),
            Err(CatalogError::BadSignature)
        );
    }

    #[test]
    fn a_tampered_signature_is_refused() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let (bytes, mut signature) = signed(&apps);
        signature[0] ^= 1;
        assert_eq!(
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0),
            Err(CatalogError::BadSignature)
        );
    }

    #[test]
    fn a_signature_may_end_with_a_newline() {
        let apps = vec![sample_app("org.yappers.checklist")];
        let (bytes, mut signature) = signed(&apps);
        signature.push(b'\n');
        assert!(verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).is_ok());
    }

    #[test]
    fn an_oversized_catalog_is_refused_before_parsing() {
        let bytes = vec![b' '; MAX_CATALOG_BYTES + 1];
        assert_eq!(
            verify_catalog(&bytes, &[0; 128], &[signing_key(7).verifying_key()], 0),
            Err(CatalogError::OversizeCatalog)
        );
    }

    #[test]
    fn more_than_five_hundred_apps_is_refused() {
        let apps: Vec<CatalogApp> = (0..=MAX_CATALOG_APPS)
            .map(|index| sample_app(&format!("app.{index}")))
            .collect();
        let (bytes, signature) = signed(&apps);
        assert_eq!(
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0),
            Err(CatalogError::TooManyApps)
        );
    }

    #[test]
    fn a_wrong_download_host_is_skipped() {
        let mut app = sample_app("org.yappers.checklist");
        app.url = "https://example.com/checklist.xdc".to_owned();
        let (bytes, signature) = signed(&[app]);
        assert!(
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
                .unwrap()
                .apps
                .is_empty()
        );
    }

    #[test]
    fn a_wrong_icon_host_is_skipped() {
        let mut app = sample_app("org.yappers.checklist");
        app.icon = "https://example.com/icon.png".to_owned();
        let (bytes, signature) = signed(&[app]);
        assert!(
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
                .unwrap()
                .apps
                .is_empty()
        );
    }

    #[test]
    fn field_bounds_are_enforced_per_app() {
        let cases: Vec<fn(&mut CatalogApp)> = vec![
            |app| {
                _ = app
                    .name
                    .0
                    .insert("en".to_owned(), "a".repeat(MAX_NAME_CHARS + 1))
            },
            |app| {
                _ = app
                    .description
                    .0
                    .insert("tr".to_owned(), "a".repeat(MAX_DESCRIPTION_CHARS + 1))
            },
            |app| app.version = "1.0".to_owned(),
            |app| app.sha256 = "A".repeat(64),
            |app| app.size = 0,
            |app| app.size = MAX_APP_BYTES + 1,
            |app| app.licence = "MIT\n".to_owned(),
            |app| app.min_api = 0,
            |app| app.id = "Bad Id".to_owned(),
        ];
        for mutate in cases {
            let mut app = sample_app("org.yappers.checklist");
            mutate(&mut app);
            let (bytes, signature) = signed(&[app]);
            assert!(
                verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
                    .unwrap()
                    .apps
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_duplicate_id_keeps_the_first_app() {
        let (bytes, signature) = signed(&[
            sample_app("org.yappers.checklist"),
            sample_app("org.yappers.checklist"),
        ]);
        let verified = verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
            .unwrap()
            .apps;
        assert_eq!(verified.len(), 1);
        assert_eq!(verified[0].id, "org.yappers.checklist");
    }

    #[test]
    fn unknown_fields_and_another_language_parse() {
        let mut value = serde_json::to_value(sample_app("org.yappers.checklist")).unwrap();
        value["extra"] = serde_json::json!(true);
        value["name"]["de"] = serde_json::json!("Checkliste");
        value["description"]["de"] = serde_json::json!("Eine gemeinsame Liste.");
        let (bytes, signature) = signed_json(serde_json::json!({
            "generation": 1,
            "apps": [value],
            "later": { "permissions": ["net"] }
        }));
        let verified = verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
            .unwrap()
            .apps;
        assert_eq!(verified.len(), 1);
        assert_eq!(
            verified[0].name.0.get("de").map(String::as_str),
            Some("Checkliste")
        );
    }

    #[test]
    fn a_missing_english_text_skips_that_app() {
        let mut app = sample_app("org.yappers.checklist");
        app.name.0.remove("en");
        let good = sample_app("org.yappers.good");
        let (bytes, signature) = signed(&[app, good]);
        let verified = verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
            .unwrap()
            .apps;
        assert_eq!(verified.len(), 1);
        assert_eq!(verified[0].id, "org.yappers.good");
    }

    #[test]
    fn one_bad_app_does_not_refuse_the_others() {
        let good = sample_app("org.yappers.good");
        let mut many = sample_app("org.yappers.many");
        for index in 0..20 {
            many.name
                .0
                .insert(format!("l{index}"), format!("Name {index}"));
        }
        let mut bad_tag = sample_app("org.yappers.badtag");
        bad_tag
            .name
            .0
            .insert("bad tag!".to_owned(), "Bad".to_owned());
        let mut overlong = sample_app("org.yappers.overlong");
        overlong
            .name
            .0
            .insert("en".to_owned(), "a".repeat(MAX_NAME_CHARS + 1));
        let mut missing_field = serde_json::to_value(sample_app("org.yappers.missing")).unwrap();
        missing_field.as_object_mut().unwrap().remove("version");
        let (bytes, signature) = signed_json(serde_json::json!({
            "generation": 1,
            "apps": [
                serde_json::to_value(&many).unwrap(),
                serde_json::to_value(&bad_tag).unwrap(),
                serde_json::to_value(&overlong).unwrap(),
                missing_field,
                serde_json::to_value(&good).unwrap()
            ]
        }));
        let verified = verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0)
            .unwrap()
            .apps;
        let ids: Vec<&str> = verified.iter().map(|app| app.id.as_str()).collect();
        assert_eq!(
            ids,
            ["org.yappers.many", "org.yappers.badtag", "org.yappers.good"]
        );
        assert_eq!(verified[0].name.0.len(), MAX_LANGUAGES);
        assert!(!verified[1].name.0.contains_key("bad tag!"));
    }

    #[test]
    fn only_yappers_yapps_paths_pass_the_url_allowlist() {
        for valid in [
            "https://yappers.io/yapps/checklist.xdc",
            "https://yappers.io/yapps/apps/v1/checklist.xdc",
        ] {
            assert!(valid_release_url(valid), "{valid} must be allowed");
        }
        for refused in [
            "https://github.com/yappersio/yappers-official-yapps/releases/download/apps-v1/checklist.xdc",
            "https://objects.githubusercontent.com/github-production-release-asset/app.xdc",
            "http://yappers.io/yapps/checklist.xdc",
            "http://github.com/o/r/releases/download/v1/app.xdc",
            "https://example.com/o/r/releases/download/v1/app.xdc",
            "https://github.com/o/r/releases/latest/app.xdc",
            "https://github.com/o/r/releases/download/v1",
            "https://user:pass@github.com/o/r/releases/download/v1/app.xdc",
            "https://github.com:444/o/r/releases/download/v1/app.xdc",
            "https://raw.githubusercontent.com/o/r/main/app.xdc",
            "https://objects.githubusercontent.com/",
            "file:///C:/app.xdc",
            "https://github.com/o/r/releases/download/v1/app.xdc#fragment",
            "https://yappers.io/other/checklist.xdc",
            "https://yappers.io/yapps",
            "https://yappers.io/yapps/",
            "https://yappers.io/yapps/checklist.xdc#fragment",
        ] {
            assert!(!valid_release_url(refused), "{refused} must be refused");
        }
    }

    #[test]
    fn an_icon_follows_the_same_yappers_path_rule() {
        assert!(valid_icon_url(
            "https://yappers.io/yapps/icons/checklist.png"
        ));
        for refused in [
            "https://raw.githubusercontent.com/yappersio/yappers-official-yapps/main/icon.png",
            "https://github.com/o/r/raw/main/icon.png",
            "https://yappers.io/icons/checklist.png",
            "https://yappers.io/yapps/",
            "https://yappers.io/yapps",
            "https://example.com/yapps/icons/checklist.png",
        ] {
            assert!(!valid_icon_url(refused), "{refused} must be refused");
        }
    }

    #[test]
    fn the_view_marks_a_newer_api_as_unsupported() {
        let older = CatalogAppView::from(&sample_app("a"));
        assert!(older.supported);
        let mut newer = sample_app("b");
        newer.min_api = MINIAPP_HOST_API + 1;
        assert!(!CatalogAppView::from(&newer).supported);
    }

    #[test]
    fn every_error_maps_to_one_renderer_code() {
        assert_eq!(
            CatalogError::NotConfigured.code(),
            "webxdc_catalog_not_configured"
        );
        assert_eq!(
            CatalogError::PrivacyRequired.code(),
            "webxdc_catalog_privacy_required"
        );
        assert_eq!(
            CatalogError::HashMismatch.code(),
            "webxdc_catalog_sha_mismatch"
        );
        assert_eq!(
            CatalogError::BadSignature.code(),
            "webxdc_catalog_signature"
        );
        assert_eq!(
            CatalogError::NeedsNewerApp.code(),
            "webxdc_catalog_needs_newer_app"
        );
        assert_eq!(
            CatalogError::OversizeCatalog.code(),
            "webxdc_catalog_invalid"
        );
        assert_eq!(
            CatalogError::OversizeSignature.code(),
            "webxdc_catalog_signature"
        );
        assert_eq!(CatalogError::TooLarge.code(), "webxdc_catalog_too_large");
    }
}

//! The Yapp add link (`yappers://yapps/add?src=<url>`, frozen at the 0.0.2 tag; see
//! `docs/design/yapps-add-link.md`) and the update document it names.
//!
//! `src` is an absolute `https` URL on `yappers.io` below `/yapps/` (the catalog's own asset
//! rule, [`format::valid_release_url`]) that ends in `.update.json` (an update document) or `.xdc`
//! (a bundle). Anything else is refused before any request. An update document names the bundle
//! (on the same host rule), its exact size and SHA-256, and is trusted only with a valid
//! signature under a pinned catalog key (`<name>.update.sig` beside it, domain
//! [`crate::signed_catalog::YAPP_UPDATE_DOMAIN`]; review RT-5/YA-8: the host serving it is not the
//! trust root). Its `id` must be the document's own file name, so a signed document served under
//! another Yapp's name is refused. The bytes are returned only after the size and hash match. A
//! bare `.xdc` has no signed size or hash: the person sees its BLAKE3 and metadata before adding
//! it, and the trust card before it runs.

use serde::Deserialize;

use ed25519_dalek::VerifyingKey;

use super::fetch;
use super::format::{self, CatalogError, MAX_APP_BYTES};
use crate::signed_catalog::{self, MAX_SIGNATURE_BYTES, TrustError, YAPP_UPDATE_DOMAIN};

/// The longest `src` the link may carry.
pub(crate) const MAX_SRC_BYTES: usize = 2_048;
/// An update document is small JSON.
const MAX_UPDATE_DOCUMENT_BYTES: usize = 64 * 1024;

/// What a valid `src` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkKind {
    /// `*.update.json`: an update document naming a bundle, its size and hash.
    UpdateDocument,
    /// `*.xdc`: the bundle itself.
    Bundle,
}

/// Why a `src` is refused before any request.
pub(crate) fn link_kind(src: &str) -> Result<LinkKind, CatalogError> {
    if src.is_empty() || src.len() > MAX_SRC_BYTES || !format::valid_release_url(src) {
        return Err(CatalogError::WrongHost);
    }
    let url = reqwest::Url::parse(src).map_err(|_| CatalogError::WrongHost)?;
    if url.query().is_some() {
        return Err(CatalogError::WrongHost);
    }
    let path = url.path();
    if path.ends_with(".update.json") {
        Ok(LinkKind::UpdateDocument)
    } else if path.ends_with(".xdc") {
        Ok(LinkKind::Bundle)
    } else {
        Err(CatalogError::WrongHost)
    }
}

/// The update document (`tools/release-prepare.mjs` in the official repository). Unknown fields
/// are ignored, so a later document may add more languages.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct UpdateDocument {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) min_api: u16,
    pub(crate) url: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

/// Parse and check an update document: the bundle must pass the catalog's own rules.
pub(crate) fn parse_update_document(bytes: &[u8]) -> Result<UpdateDocument, CatalogError> {
    let document: UpdateDocument =
        serde_json::from_slice(bytes).map_err(|_| CatalogError::InvalidJson)?;
    if !crate::signed_catalog::valid_id(&document.id)
        || !crate::signed_catalog::valid_version(&document.version)
        || !crate::signed_catalog::valid_sha256(&document.sha256)
        || !(1..=MAX_APP_BYTES).contains(&document.size)
        || !(1..=format::MAX_API).contains(&document.min_api)
    {
        return Err(CatalogError::InvalidApp);
    }
    if !format::valid_release_url(&document.url) {
        return Err(CatalogError::WrongHost);
    }
    if document.min_api > hub_core::webxdc::MINIAPP_HOST_API {
        return Err(CatalogError::NeedsNewerApp);
    }
    Ok(document)
}

/// The detached signature of the update document at `src`: `<name>.update.sig` beside
/// `<name>.update.json`.
pub(crate) fn signature_url(src: &str) -> Option<String> {
    src.strip_suffix(".update.json")
        .map(|stem| format!("{stem}.update.sig"))
}

/// The Yapp an update document at `src` must name: its file name before `.update.json`.
fn named_id(src: &str) -> Option<&str> {
    let stem = src.strip_suffix(".update.json")?;
    stem.rsplit('/').next()
}

/// An update document the pinned keys signed, checked as [`parse_update_document`] does and
/// bound to the name it is served under. The signature is checked before anything is parsed.
pub(crate) fn verified_update_document(
    src: &str,
    bytes: &[u8],
    signature: &[u8],
    keys: &[VerifyingKey],
) -> Result<UpdateDocument, CatalogError> {
    if keys.is_empty() {
        return Err(CatalogError::NotConfigured);
    }
    signed_catalog::verify_signature(bytes, signature, keys, Some(YAPP_UPDATE_DOMAIN)).map_err(
        |error| match error {
            TrustError::OversizeSignature => CatalogError::OversizeSignature,
            TrustError::BadSignature => CatalogError::BadSignature,
        },
    )?;
    let document = parse_update_document(bytes)?;
    if named_id(src) != Some(document.id.as_str()) {
        return Err(CatalogError::InvalidApp);
    }
    Ok(document)
}

/// What a link fetched: the bundle bytes and, for an update document, its version and the
/// document's own URL (followed for updates later).
#[derive(Clone, Debug)]
pub(crate) struct LinkedYapp {
    pub(crate) bytes: Vec<u8>,
    pub(crate) version: Option<String>,
    pub(crate) update_url: Option<String>,
}

/// Fetch what `src` names, under the catalog's host, redirect and size rules.
pub(crate) async fn fetch_link(src: &str) -> Result<LinkedYapp, CatalogError> {
    match link_kind(src)? {
        LinkKind::Bundle => Ok(LinkedYapp {
            bytes: fetch::download_bounded(src, MAX_APP_BYTES as usize).await?,
            version: None,
            update_url: None,
        }),
        LinkKind::UpdateDocument => {
            let signature_url = signature_url(src).ok_or(CatalogError::WrongHost)?;
            let bytes = fetch::download_small(src, MAX_UPDATE_DOCUMENT_BYTES).await?;
            let signature = fetch::download_small(&signature_url, MAX_SIGNATURE_BYTES).await?;
            let document =
                verified_update_document(src, &bytes, &signature, &signed_catalog::pinned_keys())?;
            let bytes = fetch::download_bounded(&document.url, MAX_APP_BYTES as usize).await?;
            check_bundle(&bytes, &document)?;
            Ok(LinkedYapp {
                bytes,
                version: Some(document.version),
                update_url: Some(src.to_owned()),
            })
        }
    }
}

/// The bundle a document names must be exactly its size and SHA-256.
fn check_bundle(bytes: &[u8], document: &UpdateDocument) -> Result<(), CatalogError> {
    if bytes.len() as u64 != document.size {
        return Err(CatalogError::SizeMismatch);
    }
    if crate::signed_catalog::sha256_hex(bytes) != document.sha256 {
        return Err(CatalogError::HashMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(url: &str) -> serde_json::Value {
        serde_json::json!({
            "id": "checklist",
            "version": "1.3.0",
            "min_api": 1,
            "url": url,
            "sha256": "a".repeat(64),
            "size": 12_345,
            "changelog": { "en": "Faster." },
            "published": "2026-12-01",
        })
    }

    #[test]
    fn only_a_yappers_update_document_or_bundle_is_a_link_source() {
        assert_eq!(
            link_kind("https://yappers.io/yapps/checklist.update.json"),
            Ok(LinkKind::UpdateDocument)
        );
        assert_eq!(
            link_kind("https://yappers.io/yapps/checklist.xdc"),
            Ok(LinkKind::Bundle)
        );
        for refused in [
            "",
            "http://yappers.io/yapps/checklist.xdc",
            "https://github.com/yappersio/yappers-official-yapps/releases/latest/download/checklist.update.json",
            "https://yappers.io/other/checklist.xdc",
            "https://yappers.io/yapps/checklist.json",
            "https://yappers.io/yapps/checklist.xdc?x=1",
            "https://yappers.io/yapps/checklist.xdc#top",
            "https://user:pass@yappers.io/yapps/checklist.xdc",
            "https://yappers.io:8443/yapps/checklist.xdc",
            "javascript:alert(1)",
            "file:///C:/checklist.xdc",
        ] {
            assert_eq!(
                link_kind(refused),
                Err(CatalogError::WrongHost),
                "{refused}"
            );
        }
        let long = format!("https://yappers.io/yapps/{}.xdc", "a".repeat(MAX_SRC_BYTES));
        assert_eq!(link_kind(&long), Err(CatalogError::WrongHost));
    }

    #[test]
    fn an_update_document_must_name_a_yappers_bundle_with_its_size_and_hash() {
        let good = document("https://yappers.io/yapps/checklist.xdc");
        let parsed = parse_update_document(good.to_string().as_bytes()).unwrap();
        assert_eq!(parsed.version, "1.3.0");
        let github = document("https://github.com/o/r/releases/download/v1/checklist.xdc");
        assert_eq!(
            parse_update_document(github.to_string().as_bytes()),
            Err(CatalogError::WrongHost)
        );
        for (field, value) in [
            ("sha256", serde_json::json!("A".repeat(64))),
            ("size", serde_json::json!(0)),
            ("size", serde_json::json!(MAX_APP_BYTES + 1)),
            ("version", serde_json::json!("1.0")),
            ("id", serde_json::json!("Bad Id")),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            assert_eq!(
                parse_update_document(bad.to_string().as_bytes()),
                Err(CatalogError::InvalidApp),
                "{field}"
            );
        }
        let mut newer = good.clone();
        newer["min_api"] = serde_json::json!(hub_core::webxdc::MINIAPP_HOST_API + 1);
        assert_eq!(
            parse_update_document(newer.to_string().as_bytes()),
            Err(CatalogError::NeedsNewerApp)
        );
        assert_eq!(
            parse_update_document(b"not json"),
            Err(CatalogError::InvalidJson)
        );
    }

    const SRC: &str = "https://yappers.io/yapps/checklist.update.json";

    fn sign(bytes: &[u8], domain: Option<&str>) -> (Vec<u8>, VerifyingKey) {
        use ed25519_dalek::{Signer, SigningKey};
        let key = SigningKey::from_bytes(&[9; 32]);
        let message = match domain {
            Some(domain) => signed_catalog::domain_message(domain, bytes),
            None => bytes.to_vec(),
        };
        let signature = data_encoding::HEXLOWER.encode(&key.sign(&message).to_bytes());
        (signature.into_bytes(), key.verifying_key())
    }

    /// Review RT-5/YA-8: the host that serves the document is not its trust root.
    #[test]
    fn an_update_document_is_trusted_only_under_a_pinned_key() {
        let bytes = document("https://yappers.io/yapps/checklist.xdc").to_string();
        let bytes = bytes.as_bytes();
        let (signature, key) = sign(bytes, Some(YAPP_UPDATE_DOMAIN));
        let parsed = verified_update_document(SRC, bytes, &signature, &[key]).unwrap();
        assert_eq!(parsed.id, "checklist");
        assert_eq!(
            verified_update_document(SRC, bytes, b"", &[key]),
            Err(CatalogError::BadSignature),
            "an unsigned document is refused"
        );
        let (raw, _) = sign(bytes, None);
        assert_eq!(
            verified_update_document(SRC, bytes, &raw, &[key]),
            Err(CatalogError::BadSignature),
            "a signature of another domain is refused"
        );
        let mut changed = bytes.to_vec();
        changed[10] ^= 1;
        assert_eq!(
            verified_update_document(SRC, &changed, &signature, &[key]),
            Err(CatalogError::BadSignature)
        );
        let stranger = ed25519_dalek::SigningKey::from_bytes(&[3; 32]).verifying_key();
        assert_eq!(
            verified_update_document(SRC, bytes, &signature, &[stranger]),
            Err(CatalogError::BadSignature)
        );
        assert_eq!(
            verified_update_document(SRC, bytes, &signature, &[]),
            Err(CatalogError::NotConfigured)
        );
    }

    #[test]
    fn a_signed_document_served_under_another_yapps_name_is_refused() {
        let bytes = document("https://yappers.io/yapps/checklist.xdc").to_string();
        let (signature, key) = sign(bytes.as_bytes(), Some(YAPP_UPDATE_DOMAIN));
        assert_eq!(
            verified_update_document(
                "https://yappers.io/yapps/board.update.json",
                bytes.as_bytes(),
                &signature,
                &[key]
            ),
            Err(CatalogError::InvalidApp)
        );
    }

    #[test]
    fn the_signature_sits_beside_the_document() {
        assert_eq!(
            signature_url(SRC).as_deref(),
            Some("https://yappers.io/yapps/checklist.update.sig")
        );
        assert_eq!(
            signature_url("https://yappers.io/yapps/checklist.xdc"),
            None
        );
        assert_eq!(named_id(SRC), Some("checklist"));
    }

    #[test]
    fn the_bundle_must_match_the_document() {
        let bytes = b"PK\x05\x06".to_vec();
        let mut document = parse_update_document(
            document("https://yappers.io/yapps/checklist.xdc")
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        document.size = bytes.len() as u64;
        document.sha256 = crate::signed_catalog::sha256_hex(&bytes);
        assert_eq!(check_bundle(&bytes, &document), Ok(()));
        assert_eq!(
            check_bundle(b"PK", &document),
            Err(CatalogError::SizeMismatch)
        );
        document.sha256 = "b".repeat(64);
        assert_eq!(
            check_bundle(&bytes, &document),
            Err(CatalogError::HashMismatch)
        );
    }
}

//! The Yapp add link (`yappers://yapps/add?src=<url>`, frozen at the 0.0.2 tag; see
//! `docs/design/yapps-add-link.md`) and the update document it names.
//!
//! `src` is an absolute `https` URL on `yappers.io` below `/yapps/` (the catalog's own asset
//! rule, [`format::valid_release_url`]) that ends in `.update.json` (an update document) or `.xdc`
//! (a bundle). Anything else is refused before any request. An update document names the bundle
//! (on the same host rule), its exact size and SHA-256; the bytes are returned only after both
//! match. A bare `.xdc` has no signed size or hash: the person sees its BLAKE3 and metadata before
//! adding it, and the trust card before it runs.

use serde::Deserialize;

use super::fetch;
use super::format::{self, CatalogError, MAX_APP_BYTES};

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
/// are ignored, so a later document may add a signature or more languages.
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
            let document = parse_update_document(
                &fetch::download_small(src, MAX_UPDATE_DOCUMENT_BYTES).await?,
            )?;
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

//! The signed sticker catalog's format and verifier. Everything here is pure:
//! bytes in, verified packs out. The network and command layers live in
//! `fetch.rs` and `mod.rs`.
//!
//! One catalog entry names a pack, its six-language title and its WebP files.
//! The file URLs are never in the signed JSON: the host builds each one from
//! the signed id, version and file name, so a catalog cannot point a person at
//! another host or path. Every pack is skipped alone when invalid; an unknown
//! pack kind, language or field is not fatal.

use std::collections::BTreeSet;

use ed25519_dalek::VerifyingKey;
use hub_core::sticker::STICKER_MAX_BYTES;
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::signed_catalog::{
    self, Localized, STICKER_CATALOG_DOMAIN, TrustError, bounded_text, is_https_on,
    sanitize_localized, sha256_hex, valid_id, valid_localized, valid_sha256, valid_version,
};

/// The signed `catalog.json` byte bound.
pub(crate) const MAX_CATALOG_BYTES: usize = 256 * 1024;
/// The number of pack entries one catalog may carry.
pub(crate) const MAX_CATALOG_PACKS: usize = 200;
/// The number of stickers one pack may carry.
pub(crate) const MAX_PACK_STICKERS: usize = 60;
/// The most one pack's files may total, compressed.
pub(crate) const MAX_PACK_BYTES: u64 = 20 * 1024 * 1024;
/// One file is a canonical sticker WebP, so it shares the sticker byte bound.
pub(crate) const MAX_FILE_BYTES: u64 = STICKER_MAX_BYTES;

const MAX_NAME_CHARS: usize = 80;
const MAX_NAME_BYTES: usize = 240;
const MAX_AUTHOR_CHARS: usize = 80;
const MAX_AUTHOR_BYTES: usize = 240;
const MAX_STICKER_TITLE_BYTES: usize = 64;
const MAX_FILE_NAME_BYTES: usize = 64;
const MAX_EMOJI: usize = 8;
const MAX_EMOJI_BYTES: usize = 32;

/// Every pack file and the catalog itself are on our own domain, the one the
/// privacy notice names: no third party sees which pack a person opens.
const ASSET_HOSTS: &[&str] = &["yappers.io"];
const STICKERS_PREFIX: &str = "/stickers/";
const PACKS_PREFIX: &str = "/stickers/packs/";

/// The licenses a pack may ship under. Anything else is skipped whole: a pack
/// whose terms this build cannot name is not offered.
pub(crate) const ALLOWED_LICENSES: &[&str] = &["CC0-1.0", "CC-BY-4.0", "MIT", "Apache-2.0"];

/// The only pack kind this build knows. A later catalog may add another kind;
/// that pack is skipped alone rather than failing the catalog.
const PACK_KIND: &str = "stickers";

/// One verified file of a pack. `url` is built here from the signed fields,
/// never read from the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogSticker {
    pub(crate) file: String,
    pub(crate) title: String,
    pub(crate) emoji: Vec<String>,
    pub(crate) sha256: String,
    pub(crate) size: u64,
    pub(crate) url: String,
}

/// One verified pack: the signed metadata and every file it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogPack {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) title: Localized,
    pub(crate) author: String,
    pub(crate) license: String,
    pub(crate) cover: String,
    pub(crate) stickers: Vec<CatalogSticker>,
    pub(crate) total_size: u64,
}

impl CatalogPack {
    /// The cover is one of the stickers; the UI shows that sticker's bytes.
    pub(crate) fn cover_sticker(&self) -> &CatalogSticker {
        self.stickers
            .iter()
            .find(|sticker| sticker.file == self.cover)
            .expect("a validated pack's cover is one of its stickers")
    }

    pub(crate) fn view(&self) -> CatalogPackView {
        CatalogPackView {
            id: self.id.clone(),
            version: self.version.clone(),
            title: self.title.clone(),
            author: self.author.clone(),
            license: self.license.clone(),
            cover: self.cover.clone(),
            sticker_count: self.stickers.len() as u32,
            total_size: self.total_size,
        }
    }
}

/// What the renderer receives for one pack: no URL, no file hash.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogPackView {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) title: Localized,
    pub(crate) author: String,
    pub(crate) license: String,
    pub(crate) cover: String,
    pub(crate) sticker_count: u32,
    pub(crate) total_size: u64,
}

/// One refusal reason, mapped to a stable command code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StickerCatalogError {
    NotConfigured,
    PrivacyRequired,
    NotFetched,
    UnknownPack,
    Offline,
    OversizeCatalog,
    OversizeSignature,
    BadSignature,
    InvalidJson,
    TooManyPacks,
    Stale,
    TooLarge,
    SizeMismatch,
    HashMismatch,
    InvalidSticker,
    Storage,
    /// The catalog file is not published (404): nothing to offer yet, never "offline".
    NotPublished,
}

impl StickerCatalogError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotConfigured => "sticker_catalog_not_configured",
            Self::PrivacyRequired => "sticker_catalog_privacy_required",
            Self::NotFetched => "sticker_catalog_not_fetched",
            Self::UnknownPack => "sticker_catalog_unknown_pack",
            Self::Offline => "sticker_catalog_offline",
            Self::OversizeCatalog => "sticker_catalog_invalid",
            Self::OversizeSignature | Self::BadSignature => "sticker_catalog_signature",
            Self::InvalidJson | Self::TooManyPacks => "sticker_catalog_invalid",
            Self::Stale => "sticker_catalog_stale",
            Self::TooLarge => "sticker_catalog_too_large",
            Self::SizeMismatch => "sticker_catalog_size_mismatch",
            Self::HashMismatch => "sticker_catalog_hash_mismatch",
            Self::InvalidSticker => "sticker_catalog_sticker_invalid",
            Self::Storage => "sticker_catalog_storage",
            Self::NotPublished => "sticker_catalog_not_published",
        }
    }
}

/// How far one catalog may move the generation floor at once. Bound class: refuse of a new
/// action (one bad publish); the floor is not moved, so a later normal publish is accepted.
pub(crate) const MAX_GENERATION_JUMP: u64 = u32::MAX as u64;

/// A verified catalog: its valid packs, the key that signed it and its signed
/// generation.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct VerifiedCatalog {
    pub(crate) packs: Vec<CatalogPack>,
    pub(crate) key: VerifyingKey,
    pub(crate) generation: u64,
}

/// Verify the exact catalog bytes under any pinned key, with the sticker
/// domain, then keep every valid pack. The signature is checked before any
/// JSON is parsed; a broken or invalid pack is skipped alone. The signed
/// `generation` only grows: a catalog older than `min_generation` is refused
/// whole, so an old signed pair cannot bring back a pack the catalog dropped.
pub(crate) fn verify_catalog(
    bytes: &[u8],
    signature: &[u8],
    keys: &[VerifyingKey],
    min_generation: u64,
) -> Result<VerifiedCatalog, StickerCatalogError> {
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(StickerCatalogError::OversizeCatalog);
    }
    let key =
        signed_catalog::verify_signature(bytes, signature, keys, Some(STICKER_CATALOG_DOMAIN))
            .map_err(|error| match error {
                TrustError::OversizeSignature => StickerCatalogError::OversizeSignature,
                TrustError::BadSignature => StickerCatalogError::BadSignature,
            })?;

    #[derive(Deserialize)]
    struct CatalogFile {
        generation: u64,
        packs: Vec<serde_json::Value>,
    }
    let file: CatalogFile =
        serde_json::from_slice(bytes).map_err(|_| StickerCatalogError::InvalidJson)?;
    if file.generation < min_generation {
        return Err(StickerCatalogError::Stale);
    }
    // A generation far past the floor (a publishing mistake such as `u64::MAX`) is refused
    // instead of raising the floor for good, so the next normal publish still works
    // (never-brick D05).
    if file.generation > min_generation.saturating_add(MAX_GENERATION_JUMP) {
        return Err(StickerCatalogError::Stale);
    }
    if file.packs.len() > MAX_CATALOG_PACKS {
        return Err(StickerCatalogError::TooManyPacks);
    }
    let mut ids = BTreeSet::new();
    let mut kept = Vec::new();
    for value in file.packs {
        let Ok(raw) = serde_json::from_value::<RawPack>(value) else {
            continue;
        };
        let Ok(pack) = validate_pack(raw) else {
            continue;
        };
        if !ids.insert(pack.id.clone()) {
            continue;
        }
        kept.push(pack);
    }
    Ok(VerifiedCatalog {
        packs: kept,
        key,
        generation: file.generation,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPack {
    #[serde(default)]
    kind: Option<String>,
    id: String,
    version: String,
    title: Localized,
    author: String,
    license: String,
    cover: String,
    stickers: Vec<RawSticker>,
    total_size: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSticker {
    file: String,
    title: String,
    #[serde(default)]
    emoji: Vec<String>,
    sha256: String,
    size: u64,
}

fn validate_pack(raw: RawPack) -> Result<CatalogPack, StickerCatalogError> {
    if raw.kind.as_deref().is_some_and(|kind| kind != PACK_KIND) {
        return Err(StickerCatalogError::InvalidJson);
    }
    if !valid_id(&raw.id) || !valid_version(&raw.version) {
        return Err(StickerCatalogError::InvalidJson);
    }
    let mut title = raw.title;
    sanitize_localized(&mut title);
    if !valid_localized(&title, MAX_NAME_CHARS, MAX_NAME_BYTES) {
        return Err(StickerCatalogError::InvalidJson);
    }
    if !bounded_text(&raw.author, MAX_AUTHOR_CHARS, MAX_AUTHOR_BYTES) {
        return Err(StickerCatalogError::InvalidJson);
    }
    if !ALLOWED_LICENSES.contains(&raw.license.as_str()) {
        return Err(StickerCatalogError::InvalidJson);
    }
    if !valid_file_name(&raw.cover)
        || raw.stickers.is_empty()
        || raw.stickers.len() > MAX_PACK_STICKERS
    {
        return Err(StickerCatalogError::InvalidJson);
    }

    let mut files = BTreeSet::new();
    let mut stickers = Vec::with_capacity(raw.stickers.len());
    let mut total_size = 0u64;
    for sticker in raw.stickers {
        if !valid_file_name(&sticker.file)
            || !files.insert(sticker.file.clone())
            || !bounded_text(
                &sticker.title,
                MAX_STICKER_TITLE_BYTES,
                MAX_STICKER_TITLE_BYTES,
            )
            || sticker.emoji.len() > MAX_EMOJI
            || sticker
                .emoji
                .iter()
                .any(|emoji| !bounded_text(emoji, MAX_EMOJI_BYTES, MAX_EMOJI_BYTES))
            || !valid_sha256(&sticker.sha256)
            || !(1..=MAX_FILE_BYTES).contains(&sticker.size)
        {
            return Err(StickerCatalogError::InvalidJson);
        }
        let url = pack_file_url(&raw.id, &raw.version, &sticker.file);
        let Ok(parsed) = Url::parse(&url) else {
            return Err(StickerCatalogError::InvalidJson);
        };
        if !is_pack_asset(&parsed) {
            return Err(StickerCatalogError::InvalidJson);
        }
        total_size = total_size.saturating_add(sticker.size);
        stickers.push(CatalogSticker {
            file: sticker.file,
            title: sticker.title,
            emoji: sticker.emoji,
            sha256: sticker.sha256,
            size: sticker.size,
            url,
        });
    }
    if total_size != raw.total_size || total_size == 0 || total_size > MAX_PACK_BYTES {
        return Err(StickerCatalogError::InvalidJson);
    }
    if !files.contains(&raw.cover) {
        return Err(StickerCatalogError::InvalidJson);
    }
    Ok(CatalogPack {
        id: raw.id,
        version: raw.version,
        title,
        author: raw.author,
        license: raw.license,
        cover: raw.cover,
        stickers,
        total_size,
    })
}

/// A pack file is a lowercase `.webp` slug: no path separators, no query.
fn valid_file_name(file: &str) -> bool {
    let Some(stem) = file.strip_suffix(".webp") else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= MAX_FILE_NAME_BYTES - ".webp".len()
        && matches!(stem.as_bytes()[0], b'a'..=b'z' | b'0'..=b'9')
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !stem.ends_with('-')
}

/// The one URL a file of this signed pack may come from.
pub(crate) fn pack_file_url(id: &str, version: &str, file: &str) -> String {
    format!("https://yappers.io/stickers/packs/{id}/{version}/{file}")
}

/// Whether `url` is the fixed catalog location or a pack file below it.
pub(crate) fn is_catalog_asset(url: &Url) -> bool {
    is_https_on(url, ASSET_HOSTS)
        && url.path().starts_with(STICKERS_PREFIX)
        && url.path().len() > STICKERS_PREFIX.len()
        && url.query().is_none()
}

/// Whether `url` is a pack file: our host, the fixed pack prefix, no query.
pub(crate) fn is_pack_asset(url: &Url) -> bool {
    is_https_on(url, ASSET_HOSTS)
        && url.path().starts_with(PACKS_PREFIX)
        && url.path().len() > PACKS_PREFIX.len()
        && url.query().is_none()
}

/// One downloaded file, checked against its signed size and SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DownloadedFile {
    pub(crate) sticker: CatalogSticker,
    pub(crate) bytes: Vec<u8>,
}

/// Refuse a file whose bytes are not the signed ones.
pub(crate) fn check_file(
    sticker: &CatalogSticker,
    bytes: &[u8],
) -> Result<(), StickerCatalogError> {
    if bytes.len() as u64 != sticker.size {
        return Err(StickerCatalogError::SizeMismatch);
    }
    if sha256_hex(bytes) != sticker.sha256 {
        return Err(StickerCatalogError::HashMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ed25519_dalek::{Signer, SigningKey};

    use super::*;
    use crate::signed_catalog::{domain_message, sha256_hex};

    fn signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn title() -> Localized {
        Localized(BTreeMap::from([
            ("en".to_owned(), "Dots".to_owned()),
            ("tr".to_owned(), "Noktalar".to_owned()),
            ("de".to_owned(), "Punkte".to_owned()),
            ("es".to_owned(), "Puntos".to_owned()),
            ("fr".to_owned(), "Points".to_owned()),
            ("pt-BR".to_owned(), "Pontos".to_owned()),
        ]))
    }

    fn raw_pack(id: &str) -> serde_json::Value {
        serde_json::json!({
            "kind": "stickers",
            "id": id,
            "version": "1.0.0",
            "title": title().0,
            "author": "Yappers",
            "license": "CC0-1.0",
            "cover": "one.webp",
            "stickers": [
                {
                    "file": "one.webp",
                    "title": "One",
                    "emoji": ["1️⃣"],
                    "sha256": "a".repeat(64),
                    "size": 100
                },
                {
                    "file": "two.webp",
                    "title": "Two",
                    "emoji": ["2️⃣"],
                    "sha256": "b".repeat(64),
                    "size": 200
                }
            ],
            "totalSize": 300
        })
    }

    fn signed_json(value: serde_json::Value) -> (Vec<u8>, Vec<u8>) {
        let bytes = serde_json::to_vec(&value).unwrap();
        let signature = signing_key(7).sign(&domain_message(STICKER_CATALOG_DOMAIN, &bytes));
        let signature = data_encoding::HEXLOWER.encode(signature.to_bytes().as_ref());
        (bytes, signature.into_bytes())
    }

    fn signed(packs: Vec<serde_json::Value>) -> (Vec<u8>, Vec<u8>) {
        signed_json(serde_json::json!({ "generation": 1, "packs": packs }))
    }

    #[test]
    fn a_catalog_signed_under_the_sticker_domain_verifies() {
        let (bytes, signature) = signed(vec![raw_pack("example")]);
        let verified =
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).unwrap();
        assert_eq!(verified.packs.len(), 1);
        assert_eq!(verified.packs[0].id, "example");
        assert_eq!(verified.packs[0].total_size, 300);
        assert_eq!(verified.packs[0].cover_sticker().file, "one.webp");
        assert_eq!(verified.packs[0].title.0.len(), 6);
        assert_eq!(
            verified.packs[0].stickers[0].url,
            pack_file_url("example", "1.0.0", "one.webp")
        );
    }

    #[test]
    fn a_yapps_signed_payload_is_refused_as_stickers() {
        let (bytes, _signature) = signed(vec![raw_pack("example")]);
        // A Yapps-style raw signature over the same payload is not a sticker catalog.
        let raw_signature = signing_key(7).sign(&bytes);
        let raw_signature = data_encoding::HEXLOWER
            .encode(raw_signature.to_bytes().as_ref())
            .into_bytes();
        assert_eq!(
            verify_catalog(&bytes, &raw_signature, &[signing_key(7).verifying_key()], 0),
            Err(StickerCatalogError::BadSignature)
        );
    }

    #[test]
    fn an_older_generation_is_refused() {
        let key = [signing_key(7).verifying_key()];
        let at = |generation: u64| {
            signed_json(serde_json::json!({
                "generation": generation,
                "packs": [raw_pack("example")]
            }))
        };
        let (newer, newer_signature) = at(2);
        let accepted = verify_catalog(&newer, &newer_signature, &key, 0).unwrap();
        assert_eq!(accepted.generation, 2);
        let (older, older_signature) = at(1);
        assert_eq!(
            verify_catalog(&older, &older_signature, &key, accepted.generation),
            Err(StickerCatalogError::Stale)
        );
        assert!(verify_catalog(&newer, &newer_signature, &key, accepted.generation).is_ok());
    }

    /// D05 (never-brick): an absurd generation does not raise the floor for good.
    #[test]
    fn a_generation_far_past_the_floor_is_refused_and_leaves_the_floor() {
        let key = [signing_key(7).verifying_key()];
        let at = |generation: u64| {
            signed_json(serde_json::json!({
                "generation": generation,
                "packs": [raw_pack("example")]
            }))
        };
        let (absurd, absurd_signature) = at(u64::MAX);
        assert_eq!(
            verify_catalog(&absurd, &absurd_signature, &key, 3),
            Err(StickerCatalogError::Stale)
        );
        let (next, next_signature) = at(4);
        assert!(verify_catalog(&next, &next_signature, &key, 3).is_ok());
    }

    #[test]
    fn one_changed_byte_is_refused() {
        let (mut bytes, signature) = signed(vec![raw_pack("example")]);
        bytes[0] ^= 1;
        assert_eq!(
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0),
            Err(StickerCatalogError::BadSignature)
        );
    }

    #[test]
    fn a_catalog_over_256_kib_is_refused_before_parsing() {
        let bytes = vec![b' '; MAX_CATALOG_BYTES + 1];
        assert_eq!(
            verify_catalog(&bytes, &[0; 128], &[signing_key(7).verifying_key()], 0),
            Err(StickerCatalogError::OversizeCatalog)
        );
    }

    #[test]
    fn more_than_two_hundred_packs_is_refused() {
        let packs = (0..=MAX_CATALOG_PACKS)
            .map(|index| raw_pack(&format!("pack-{index}")))
            .collect();
        let (bytes, signature) = signed(packs);
        assert_eq!(
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0),
            Err(StickerCatalogError::TooManyPacks)
        );
    }

    #[test]
    fn a_pack_with_unknown_fields_or_another_language_keeps_the_known_part() {
        let mut pack = raw_pack("example");
        pack["future"] = serde_json::json!({"permission": "none"});
        pack["title"]["it"] = serde_json::json!("Punti");
        pack["stickers"][0]["future"] = serde_json::json!(true);
        let (bytes, signature) = signed_json(serde_json::json!({
            "generation": 1,
            "packs": [pack],
            "later": {"kinds": ["stickers", "sound"]}
        }));
        let verified =
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).unwrap();
        assert_eq!(verified.packs.len(), 1);
        assert_eq!(
            verified.packs[0].title.0.get("it").map(String::as_str),
            Some("Punti")
        );
    }

    #[test]
    fn an_unknown_pack_kind_is_skipped_alone() {
        let mut unknown = raw_pack("future");
        unknown["kind"] = serde_json::json!("sounds");
        let (bytes, signature) = signed(vec![unknown, raw_pack("example")]);
        let verified =
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).unwrap();
        assert_eq!(
            verified
                .packs
                .iter()
                .map(|pack| pack.id.as_str())
                .collect::<Vec<_>>(),
            ["example"]
        );
    }

    #[test]
    fn invalid_packs_are_skipped_alone() {
        let cases: Vec<fn(&mut serde_json::Value)> = vec![
            |pack| pack["license"] = serde_json::json!("GPL-3.0"),
            |pack| pack["version"] = serde_json::json!("1.0"),
            |pack| pack["author"] = serde_json::json!(""),
            |pack| pack["cover"] = serde_json::json!("missing.webp"),
            |pack| pack["stickers"][0]["sha256"] = serde_json::json!("A".repeat(64)),
            |pack| pack["stickers"][0]["size"] = serde_json::json!(MAX_FILE_BYTES + 1),
            |pack| pack["stickers"][0]["file"] = serde_json::json!("../escape.webp"),
            |pack| pack["stickers"][0]["title"] = serde_json::json!("a".repeat(65)),
            |pack| pack["totalSize"] = serde_json::json!(301),
            |pack| {
                pack["title"].as_object_mut().unwrap().remove("en");
            },
        ];
        for mutate in cases {
            let mut bad = raw_pack("bad");
            mutate(&mut bad);
            let (bytes, signature) = signed(vec![bad, raw_pack("example")]);
            let verified =
                verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).unwrap();
            assert_eq!(verified.packs.len(), 1, "the good pack must survive");
            assert_eq!(verified.packs[0].id, "example");
        }
    }

    #[test]
    fn a_pack_over_sixty_stickers_or_twenty_mib_is_skipped() {
        let mut many = raw_pack("many");
        let mut stickers = Vec::new();
        let mut total_size = 0u64;
        for index in 0..(MAX_PACK_STICKERS + 1) {
            stickers.push(serde_json::json!({
                "file": format!("s-{index}.webp"),
                "title": "S",
                "emoji": [],
                "sha256": "a".repeat(64),
                "size": 1
            }));
            total_size += 1;
        }
        many["stickers"] = serde_json::json!(stickers);
        many["cover"] = serde_json::json!("s-0.webp");
        many["totalSize"] = serde_json::json!(total_size);

        let mut huge = raw_pack("huge");
        // 41 files at the 512 KiB sticker bound exceed the 20 MiB pack bound
        // while staying under the 60-file cap.
        let mut large = Vec::new();
        for index in 0..41 {
            large.push(serde_json::json!({
                "file": format!("big-{index}.webp"),
                "title": "B",
                "emoji": [],
                "sha256": "b".repeat(64),
                "size": MAX_FILE_BYTES
            }));
        }
        huge["stickers"] = serde_json::json!(large);
        huge["cover"] = serde_json::json!("big-0.webp");
        huge["totalSize"] = serde_json::json!(41 * MAX_FILE_BYTES);
        let (bytes, signature) = signed(vec![many, huge, raw_pack("example")]);
        let verified =
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).unwrap();
        assert_eq!(
            verified
                .packs
                .iter()
                .map(|pack| pack.id.as_str())
                .collect::<Vec<_>>(),
            ["example"]
        );
    }

    #[test]
    fn a_duplicate_id_keeps_the_first_pack() {
        let mut second = raw_pack("example");
        second["version"] = serde_json::json!("2.0.0");
        let (bytes, signature) = signed(vec![raw_pack("example"), second]);
        let verified =
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).unwrap();
        assert_eq!(verified.packs.len(), 1);
        assert_eq!(verified.packs[0].version, "1.0.0");
    }

    #[test]
    fn every_pack_file_url_is_on_our_own_stickers_path() {
        for valid in [
            "https://yappers.io/stickers/packs/example/1.0.0/one.webp",
            "https://yappers.io/stickers/catalog.json",
        ] {
            assert!(is_catalog_asset(&Url::parse(valid).unwrap()), "{valid}");
        }
        for refused in [
            "https://example.com/stickers/packs/example/1.0.0/one.webp",
            "https://yappers.io/yapps/example.xdc",
            "https://yappers.io/stickers/",
            "http://yappers.io/stickers/packs/example/1.0.0/one.webp",
            "https://yappers.io/stickers/packs/example/1.0.0/one.webp?x=1",
            "https://yappers.io/stickers/packs/example/1.0.0/one.webp#f",
        ] {
            let url = Url::parse(refused).unwrap();
            assert!(!is_pack_asset(&url), "{refused}");
        }
        assert!(is_pack_asset(
            &Url::parse("https://yappers.io/stickers/packs/example/1.0.0/one.webp").unwrap()
        ));
    }

    #[test]
    fn a_file_with_the_wrong_size_or_hash_is_refused() {
        let (bytes, signature) = signed(vec![raw_pack("example")]);
        let verified =
            verify_catalog(&bytes, &signature, &[signing_key(7).verifying_key()], 0).unwrap();
        let sticker = &verified.packs[0].stickers[0];
        assert_eq!(
            check_file(sticker, &vec![0; sticker.size as usize + 1]),
            Err(StickerCatalogError::SizeMismatch)
        );
        assert_eq!(
            check_file(sticker, &vec![0; sticker.size as usize]),
            Err(StickerCatalogError::HashMismatch)
        );
        let mut good = vec![0; sticker.size as usize];
        let good_hash = sha256_hex(&good);
        let mut sticker = sticker.clone();
        sticker.sha256 = good_hash;
        assert_eq!(check_file(&sticker, &good), Ok(()));
        good.push(1);
        assert_eq!(
            check_file(&sticker, &good),
            Err(StickerCatalogError::SizeMismatch)
        );
    }

    #[test]
    fn every_error_maps_to_one_command_code() {
        assert_eq!(
            StickerCatalogError::BadSignature.code(),
            "sticker_catalog_signature"
        );
        assert_eq!(StickerCatalogError::Stale.code(), "sticker_catalog_stale");
        assert_eq!(
            StickerCatalogError::HashMismatch.code(),
            "sticker_catalog_hash_mismatch"
        );
        assert_eq!(
            StickerCatalogError::InvalidSticker.code(),
            "sticker_catalog_sticker_invalid"
        );
    }
}

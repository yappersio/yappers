//! The trust primitives two signed catalogs share: the pinned Ed25519 keys,
//! domain-separated signature verification, the catalog generation rule's
//! helpers, localized text and the URL allowlist checks. The Yapps catalog
//! (`webxdc_catalog`), the sticker catalog (`sticker_catalog`) and the
//! community relay and mailbox list (`community_catalog`) keep their own
//! formats and bounds; only this trust surface is common.
//!
//! A signature covers a domain string and a NUL byte before the exact payload
//! bytes when the catalog names a domain. The Yapps catalog signs its payload
//! raw, as it shipped; the sticker catalog signs under
//! [`STICKER_CATALOG_DOMAIN`], so neither signature can ever verify as the
//! other, even though both use the same pinned keys.

use std::borrow::Cow;
use std::collections::BTreeMap;

use ed25519_dalek::{Signature, VerifyingKey};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The `catalog.sig` file bound; the signature itself is 128 hex characters.
pub(crate) const MAX_SIGNATURE_BYTES: usize = 512;
/// The most languages one localized field keeps.
pub(crate) const MAX_LANGUAGES: usize = 16;
/// The longest catalog id.
pub(crate) const MAX_ID_BYTES: usize = 64;

/// The sticker catalog's signature domain. A Yapps signature is over the raw
/// bytes, never over this prefix, so the two catalogs cannot be confused.
pub(crate) const STICKER_CATALOG_DOMAIN: &str = "yappers-sticker-catalog-v1";

/// The community relay and mailbox list's signature domain, distinct from both
/// other catalogs so no signature of theirs verifies as this list.
pub(crate) const COMMUNITY_CATALOG_DOMAIN: &str = "yappers-community-catalog-v1";

/// The Yapp update document's signature domain (`webxdc_catalog/link.rs`):
/// the add link and Update trust a document only under a pinned key.
pub(crate) const YAPP_UPDATE_DOMAIN: &str = "yappers-yapp-update-v1";

/// 64 lowercase hex characters: the main catalog key, shared with Yapps.
pub(crate) const MAIN_PUBLIC_KEY_HEX: &str =
    "b6426ef2efde57f5541b296326578e551f851f7dc890d5035af4fe85431f7ea4";

/// 64 lowercase hex characters: the backup catalog key, shared with Yapps.
pub(crate) const BACKUP_PUBLIC_KEY_HEX: &str =
    "db848ab275a286fad9dddb3cb90b702966ed9686a1e80a14cb28c2a8c22e7c41";

/// Why a signature was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrustError {
    OversizeSignature,
    BadSignature,
}

/// The pinned keys that are configured. A placeholder or malformed constant is
/// skipped, so it can never verify anything.
pub(crate) fn pinned_keys() -> Vec<VerifyingKey> {
    [MAIN_PUBLIC_KEY_HEX, BACKUP_PUBLIC_KEY_HEX]
        .into_iter()
        .filter_map(decode_pinned_key)
        .collect()
}

/// One pinned constant, or `None` for the all-zero placeholder and for bytes
/// that are not a valid Ed25519 public key.
fn decode_pinned_key(hex: &str) -> Option<VerifyingKey> {
    let bytes = data_encoding::HEXLOWER.decode(hex.as_bytes()).ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    if bytes == [0; 32] {
        return None;
    }
    VerifyingKey::from_bytes(&bytes).ok()
}

/// SHA-256 of the raw public key bytes, shown beside a catalog so a person can
/// compare it with the published fingerprint.
pub(crate) fn fingerprint(key: &VerifyingKey) -> String {
    sha256_hex(key.as_bytes())
}

/// The exact bytes a domain-separated signature covers: the domain, one NUL
/// separator, then the payload.
pub(crate) fn domain_message(domain: &str, bytes: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(domain.len() + 1 + bytes.len());
    message.extend_from_slice(domain.as_bytes());
    message.push(0);
    message.extend_from_slice(bytes);
    message
}

/// Verify `signature` (128 lowercase hex, optionally newline-terminated) over
/// `bytes` under any pinned key. `Some(domain)` verifies the domain-separated
/// message; `None` verifies the raw bytes (the Yapps catalog's shipped rule).
///
/// The separation is deliberately one-sided. The Yapps verifier must keep
/// checking its published raw signatures, so changing it to a domain would
/// invalidate the shipped catalog. A sticker signature therefore never
/// verifies as Yapps, but a raw Yapps signature over `domain\0<payload>` would
/// verify as stickers. That input is unreachable because every signer signs a
/// JSON object (`{"generation":…`), and no JSON object can begin with the
/// domain prefix; the test below pins that fact.
pub(crate) fn verify_signature(
    bytes: &[u8],
    signature: &[u8],
    keys: &[VerifyingKey],
    domain: Option<&str>,
) -> Result<VerifyingKey, TrustError> {
    let signature = decode_signature(signature)?;
    let message: Cow<'_, [u8]> = match domain {
        Some(domain) => Cow::Owned(domain_message(domain, bytes)),
        None => Cow::Borrowed(bytes),
    };
    keys.iter()
        .find(|key| key.verify_strict(message.as_ref(), &signature).is_ok())
        .copied()
        .ok_or(TrustError::BadSignature)
}

fn decode_signature(bytes: &[u8]) -> Result<Signature, TrustError> {
    if bytes.len() > MAX_SIGNATURE_BYTES {
        return Err(TrustError::OversizeSignature);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| TrustError::BadSignature)?;
    let text = text.trim_end_matches(['\r', '\n']);
    if text.len() != 128
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(TrustError::BadSignature);
    }
    let decoded = data_encoding::HEXLOWER
        .decode(text.as_bytes())
        .map_err(|_| TrustError::BadSignature)?;
    let decoded: [u8; 64] = decoded.try_into().map_err(|_| TrustError::BadSignature)?;
    Ok(Signature::from_bytes(&decoded))
}

/// Lowercase SHA-256 hex of arbitrary bytes.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

/// The catalog's localized text: a map of BCP-47-ish language key to text.
/// `en` is required; any other language is kept, and the renderer picks the
/// person's locale with English as the fallback.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Localized(pub(crate) BTreeMap<String, String>);

/// Keep English and as many other valid-tag languages as the cap allows. Extra
/// languages and bad tags are dropped silently; text bounds are checked when
/// the entry is validated, so a bad `en` makes the entry invalid.
pub(crate) fn sanitize_localized(value: &mut Localized) {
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
/// key is one BCP-47-ish tag.
pub(crate) fn valid_localized(value: &Localized, max_chars: usize, max_bytes: usize) -> bool {
    (1..=MAX_LANGUAGES).contains(&value.0.len())
        && value
            .0
            .get("en")
            .is_some_and(|text| bounded_text(text, max_chars, max_bytes))
        && value.0.iter().all(|(language, text)| {
            valid_language(language) && bounded_text(text, max_chars, max_bytes)
        })
}

pub(crate) fn valid_language(value: &str) -> bool {
    let bytes = value.as_bytes();
    (2..=35).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

pub(crate) fn bounded_text(value: &str, max_chars: usize, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.chars().count() <= max_chars
        && value.len() <= max_bytes
        && !value.chars().any(char::is_control)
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

pub(crate) fn valid_version(value: &str) -> bool {
    if value.len() > 32 || value.chars().any(char::is_control) {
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

/// The order of two versions that pass [`valid_version`]: the numeric core,
/// then a release above any of its pre-releases, then the pre-release
/// identifiers as semantic versioning orders them.
pub(crate) fn version_order(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let split = |value: &str| -> (Vec<u64>, Option<String>) {
        let (core, pre) = match value.split_once('-') {
            Some((core, pre)) => (core, Some(pre.to_owned())),
            None => (value, None),
        };
        (
            core.split('.')
                .map(|part| part.parse().unwrap_or(0))
                .collect(),
            pre,
        )
    };
    let (left_core, left_pre) = split(left);
    let (right_core, right_pre) = split(right);
    left_core
        .cmp(&right_core)
        .then_with(|| match (left_pre, right_pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(left), Some(right)) => {
                let mut left = left.split('.');
                let mut right = right.split('.');
                loop {
                    match (left.next(), right.next()) {
                        (None, None) => return Ordering::Equal,
                        (None, Some(_)) => return Ordering::Less,
                        (Some(_), None) => return Ordering::Greater,
                        (Some(a), Some(b)) => {
                            let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                                (Ok(a), Ok(b)) => a.cmp(&b),
                                (Ok(_), Err(_)) => Ordering::Less,
                                (Err(_), Ok(_)) => Ordering::Greater,
                                (Err(_), Err(_)) => a.cmp(b),
                            };
                            if order != Ordering::Equal {
                                return order;
                            }
                        }
                    }
                }
            }
        })
}

pub(crate) fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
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

pub(crate) fn parse_https(value: &str) -> Option<Url> {
    if value.is_empty() || value.len() > 2_048 || value.chars().any(char::is_control) {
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

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    fn signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    #[test]
    fn versions_order_as_semantic_versions() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        assert_eq!(version_order("1.3.0", "1.2.9"), Greater);
        assert_eq!(version_order("1.10.0", "1.9.0"), Greater);
        assert_eq!(version_order("1.3.0", "1.3.0"), Equal);
        assert_eq!(version_order("1.3.0-beta", "1.3.0"), Less);
        assert_eq!(version_order("1.3.0-beta.2", "1.3.0-beta.10"), Less);
        assert_eq!(version_order("1.3.0-beta", "1.3.0-alpha"), Greater);
        assert_eq!(version_order("1.3.0-1", "1.3.0-beta"), Less);
        assert_eq!(version_order("1.3.0-beta", "1.3.0-beta.1"), Less);
    }

    fn signed(bytes: &[u8], domain: Option<&str>) -> Vec<u8> {
        let message = match domain {
            Some(domain) => domain_message(domain, bytes),
            None => bytes.to_vec(),
        };
        data_encoding::HEXLOWER
            .encode(signing_key(7).sign(&message).to_bytes().as_ref())
            .into_bytes()
    }

    #[test]
    fn the_pinned_constants_are_two_hex_public_keys() {
        for hex in [MAIN_PUBLIC_KEY_HEX, BACKUP_PUBLIC_KEY_HEX] {
            assert_eq!(hex.len(), 64);
            assert!(
                hex.bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
            let key = decode_pinned_key(hex).expect("a pinned key decodes");
            assert_eq!(
                key.as_bytes(),
                data_encoding::HEXLOWER
                    .decode(hex.as_bytes())
                    .unwrap()
                    .as_slice()
            );
        }
    }

    #[test]
    fn the_pinned_fingerprints_match_the_published_ones() {
        let main = decode_pinned_key(MAIN_PUBLIC_KEY_HEX).unwrap();
        let backup = decode_pinned_key(BACKUP_PUBLIC_KEY_HEX).unwrap();
        assert_eq!(
            fingerprint(&main),
            "00fb8ab8b0680dd373ec616c3073e11580a248e932740ab50b1621b420c9da4d"
        );
        assert_eq!(
            fingerprint(&backup),
            "67b87126ecd04508c27bae1508194a43c94f3b4da754cd497f1c3c304203340b"
        );
    }

    #[test]
    fn the_placeholder_is_never_a_key() {
        assert_eq!(decode_pinned_key(&"0".repeat(64)), None);
        assert_eq!(decode_pinned_key("not hex"), None);
    }

    #[test]
    fn a_domain_separated_signature_never_verifies_in_the_other_context() {
        let bytes = b"{\"generation\":1}";
        let keys = [signing_key(7).verifying_key()];
        let raw = signed(bytes, None);
        let stickered = signed(bytes, Some(STICKER_CATALOG_DOMAIN));
        assert!(verify_signature(bytes, &raw, &keys, None).is_ok());
        assert_eq!(
            verify_signature(bytes, &raw, &keys, Some(STICKER_CATALOG_DOMAIN)),
            Err(TrustError::BadSignature)
        );
        assert!(verify_signature(bytes, &stickered, &keys, Some(STICKER_CATALOG_DOMAIN)).is_ok());
        assert_eq!(
            verify_signature(bytes, &stickered, &keys, None),
            Err(TrustError::BadSignature)
        );
    }

    #[test]
    fn the_one_sided_separation_needs_a_yapps_payload_that_is_not_json() {
        // A Yapps signature is over raw bytes. It could only pass the sticker
        // domain check if those raw bytes were `domain\0<sticker payload>`,
        // which starts with the domain, not with the `{` every signed catalog
        // object starts with.
        let payload = b"{\"generation\":1,\"packs\":[]}";
        let disguised = domain_message(STICKER_CATALOG_DOMAIN, payload);
        assert!(!disguised.starts_with(b"{"));
        assert!(serde_json::from_slice::<serde_json::Value>(&disguised).is_err());
        let signature = signing_key(7).sign(&disguised);
        let signature = data_encoding::HEXLOWER
            .encode(signature.to_bytes().as_ref())
            .into_bytes();
        let keys = [signing_key(7).verifying_key()];
        assert!(
            verify_signature(payload, &signature, &keys, Some(STICKER_CATALOG_DOMAIN)).is_ok(),
            "the caveat is real, and only the JSON-object rule closes it"
        );
    }

    #[test]
    fn an_oversized_or_tampered_signature_is_refused() {
        let bytes = b"catalog";
        let keys = [signing_key(7).verifying_key()];
        assert_eq!(
            verify_signature(bytes, &vec![b'a'; MAX_SIGNATURE_BYTES + 1], &keys, None),
            Err(TrustError::OversizeSignature)
        );
        let mut signature = signed(bytes, None);
        signature[0] ^= 1;
        assert_eq!(
            verify_signature(bytes, &signature, &keys, None),
            Err(TrustError::BadSignature)
        );
    }
}

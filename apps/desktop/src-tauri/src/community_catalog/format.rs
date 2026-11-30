//! The community list's signed format: one JSON file with two sections,
//! `relays` and `mailboxes`, signed under [`COMMUNITY_CATALOG_DOMAIN`] with
//! the pinned catalog keys the Yapps and sticker catalogs use.
//!
//! The whole file must verify, parse, be in this build's format version and
//! inside its validity window, or nothing of it is used. One bad entry is
//! dropped alone, so a typo in one operator's line never hides the others.
//! Nothing here can remove the build's default relays or mailbox, or select
//! anything: the list only offers entries a person may tick.

use std::collections::BTreeSet;

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::signed_catalog::{
    self, COMMUNITY_CATALOG_DOMAIN, TrustError, bounded_text, parse_https, valid_id,
};
use crate::state::mailbox_settings::{MailboxCatalogSource, catalog};

/// This build reads format version 1 only; a newer list keeps the cache.
pub(crate) const FORMAT_VERSION: u32 = 1;
/// The whole signed file.
pub(crate) const MAX_CATALOG_BYTES: usize = 128 * 1024;
/// Entries per section.
pub(crate) const MAX_RELAYS: usize = 64;
pub(crate) const MAX_MAILBOXES: usize = 64;
/// A list may promise at most this long a life, so an old signed file cannot be
/// replayed for years.
pub(crate) const MAX_VALIDITY_SECS: u64 = 400 * 24 * 60 * 60;
/// `catalog_entry` hex: twice the mailbox catalog entry bound (2362 bytes).
const MAX_CATALOG_ENTRY_HEX: usize = 2 * 2362;

/// Why a fetched or cached list was not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommunityCatalogError {
    Offline,
    TooLarge,
    OversizeCatalog,
    OversizeSignature,
    BadSignature,
    InvalidJson,
    UnsupportedVersion,
    InvalidWindow,
    Expired,
    Stale,
    TooManyEntries,
}

impl CommunityCatalogError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::TooLarge | Self::OversizeCatalog | Self::OversizeSignature => "too_large",
            Self::BadSignature => "bad_signature",
            Self::InvalidJson | Self::TooManyEntries | Self::InvalidWindow => "invalid",
            Self::UnsupportedVersion => "needs_newer_app",
            Self::Expired => "expired",
            Self::Stale => "stale",
        }
    }
}

/// Who runs an entry and where to reach them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Operator {
    pub(crate) name: String,
    pub(crate) contact: String,
}

/// Whether anyone may sign up on a mailbox, or only people its operator invites.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MailboxAccess {
    Public,
    Private,
}

/// One relay line, as signed and as cached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RelayEntry {
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) region: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) country: Option<String>,
    pub(crate) operator: Operator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) quic_port: Option<u16>,
}

/// One mailbox line: display fields plus the exact service pin and signed
/// catalog entry the existing mailbox change flow installs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MailboxEntry {
    pub(crate) id: String,
    pub(crate) region: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) country: Option<String>,
    pub(crate) operator: Operator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) notes: Option<String>,
    pub(crate) access: MailboxAccess,
    /// 32 lowercase hex: the stable store id.
    pub(crate) store_id: String,
    /// 64 lowercase hex: the service key that signs `catalog_entry`.
    pub(crate) service_key: String,
    /// Lowercase hex of the exact signed mailbox catalog entry.
    pub(crate) catalog_entry: String,
}

/// A mailbox store this device trusts or once used, and the one key it has
/// under that store id (both lowercase hex). A store id's key never changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KnownPin {
    pub(crate) store_id: String,
    pub(crate) service_key: String,
}

impl KnownPin {
    /// The pin of a configured mailbox source.
    pub(crate) fn of(source: &MailboxCatalogSource) -> Option<Self> {
        let value = serde_json::to_value(source).ok()?;
        let hex = |field: &str| {
            serde_json::from_value::<Vec<u8>>(value.get(field)?.clone())
                .ok()
                .map(|bytes| data_encoding::HEXLOWER.encode(&bytes))
        };
        Some(Self {
            store_id: hex("storeId")?,
            service_key: hex("serviceKey")?,
        })
    }

    /// The pin a cached or listed entry names, when its ids are well formed.
    pub(crate) fn of_entry(entry: &MailboxEntry) -> Option<Self> {
        lower_hex(&entry.store_id, 16)?;
        lower_hex(&entry.service_key, 32)?;
        Some(Self {
            store_id: entry.store_id.clone(),
            service_key: entry.service_key.clone(),
        })
    }
}

/// A list that verified, with only its valid entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedCatalog {
    pub(crate) generated_at: u64,
    pub(crate) expires_at: u64,
    pub(crate) relays: Vec<RelayEntry>,
    pub(crate) mailboxes: Vec<MailboxEntry>,
}

#[derive(Deserialize)]
struct CatalogFile {
    version: u32,
    generated_at: u64,
    expires_at: u64,
    #[serde(default)]
    relays: Vec<serde_json::Value>,
    #[serde(default)]
    mailboxes: Vec<serde_json::Value>,
}

/// Verify `bytes` against `signature` under any of `keys`, then parse and
/// bound it. `now_secs` is the device clock in Unix seconds;
/// `min_generated_at` is the cached list's `generated_at`, so an older signed
/// list never replaces a newer one. `known` are mailbox pins this device
/// already trusts (the bundled ones and the current choice): an entry naming a
/// known store id with a different key is dropped, since a store id's key
/// never changes (a new key is a new store id).
pub(crate) fn verify_catalog(
    bytes: &[u8],
    signature: &[u8],
    keys: &[VerifyingKey],
    now_secs: u64,
    min_generated_at: u64,
    known: &[KnownPin],
) -> Result<VerifiedCatalog, CommunityCatalogError> {
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(CommunityCatalogError::OversizeCatalog);
    }
    signed_catalog::verify_signature(bytes, signature, keys, Some(COMMUNITY_CATALOG_DOMAIN))
        .map_err(|error| match error {
            TrustError::OversizeSignature => CommunityCatalogError::OversizeSignature,
            TrustError::BadSignature => CommunityCatalogError::BadSignature,
        })?;
    let version = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|value| value.get("version").and_then(serde_json::Value::as_u64))
        .ok_or(CommunityCatalogError::InvalidJson)?;
    if version != u64::from(FORMAT_VERSION) {
        return Err(CommunityCatalogError::UnsupportedVersion);
    }
    let file: CatalogFile =
        serde_json::from_slice(bytes).map_err(|_| CommunityCatalogError::InvalidJson)?;
    debug_assert_eq!(file.version, FORMAT_VERSION);
    if file.expires_at <= file.generated_at
        || file.expires_at - file.generated_at > MAX_VALIDITY_SECS
    {
        return Err(CommunityCatalogError::InvalidWindow);
    }
    if now_secs >= file.expires_at {
        return Err(CommunityCatalogError::Expired);
    }
    if file.generated_at < min_generated_at {
        return Err(CommunityCatalogError::Stale);
    }
    if file.relays.len() > MAX_RELAYS || file.mailboxes.len() > MAX_MAILBOXES {
        return Err(CommunityCatalogError::TooManyEntries);
    }
    Ok(VerifiedCatalog {
        generated_at: file.generated_at,
        expires_at: file.expires_at,
        relays: valid_relays(file.relays),
        mailboxes: valid_mailboxes(file.mailboxes, known),
    })
}

/// Every relay value that parses and validates, the first of each id and URL.
pub(crate) fn valid_relays(values: Vec<serde_json::Value>) -> Vec<RelayEntry> {
    let mut ids = BTreeSet::new();
    let mut urls = BTreeSet::new();
    values
        .into_iter()
        .filter_map(|value| serde_json::from_value::<RelayEntry>(value).ok())
        .filter_map(RelayEntry::validated)
        .filter(|entry| ids.insert(entry.id.clone()) && urls.insert(entry.url.clone()))
        .collect()
}

/// Every mailbox value that parses, validates against its own service key and
/// keeps every `known` store's key, the first of each id and store id.
pub(crate) fn valid_mailboxes(
    values: Vec<serde_json::Value>,
    known: &[KnownPin],
) -> Vec<MailboxEntry> {
    let mut ids = BTreeSet::new();
    let mut stores = BTreeSet::new();
    values
        .into_iter()
        .filter_map(|value| serde_json::from_value::<MailboxEntry>(value).ok())
        .filter_map(|entry| entry.validated(known))
        .filter(|entry| ids.insert(entry.id.clone()) && stores.insert(entry.store_id.clone()))
        .collect()
}

impl RelayEntry {
    /// This entry with its URL canonical, or `None` when any field breaks a
    /// rule. The URL obeys the custom relay rules exactly (`CustomRelays::parse`)
    /// and must be `https`: a listed relay is never a loopback one.
    pub(crate) fn validated(mut self) -> Option<Self> {
        if !valid_id(&self.id)
            || !common_fields(
                &self.region,
                self.country.as_deref(),
                &self.operator,
                self.notes.as_deref(),
            )
        {
            return None;
        }
        let relays = hub_net::CustomRelays::parse(&[self.url.as_str()]).ok()?;
        let url = relays.urls().first()?;
        if url.scheme() != "https" {
            return None;
        }
        if self.quic_port == Some(0) {
            return None;
        }
        self.url = url.to_string();
        self.operator.contact = parse_https(&self.operator.contact)?.to_string();
        Some(self)
    }
}

impl MailboxEntry {
    /// This entry when every field obeys its rule and its catalog entry
    /// verifies under its own service key as the existing mailbox catalog
    /// checks it.
    pub(crate) fn validated(mut self, known: &[KnownPin]) -> Option<Self> {
        if !valid_id(&self.id)
            || !common_fields(
                &self.region,
                self.country.as_deref(),
                &self.operator,
                self.notes.as_deref(),
            )
        {
            return None;
        }
        if self.catalog_entry.len() > MAX_CATALOG_ENTRY_HEX {
            return None;
        }
        let source = self.source()?;
        if known
            .iter()
            .any(|pin| pin.store_id == self.store_id && pin.service_key != self.service_key)
        {
            return None;
        }
        let load = catalog::compile(std::slice::from_ref(&source)).ok()?;
        if !load.issues.is_empty() || load.catalog.get(source.store_id).is_none() {
            return None;
        }
        self.operator.contact = parse_https(&self.operator.contact)?.to_string();
        Some(self)
    }

    /// The service pin and signed entry in the shape the mailbox settings take.
    pub(crate) fn source(&self) -> Option<MailboxCatalogSource> {
        let store_id = lower_hex(&self.store_id, 16)?;
        let service_key = lower_hex(&self.service_key, 32)?;
        let entry = lower_hex_any(&self.catalog_entry)?;
        serde_json::from_value(serde_json::json!({
            "storeId": store_id,
            "serviceKey": service_key,
            "catalogEntry": entry,
        }))
        .ok()
    }
}

fn common_fields(
    region: &str,
    country: Option<&str>,
    operator: &Operator,
    notes: Option<&str>,
) -> bool {
    bounded_text(region, 48, 192)
        && country
            .is_none_or(|code| code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase()))
        && bounded_text(&operator.name, 64, 256)
        && notes.is_none_or(|text| bounded_text(text, 280, 1_120))
}

fn lower_hex(text: &str, bytes: usize) -> Option<Vec<u8>> {
    (text.len() == bytes * 2).then_some(())?;
    lower_hex_any(text)
}

fn lower_hex_any(text: &str) -> Option<Vec<u8>> {
    if text.is_empty()
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    data_encoding::HEXLOWER.decode(text.as_bytes()).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;
    use crate::signed_catalog::{STICKER_CATALOG_DOMAIN, domain_message};

    pub(crate) const NOW: u64 = 1_780_000_000;

    pub(crate) fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[9; 32])
    }

    pub(crate) fn keys() -> Vec<VerifyingKey> {
        vec![signing_key().verifying_key()]
    }

    /// The bundled operator mailboxes, as the community list's hex entries.
    pub(crate) fn operator_mailboxes() -> Vec<serde_json::Value> {
        let sources =
            catalog::decode(include_bytes!("../../operator/mailbox-catalog.json")).unwrap();
        sources
            .as_slice()
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let value = serde_json::to_value(source).unwrap();
                let hex = |field: &str| {
                    let bytes: Vec<u8> = serde_json::from_value(value[field].clone()).unwrap();
                    data_encoding::HEXLOWER.encode(&bytes)
                };
                let (id, region, country) = [
                    ("yappers-eu-1", "Europe", "DE"),
                    ("yappers-us-1", "United States", "US"),
                ][index];
                serde_json::json!({
                    "id": id,
                    "region": region,
                    "country": country,
                    "operator": { "name": "Yappers", "contact": "https://yappers.io" },
                    "access": "public",
                    "store_id": hex("storeId"),
                    "service_key": hex("serviceKey"),
                    "catalog_entry": hex("catalogEntry"),
                })
            })
            .collect()
    }

    pub(crate) fn relay(id: &str, url: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "url": url,
            "region": "Europe",
            "country": "DE",
            "operator": { "name": "Example", "contact": "https://example.org/contact" },
            "notes": "No logs.",
            "quic_port": 7842
        })
    }

    pub(crate) fn catalog_json(
        generated_at: u64,
        relays: Vec<serde_json::Value>,
        mailboxes: Vec<serde_json::Value>,
    ) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "generated_at": generated_at,
            "expires_at": generated_at + 180 * 24 * 60 * 60,
            "relays": relays,
            "mailboxes": mailboxes,
        }))
        .unwrap()
    }

    pub(crate) fn sign(bytes: &[u8]) -> Vec<u8> {
        let signature = signing_key().sign(&domain_message(COMMUNITY_CATALOG_DOMAIN, bytes));
        data_encoding::HEXLOWER
            .encode(signature.to_bytes().as_ref())
            .into_bytes()
    }

    fn verify(bytes: &[u8], signature: &[u8]) -> Result<VerifiedCatalog, CommunityCatalogError> {
        verify_catalog(bytes, signature, &keys(), NOW, 0, &[])
    }

    #[test]
    fn the_initial_list_ready_for_signing_keeps_every_entry() {
        let bytes = include_bytes!("../../../../../deploy/relay-catalog/catalog.json");
        let generated_at =
            serde_json::from_slice::<serde_json::Value>(bytes).unwrap()["generated_at"]
                .as_u64()
                .unwrap();
        let verified =
            verify_catalog(bytes, &sign(bytes), &keys(), generated_at + 1, 0, &[]).unwrap();
        let relays: Vec<_> = verified
            .relays
            .iter()
            .map(|entry| entry.url.as_str())
            .collect();
        assert_eq!(
            relays,
            [
                "https://eu-1.relay.yappers.io/",
                "https://us-1.relay.yappers.io/"
            ]
        );
        let mailboxes: Vec<_> = verified
            .mailboxes
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(mailboxes, ["yappers-eu-1", "yappers-us-1"]);
        // Its mailboxes are exactly the bundled operator pins, so a device that trusts those
        // keeps every listed entry.
        let known: Vec<KnownPin> =
            catalog::decode(include_bytes!("../../operator/mailbox-catalog.json"))
                .unwrap()
                .as_slice()
                .iter()
                .filter_map(KnownPin::of)
                .collect();
        let kept =
            verify_catalog(bytes, &sign(bytes), &keys(), generated_at + 1, 0, &known).unwrap();
        assert_eq!(kept.mailboxes.len(), 2);
    }

    #[test]
    fn a_good_list_verifies_with_canonical_urls_and_both_sections() {
        let bytes = catalog_json(
            NOW - 10,
            vec![relay("example-1", "https://relay.example.org")],
            operator_mailboxes(),
        );
        let verified = verify(&bytes, &sign(&bytes)).unwrap();
        assert_eq!(verified.relays.len(), 1);
        assert_eq!(verified.relays[0].url, "https://relay.example.org/");
        assert_eq!(verified.relays[0].quic_port, Some(7842));
        assert_eq!(verified.mailboxes.len(), 2);
        assert!(
            verified
                .mailboxes
                .iter()
                .all(|entry| entry.source().is_some())
        );
    }

    #[test]
    fn a_tampered_unsigned_or_foreign_domain_signature_is_refused() {
        let bytes = catalog_json(NOW - 10, vec![relay("a", "https://a.example.org")], vec![]);
        let mut signature = sign(&bytes);
        signature[3] ^= 1;
        assert_eq!(
            verify(&bytes, &signature),
            Err(CommunityCatalogError::BadSignature)
        );
        assert_eq!(
            verify(&bytes, b""),
            Err(CommunityCatalogError::BadSignature)
        );
        // A sticker-domain or raw (Yapps) signature over the same bytes never verifies here.
        let sticker = signing_key().sign(&domain_message(STICKER_CATALOG_DOMAIN, &bytes));
        let sticker = data_encoding::HEXLOWER
            .encode(sticker.to_bytes().as_ref())
            .into_bytes();
        assert_eq!(
            verify(&bytes, &sticker),
            Err(CommunityCatalogError::BadSignature)
        );
        let raw = signing_key().sign(&bytes);
        let raw = data_encoding::HEXLOWER
            .encode(raw.to_bytes().as_ref())
            .into_bytes();
        assert_eq!(
            verify(&bytes, &raw),
            Err(CommunityCatalogError::BadSignature)
        );
        // A different key signing the right domain is not a pinned key.
        let other = SigningKey::from_bytes(&[4; 32])
            .sign(&domain_message(COMMUNITY_CATALOG_DOMAIN, &bytes));
        let other = data_encoding::HEXLOWER
            .encode(other.to_bytes().as_ref())
            .into_bytes();
        assert_eq!(
            verify(&bytes, &other),
            Err(CommunityCatalogError::BadSignature)
        );
    }

    #[test]
    fn an_oversized_list_is_refused_before_its_signature_is_checked() {
        let mut bytes = catalog_json(NOW - 10, vec![], vec![]);
        bytes.resize(MAX_CATALOG_BYTES + 1, b' ');
        let signature = sign(&bytes);
        assert_eq!(
            verify(&bytes, &signature),
            Err(CommunityCatalogError::OversizeCatalog)
        );
        assert_eq!(
            verify(&bytes[..10], &vec![b'a'; 513]),
            Err(CommunityCatalogError::OversizeSignature)
        );
    }

    #[test]
    fn an_expired_overlong_or_older_list_is_refused() {
        let expired = serde_json::to_vec(&serde_json::json!({
            "version": 1, "generated_at": NOW - 100, "expires_at": NOW, "relays": [], "mailboxes": []
        }))
        .unwrap();
        assert_eq!(
            verify(&expired, &sign(&expired)),
            Err(CommunityCatalogError::Expired)
        );
        let overlong = serde_json::to_vec(&serde_json::json!({
            "version": 1, "generated_at": NOW, "expires_at": NOW + MAX_VALIDITY_SECS + 1, "relays": []
        }))
        .unwrap();
        assert_eq!(
            verify(&overlong, &sign(&overlong)),
            Err(CommunityCatalogError::InvalidWindow)
        );
        let older = catalog_json(NOW - 100, vec![], vec![]);
        assert_eq!(
            verify_catalog(&older, &sign(&older), &keys(), NOW, NOW - 50, &[]),
            Err(CommunityCatalogError::Stale)
        );
        assert!(verify_catalog(&older, &sign(&older), &keys(), NOW, NOW - 100, &[]).is_ok());
    }

    #[test]
    fn a_newer_format_version_is_refused_as_needing_a_newer_app() {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "version": 2, "generated_at": NOW, "expires_at": NOW + 10
        }))
        .unwrap();
        assert_eq!(
            verify(&bytes, &sign(&bytes)),
            Err(CommunityCatalogError::UnsupportedVersion)
        );
    }

    #[test]
    fn too_many_entries_refuse_the_whole_list() {
        let relays = (0..=MAX_RELAYS)
            .map(|index| {
                relay(
                    &format!("r{index}"),
                    &format!("https://r{index}.example.org"),
                )
            })
            .collect();
        let bytes = catalog_json(NOW - 1, relays, vec![]);
        assert_eq!(
            verify(&bytes, &sign(&bytes)),
            Err(CommunityCatalogError::TooManyEntries)
        );
    }

    #[test]
    fn a_bad_entry_is_dropped_alone() {
        let mut bad_contact = relay("bad-contact", "https://c.example.org");
        bad_contact["operator"]["contact"] = "http://insecure.example.org".into();
        let bytes = catalog_json(
            NOW - 1,
            vec![
                relay("good", "https://good.example.org"),
                relay("loopback", "http://localhost:3340"),
                relay("query", "https://q.example.org/?x=1"),
                relay("good", "https://dup-id.example.org"),
                relay("dup-url", "https://good.example.org/"),
                relay("Bad Id", "https://id.example.org"),
                bad_contact,
                serde_json::json!({ "id": "missing-fields" }),
            ],
            vec![],
        );
        let verified = verify(&bytes, &sign(&bytes)).unwrap();
        let ids: Vec<_> = verified
            .relays
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(ids, ["good"]);
    }

    #[test]
    fn a_mailbox_with_a_forged_entry_or_a_changed_known_key_is_dropped() {
        let mut mailboxes = operator_mailboxes();
        // Flip one byte of the signed entry: its own service key no longer verifies it.
        let mut forged = mailboxes[0].clone();
        let entry = forged["catalog_entry"].as_str().unwrap().to_owned();
        let last = entry.len() - 1;
        let flipped = if &entry[last..] == "0" { "1" } else { "0" };
        forged["catalog_entry"] = format!("{}{}", &entry[..last], flipped).into();
        forged["id"] = "forged".into();
        forged["store_id"] = "00".repeat(16).into();
        mailboxes.push(forged);
        let bytes = catalog_json(NOW - 1, vec![], mailboxes.clone());
        let verified = verify(&bytes, &sign(&bytes)).unwrap();
        assert_eq!(verified.mailboxes.len(), 2, "the forged entry is dropped");

        // A device that already pins eu-1's store id under another key keeps that key:
        // the listed entry for that store id is dropped.
        let mut known = catalog::decode(include_bytes!("../../operator/mailbox-catalog.json"))
            .unwrap()
            .into_inner();
        let mut other = serde_json::to_value(&known[0]).unwrap();
        other["serviceKey"] = serde_json::to_value([7_u8; 32]).unwrap();
        known[0] = serde_json::from_value(other).unwrap();
        let known: Vec<KnownPin> = known.iter().filter_map(KnownPin::of).collect();
        let verified = verify_catalog(&bytes, &sign(&bytes), &keys(), NOW, 0, &known).unwrap();
        let ids: Vec<_> = verified
            .mailboxes
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(ids, ["yappers-us-1"]);
    }
}

use hub_core::ids::{ContentId, RoomAttachmentId, RoomBrandingId};
use serde::{Deserialize, Serialize};

use super::model::{
    MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM, PhysicalBlobGcClaim, PhysicalBlobGcClaimToken,
    PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope,
    PhysicalBlobLeaseToken, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobRecord,
    PhysicalBlobServeClass, PhysicalBlobStoreError, PhysicalBlobTag,
};

const VERSION: u16 = 2;
// Store schema 60 dropped the legacy room-branding and Space-attachment
// owners and lease scopes, so every owner and lease now names exactly one
// content id: kind 1 is plain content, kind 2 a scoped attachment (ADR 0055
// plan slices S23b2 and S23c1).
const OWNER_VERSION: u16 = 4;
const LEASE_VERSION: u16 = 4;
// ADR 0055 plan slice S23b2: bumped from 3 to add `PhysicalBlobTag::ScopedAttachment`
// (tag kind 4, reusing the existing `content_id` field exactly as tag kind 1
// does), so a stale-shape row fails its checksum/version check cleanly
// instead of ever being misread.
const CLAIM_VERSION: u16 = 4;
const CHECKSUM_BYTES: usize = 32;
const MAX_RECORD_BYTES: usize = 256;
const MAX_OWNER_BYTES: usize = 512;
const MAX_LEASE_BYTES: usize = 192;
const MAX_CLAIM_BYTES: usize = CHECKSUM_BYTES + 128 + 36 * MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM;

#[derive(Serialize, Deserialize)]
struct StoredRecord {
    version: u16,
    hash: [u8; 32],
    exact_bytes: u64,
    serve_class: u8,
    revision: u64,
    retain_until_ms: u64,
    eligible_after_ms: Option<u64>,
    last_used_at_ms: u64,
}
#[derive(Serialize, Deserialize)]
struct StoredOwner {
    version: u16,
    hash: [u8; 32],
    kind: u8,
    content_id: ContentId,
}
#[derive(Serialize, Deserialize)]
struct StoredLease {
    version: u16,
    token: PhysicalBlobLeaseToken,
    hash: [u8; 32],
    exact_bytes: u64,
    scope_kind: u8,
    content_id: ContentId,
    kind: u8,
    acquired_at_ms: u64,
    expires_at_ms: u64,
}
#[derive(Serialize, Deserialize)]
struct StoredClaim {
    version: u16,
    hash: [u8; 32],
    exact_bytes: u64,
    record_revision: u64,
    token: PhysicalBlobGcClaimToken,
    claimed_at_ms: u64,
    expected_tags: Vec<StoredTag>,
}
#[derive(Serialize, Deserialize)]
struct StoredTag {
    kind: u8,
    content_id: Option<ContentId>,
    branding_id: Option<RoomBrandingId>,
    attachment_id: Option<RoomAttachmentId>,
}

fn encode<T: Serialize>(
    value: &T,
    context: &str,
    max: usize,
) -> Result<Vec<u8>, PhysicalBlobStoreError> {
    let mut body =
        postcard::to_allocvec(value).map_err(|_| PhysicalBlobStoreError::InvalidRecord)?;
    if body.len().saturating_add(CHECKSUM_BYTES) > max {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    body.extend_from_slice(&blake3::derive_key(context, &body));
    Ok(body)
}
fn decode<T: for<'a> Deserialize<'a> + Serialize>(
    bytes: &[u8],
    context: &str,
    max: usize,
) -> Result<T, PhysicalBlobStoreError> {
    if bytes.len() <= CHECKSUM_BYTES || bytes.len() > max {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let (body, checksum) = bytes.split_at(bytes.len() - CHECKSUM_BYTES);
    if blake3::derive_key(context, body).as_slice() != checksum {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let value = postcard::from_bytes(body).map_err(|_| PhysicalBlobStoreError::InvalidRecord)?;
    if postcard::to_allocvec(&value).map_err(|_| PhysicalBlobStoreError::InvalidRecord)? != body {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(value)
}

pub(super) fn record_key(key: PhysicalBlobKey) -> [u8; 32] {
    *key.as_bytes()
}
pub(super) fn decode_record_key(bytes: &[u8]) -> Result<PhysicalBlobKey, PhysicalBlobStoreError> {
    let raw: [u8; 32] = bytes
        .try_into()
        .map_err(|_| PhysicalBlobStoreError::InvalidRecord)?;
    if raw == [0; 32] {
        Err(PhysicalBlobStoreError::InvalidBinding)
    } else {
        Ok(PhysicalBlobKey::from_bytes(raw))
    }
}
pub(super) fn owner_key(
    key: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<Vec<u8>, PhysicalBlobStoreError> {
    let mut out = Vec::with_capacity(65);
    out.extend_from_slice(key.as_bytes());
    let (kind, content_id) = owner_kind_code(&owner.kind);
    out.push(kind);
    out.extend_from_slice(content_id.as_bytes());
    Ok(out)
}
fn owner_kind_code(kind: &PhysicalBlobOwnerKind) -> (u8, ContentId) {
    match kind {
        PhysicalBlobOwnerKind::Content(content_id) => (1, *content_id),
        PhysicalBlobOwnerKind::ScopedAttachment(content_id) => (2, *content_id),
    }
}
pub(super) fn owner_locator(owner: &PhysicalBlobOwner) -> Result<Vec<u8>, PhysicalBlobStoreError> {
    let mut key = owner_key(PhysicalBlobKey::from_bytes([1; 32]), owner)?;
    Ok(key.split_off(32))
}
pub(super) fn decode_owner_key(
    bytes: &[u8],
) -> Result<(PhysicalBlobKey, Vec<u8>), PhysicalBlobStoreError> {
    if bytes.len() < 33 {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let key = decode_record_key(&bytes[..32])?;
    let locator = bytes[32..].to_vec();
    match (locator.first().copied(), locator.len()) {
        (Some(1 | 2), 33) => Ok((key, locator)),
        _ => Err(PhysicalBlobStoreError::InvalidRecord),
    }
}
pub(super) fn lease_key(token: PhysicalBlobLeaseToken) -> [u8; 16] {
    *token.as_bytes()
}
pub(super) fn decode_lease_key(
    bytes: &[u8],
) -> Result<PhysicalBlobLeaseToken, PhysicalBlobStoreError> {
    let raw: [u8; 16] = bytes
        .try_into()
        .map_err(|_| PhysicalBlobStoreError::InvalidRecord)?;
    if raw == [0; 16] {
        Err(PhysicalBlobStoreError::InvalidToken)
    } else {
        Ok(PhysicalBlobLeaseToken::from_bytes(raw))
    }
}
pub(super) fn claim_key(key: PhysicalBlobKey) -> [u8; 32] {
    *key.as_bytes()
}

pub(super) fn encode_record(value: &PhysicalBlobRecord) -> Result<Vec<u8>, PhysicalBlobStoreError> {
    encode(
        &StoredRecord {
            version: VERSION,
            hash: *value.key.as_bytes(),
            exact_bytes: value.exact_bytes,
            serve_class: match value.serve_class {
                None => 0,
                Some(PhysicalBlobServeClass::Generic) => 1,
                Some(PhysicalBlobServeClass::Space) => 2,
            },
            revision: value.revision,
            retain_until_ms: value.retain_until_ms,
            eligible_after_ms: value.eligible_after_ms,
            last_used_at_ms: value.last_used_at_ms,
        },
        "hub.physical-blob-record.v2",
        MAX_RECORD_BYTES,
    )
}
pub(super) fn decode_record(
    key: PhysicalBlobKey,
    bytes: &[u8],
) -> Result<PhysicalBlobRecord, PhysicalBlobStoreError> {
    let value: StoredRecord = decode(bytes, "hub.physical-blob-record.v2", MAX_RECORD_BYTES)?;
    if value.version != VERSION || value.hash != *key.as_bytes() {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    };
    Ok(PhysicalBlobRecord {
        key,
        exact_bytes: value.exact_bytes,
        serve_class: match value.serve_class {
            0 => None,
            1 => Some(PhysicalBlobServeClass::Generic),
            2 => Some(PhysicalBlobServeClass::Space),
            _ => return Err(PhysicalBlobStoreError::InvalidRecord),
        },
        revision: value.revision,
        retain_until_ms: value.retain_until_ms,
        eligible_after_ms: value.eligible_after_ms,
        last_used_at_ms: value.last_used_at_ms,
    })
}
pub(super) fn encode_owner(
    key: PhysicalBlobKey,
    value: &PhysicalBlobOwner,
) -> Result<Vec<u8>, PhysicalBlobStoreError> {
    let (kind, content_id) = owner_kind_code(&value.kind);
    encode(
        &StoredOwner {
            version: OWNER_VERSION,
            hash: *key.as_bytes(),
            kind,
            content_id,
        },
        "hub.physical-blob-owner.v4",
        MAX_OWNER_BYTES,
    )
}
pub(super) fn decode_owner(
    key: PhysicalBlobKey,
    bytes: &[u8],
) -> Result<PhysicalBlobOwner, PhysicalBlobStoreError> {
    let value: StoredOwner = decode(bytes, "hub.physical-blob-owner.v4", MAX_OWNER_BYTES)?;
    if value.version != OWNER_VERSION || value.hash != *key.as_bytes() {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let kind = match value.kind {
        1 => PhysicalBlobOwnerKind::Content(value.content_id),
        2 => PhysicalBlobOwnerKind::ScopedAttachment(value.content_id),
        _ => return Err(PhysicalBlobStoreError::InvalidRecord),
    };
    Ok(PhysicalBlobOwner { kind })
}
pub(super) fn encode_lease(value: &PhysicalBlobLease) -> Result<Vec<u8>, PhysicalBlobStoreError> {
    encode(
        &StoredLease {
            version: LEASE_VERSION,
            token: value.token,
            hash: *value.key.as_bytes(),
            exact_bytes: value.exact_bytes,
            scope_kind: match value.scope {
                PhysicalBlobLeaseScope::Content(_) => 1,
                PhysicalBlobLeaseScope::ScopedAttachment(_) => 2,
            },
            content_id: match value.scope {
                PhysicalBlobLeaseScope::Content(content_id)
                | PhysicalBlobLeaseScope::ScopedAttachment(content_id) => content_id,
            },
            kind: match value.kind {
                PhysicalBlobLeaseKind::Import => 1,
                PhysicalBlobLeaseKind::Download => 2,
                PhysicalBlobLeaseKind::Serve => 3,
            },
            acquired_at_ms: value.acquired_at_ms,
            expires_at_ms: value.expires_at_ms,
        },
        "hub.physical-blob-lease.v4",
        MAX_LEASE_BYTES,
    )
}
pub(super) fn decode_lease(
    token: PhysicalBlobLeaseToken,
    bytes: &[u8],
) -> Result<PhysicalBlobLease, PhysicalBlobStoreError> {
    let value: StoredLease = decode(bytes, "hub.physical-blob-lease.v4", MAX_LEASE_BYTES)?;
    if value.content_id.as_bytes() == &[0; 32] {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let scope = match value.scope_kind {
        1 => PhysicalBlobLeaseScope::Content(value.content_id),
        2 => PhysicalBlobLeaseScope::ScopedAttachment(value.content_id),
        _ => return Err(PhysicalBlobStoreError::InvalidRecord),
    };
    let kind = match value.kind {
        1 => PhysicalBlobLeaseKind::Import,
        2 => PhysicalBlobLeaseKind::Download,
        3 => PhysicalBlobLeaseKind::Serve,
        _ => return Err(PhysicalBlobStoreError::InvalidRecord),
    };
    if value.version != LEASE_VERSION || value.token != token {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    };
    Ok(PhysicalBlobLease {
        token,
        key: PhysicalBlobKey::from_bytes(value.hash),
        exact_bytes: value.exact_bytes,
        scope,
        kind,
        acquired_at_ms: value.acquired_at_ms,
        expires_at_ms: value.expires_at_ms,
    })
}
pub(super) fn encode_claim(value: &PhysicalBlobGcClaim) -> Result<Vec<u8>, PhysicalBlobStoreError> {
    validate_expected_tags(&value.expected_tags)?;
    encode(
        &StoredClaim {
            version: CLAIM_VERSION,
            hash: *value.key.as_bytes(),
            exact_bytes: value.exact_bytes,
            record_revision: value.record_revision,
            token: value.token,
            claimed_at_ms: value.claimed_at_ms,
            expected_tags: value
                .expected_tags
                .iter()
                .map(|tag| match tag {
                    PhysicalBlobTag::Content(content_id) => StoredTag {
                        kind: 1,
                        content_id: Some(*content_id),
                        branding_id: None,
                        attachment_id: None,
                    },
                    PhysicalBlobTag::Branding(branding_id) => StoredTag {
                        kind: 2,
                        content_id: None,
                        branding_id: Some(*branding_id),
                        attachment_id: None,
                    },
                    PhysicalBlobTag::SpaceAttachment(attachment_id) => StoredTag {
                        kind: 3,
                        content_id: None,
                        branding_id: None,
                        attachment_id: Some(*attachment_id),
                    },
                    PhysicalBlobTag::ScopedAttachment(content_id) => StoredTag {
                        kind: 4,
                        content_id: Some(*content_id),
                        branding_id: None,
                        attachment_id: None,
                    },
                })
                .collect(),
        },
        "hub.physical-blob-gc-claim.v4",
        MAX_CLAIM_BYTES,
    )
}
pub(super) fn decode_claim(
    key: PhysicalBlobKey,
    bytes: &[u8],
) -> Result<PhysicalBlobGcClaim, PhysicalBlobStoreError> {
    let value: StoredClaim = decode(bytes, "hub.physical-blob-gc-claim.v4", MAX_CLAIM_BYTES)?;
    if value.version != CLAIM_VERSION || value.hash != *key.as_bytes() {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    };
    let expected_tags = value
        .expected_tags
        .into_iter()
        .map(
            |tag| match (tag.kind, tag.content_id, tag.branding_id, tag.attachment_id) {
                (1, Some(content_id), None, None) => Ok(PhysicalBlobTag::Content(content_id)),
                (2, None, Some(branding_id), None) => Ok(PhysicalBlobTag::Branding(branding_id)),
                (3, None, None, Some(attachment_id)) => {
                    Ok(PhysicalBlobTag::SpaceAttachment(attachment_id))
                }
                (4, Some(content_id), None, None) => {
                    Ok(PhysicalBlobTag::ScopedAttachment(content_id))
                }
                _ => Err(PhysicalBlobStoreError::InvalidRecord),
            },
        )
        .collect::<Result<Vec<_>, _>>()?;
    validate_expected_tags(&expected_tags)?;
    Ok(PhysicalBlobGcClaim {
        key,
        exact_bytes: value.exact_bytes,
        token: value.token,
        record_revision: value.record_revision,
        claimed_at_ms: value.claimed_at_ms,
        expected_tags,
    })
}

pub(super) fn validate_expected_tags(
    tags: &[PhysicalBlobTag],
) -> Result<(), PhysicalBlobStoreError> {
    if tags.len() > MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM
        || tags.windows(2).any(|pair| pair[0] >= pair[1])
        || tags.iter().any(|tag| match tag {
            PhysicalBlobTag::Content(content_id) => content_id.as_bytes() == &[0; 32],
            PhysicalBlobTag::Branding(branding_id) => branding_id.as_bytes() == &[0; 32],
            PhysicalBlobTag::SpaceAttachment(attachment_id) => attachment_id.as_bytes() == &[0; 32],
            PhysicalBlobTag::ScopedAttachment(content_id) => content_id.as_bytes() == &[0; 32],
        })
    {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksummed_values_are_bound_to_their_physical_hash_key() {
        let first = PhysicalBlobKey::from_bytes([1; 32]);
        let second = PhysicalBlobKey::from_bytes([2; 32]);
        let record = PhysicalBlobRecord {
            key: first,
            exact_bytes: 10,
            serve_class: Some(PhysicalBlobServeClass::Generic),
            revision: 1,
            retain_until_ms: 0,
            eligible_after_ms: None,
            last_used_at_ms: 1,
        };
        assert!(matches!(
            decode_record(second, &encode_record(&record).unwrap()),
            Err(PhysicalBlobStoreError::InvalidRecord)
        ));

        let owner = PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::Content(ContentId::from_bytes([3; 32])),
        };
        assert!(matches!(
            decode_owner(second, &encode_owner(first, &owner).unwrap()),
            Err(PhysicalBlobStoreError::InvalidRecord)
        ));

        let claim = PhysicalBlobGcClaim {
            key: first,
            exact_bytes: 10,
            token: PhysicalBlobGcClaimToken::from_bytes([4; 16]),
            record_revision: 1,
            claimed_at_ms: 1,
            expected_tags: Vec::new(),
        };
        assert!(matches!(
            decode_claim(second, &encode_claim(&claim).unwrap()),
            Err(PhysicalBlobStoreError::InvalidRecord)
        ));

        let lease = PhysicalBlobLease {
            token: PhysicalBlobLeaseToken::from_bytes([5; 16]),
            key: first,
            exact_bytes: 10,
            scope: PhysicalBlobLeaseScope::Content(ContentId::from_bytes([7; 32])),
            kind: PhysicalBlobLeaseKind::Serve,
            acquired_at_ms: 1,
            expires_at_ms: 2,
        };
        assert!(matches!(
            decode_lease(
                PhysicalBlobLeaseToken::from_bytes([6; 16]),
                &encode_lease(&lease).unwrap()
            ),
            Err(PhysicalBlobStoreError::InvalidRecord)
        ));
    }

    #[test]
    fn lease_scope_codec_is_exact_and_rejects_unknown_or_zero_ids() {
        let token = PhysicalBlobLeaseToken::from_bytes([5; 16]);
        let key = PhysicalBlobKey::from_bytes([1; 32]);
        for scope in [
            PhysicalBlobLeaseScope::Content(ContentId::from_bytes([2; 32])),
            PhysicalBlobLeaseScope::ScopedAttachment(ContentId::from_bytes([3; 32])),
        ] {
            let lease = PhysicalBlobLease {
                token,
                key,
                exact_bytes: 10,
                scope,
                kind: PhysicalBlobLeaseKind::Serve,
                acquired_at_ms: 1,
                expires_at_ms: 2,
            };
            assert_eq!(
                decode_lease(token, &encode_lease(&lease).unwrap()).unwrap(),
                lease
            );
        }

        for (scope_kind, content_id) in [(3, [2; 32]), (1, [0; 32]), (2, [0; 32])] {
            let stored = StoredLease {
                version: LEASE_VERSION,
                token,
                hash: *key.as_bytes(),
                exact_bytes: 10,
                scope_kind,
                content_id: ContentId::from_bytes(content_id),
                kind: 3,
                acquired_at_ms: 1,
                expires_at_ms: 2,
            };
            let bytes = encode(&stored, "hub.physical-blob-lease.v4", MAX_LEASE_BYTES).unwrap();
            assert!(matches!(
                decode_lease(token, &bytes),
                Err(PhysicalBlobStoreError::InvalidRecord)
            ));
        }
    }

    #[test]
    fn claim_tag_codec_is_bounded_and_rejects_old_or_ambiguous_rows() {
        let key = PhysicalBlobKey::from_bytes([1; 32]);
        let token = PhysicalBlobGcClaimToken::from_bytes([2; 16]);
        let expected_tags = (0..MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM)
            .map(|index| {
                let mut id = [0_u8; 32];
                id[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
                PhysicalBlobTag::Content(ContentId::from_bytes(id))
            })
            .collect();
        let claim = PhysicalBlobGcClaim {
            key,
            exact_bytes: 10,
            token,
            record_revision: 1,
            claimed_at_ms: 1,
            expected_tags,
        };
        let encoded = encode_claim(&claim).unwrap();
        assert!(encoded.len() <= MAX_CLAIM_BYTES);
        assert_eq!(decode_claim(key, &encoded).unwrap(), claim);

        let old = StoredClaim {
            version: VERSION,
            hash: *key.as_bytes(),
            exact_bytes: 10,
            record_revision: 1,
            token,
            claimed_at_ms: 1,
            expected_tags: Vec::new(),
        };
        let old = encode(&old, "hub.physical-blob-gc-claim.v1", MAX_CLAIM_BYTES).unwrap();
        assert!(matches!(
            decode_claim(key, &old),
            Err(PhysicalBlobStoreError::InvalidRecord)
        ));

        let ambiguous = StoredClaim {
            version: CLAIM_VERSION,
            hash: *key.as_bytes(),
            exact_bytes: 10,
            record_revision: 1,
            token,
            claimed_at_ms: 1,
            expected_tags: vec![StoredTag {
                kind: 1,
                content_id: Some(ContentId::from_bytes([3; 32])),
                branding_id: Some(RoomBrandingId::from_bytes([4; 32])),
                attachment_id: None,
            }],
        };
        let ambiguous =
            encode(&ambiguous, "hub.physical-blob-gc-claim.v3", MAX_CLAIM_BYTES).unwrap();
        assert!(matches!(
            decode_claim(key, &ambiguous),
            Err(PhysicalBlobStoreError::InvalidRecord)
        ));
    }
}

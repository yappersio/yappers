//! Exact-byte grant-set commitments; policy defaults never enter synchronization.

use super::{
    grants::StoreGrantState,
    ids::{AllocationId, StoreId},
    transcript::{TranscriptError, transcript},
};
use crate::codec::{CanonicalWireError, encode_canonical_body};

/// A grant-set commitment cannot be computed from invalid or unrepresentable state.
#[derive(Debug, thiserror::Error)]
pub enum GrantDigestError {
    /// A canonical policy or its nested extension boundary is invalid/unknown.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Transcript framing exceeds its explicit representation limits.
    #[error(transparent)]
    Transcript(#[from] TranscriptError),
    /// A policy length cannot fit the specified u32 big-endian prefix.
    #[error("grant commitment length exceeds u32")]
    Length,
}

/// Starts the unchanged grant-set transcript with its exact final field length.
/// Feed exactly framed_bytes bytes of sorted length-prefixed canonical updates
/// before finalizing. Storage checks that length and restarts on generation change.
pub fn grant_digest_hasher(
    store: StoreId,
    allocation: AllocationId,
    framed_bytes: u32,
) -> Result<blake3::Hasher, GrantDigestError> {
    let mut prefix = transcript(
        "hub.mailbox.grant-set.v1",
        &[store.as_bytes(), allocation.as_bytes(), &[]],
    )?;
    let offset = prefix
        .len()
        .checked_sub(4)
        .ok_or(GrantDigestError::Length)?;
    prefix
        .get_mut(offset..)
        .ok_or(GrantDigestError::Length)?
        .copy_from_slice(&framed_bytes.to_be_bytes());
    let mut hasher = blake3::Hasher::new();
    hasher.update(&prefix);
    Ok(hasher)
}

/// Computes the specified digest over sorted complete canonical GrantUpdate bytes.
/// Revoked and opaque decisions and all exact extension bytes remain committed.
pub fn grant_digest(
    state: &StoreGrantState,
    allocation: AllocationId,
) -> Result<[u8; 32], GrantDigestError> {
    encode_canonical_body(state)?;
    let mut ordered = Vec::with_capacity(state.updates.len());
    for bytes in state.updates.as_slice() {
        let (body, _) = bytes.decode_preserving_unknown()?;
        ordered.push(((body.kind, body.id), bytes.as_bytes()));
    }
    ordered.sort_unstable_by_key(|(key, _)| *key);
    let mut fields = Vec::new();
    for (_, bytes) in ordered {
        let length = u32::try_from(bytes.len()).map_err(|_| GrantDigestError::Length)?;
        fields.extend_from_slice(&length.to_be_bytes());
        fields.extend_from_slice(bytes);
    }
    Ok(*blake3::hash(&transcript(
        "hub.mailbox.grant-set.v1",
        &[state.store_id.as_bytes(), allocation.as_bytes(), &fields],
    )?)
    .as_bytes())
}

#[cfg(test)]
mod tests {
    //! Digests converge by canonical policy bytes without weakening a revoked grant.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::CanonicalBytes;
    use crate::mailbox::grants::Grant;
    use crate::mailbox::grants::GrantKind;
    use crate::mailbox::grants::GrantState;
    use crate::mailbox::grants::GrantUpdate;
    use crate::mailbox::ids::GrantId;
    use crate::mailbox::ids::StoreId;
    use crate::{
        bounded::{BoundedBytes, BoundedVec},
        codec::OpaqueExtensions,
    };

    fn update(id: u8, state: u16) -> CanonicalBytes<GrantUpdate, 219> {
        let grant = Grant {
            id: GrantId::from_bytes([id; 16]),
            write_key: [3; 32],
            revision: 5,
            max_items: 9,
            max_bytes: 1024,
            message_wakes_per_hour: 120,
            call_wakes_per_hour: 30,
            state: GrantState::from_code(state).unwrap(),
            ext: postcard::from_bytes(&[3, 2, 1, 42]).unwrap(),
        };
        CanonicalBytes::from_value(&GrantUpdate {
            kind: GrantKind::WRITE,
            id: grant.id,
            payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
            ext: Default::default(),
        })
        .unwrap()
    }
    #[test]
    fn order_converges_but_revocation_and_unknown_bytes_remain_bound() {
        let allocation = AllocationId::from_bytes([5; 32]);
        let mut state = StoreGrantState {
            store_id: StoreId::from_bytes([6; 16]),
            updates: BoundedVec::new(vec![update(2, 1), update(1, 0)]).unwrap(),
            ext: OpaqueExtensions::empty(),
        };
        let original = grant_digest(&state, allocation).unwrap();
        state.updates = BoundedVec::new(vec![update(1, 0), update(2, 1)]).unwrap();
        assert_eq!(original, grant_digest(&state, allocation).unwrap());
        state.updates = BoundedVec::new(vec![update(1, 0), update(2, 0)]).unwrap();
        assert_ne!(original, grant_digest(&state, allocation).unwrap());
        assert_ne!(
            original,
            grant_digest(&state, AllocationId::from_bytes([7; 32])).unwrap()
        );
        let mut changed = update(1, 0).decode().unwrap();
        let mut policy: Grant =
            crate::codec::decode_canonical_body(changed.payload.as_slice()).unwrap();
        policy.ext = postcard::from_bytes(&[3, 2, 1, 43]).unwrap();
        changed.payload = BoundedBytes::new(encode_canonical_body(&policy).unwrap()).unwrap();
        state.updates = BoundedVec::new(vec![
            CanonicalBytes::from_value(&changed).unwrap(),
            update(2, 1),
        ])
        .unwrap();
        assert_ne!(original, grant_digest(&state, allocation).unwrap());
    }
}

//! Immutable encrypted-copy and Inner contracts; no delivery effects (I02, I03).

use super::authority::OfflineAuthority;
use super::ids::*;
use super::mailbox_body;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, CanonicalShapeError},
};

/// Fixed big-endian u32 length before the complete Inner and zero padding.
pub const INNER_LENGTH_PREFIX_BYTES: usize = core::mem::size_of::<u32>();
/// Authentication-tag width of the frozen outer HPKE suite.
pub const OUTER_TAG_BYTES: usize = 16;
/// Frozen mailbox artifact ceiling; the broader house packet frame cap is separate.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ARTIFACT_BYTES: usize = 267662;

crate::wire::open_u16_registry!(
    /// Existing R5 wake reason; future reasons have no wake effects.
    Wake { MESSAGE = 1, CALL = 2, NONE = 3 }
);
impl crate::codec::ValidateField for Wake {}

crate::wire::open_u16_registry!(
    /// Fixed padding-class registry; unknown classes have no implicit size.
    SizeClass { KIB_1 = 0, KIB_4 = 1, KIB_16 = 2, KIB_64 = 3, KIB_256 = 4, KIB_272 = 5 }
);
impl crate::codec::ValidateField for SizeClass {}

crate::wire::open_u16_registry!(
    /// Application artifact kind inside a sealed copy.
    InnerKind { PACKET = 0, RECEIPT = 1, OWN_HISTORY = 2, TICKET_EXCHANGE = 3 }
);
impl crate::codec::ValidateField for InnerKind {}

/// Ciphertext lengths including the HPKE tag, selected by an open size-class code.
pub const SIZE_CLASSES: [usize; 6] = [1024, 4096, 16384, 65536, 262144, 278528];

/// Returns a supported ciphertext bound without treating unknown classes as defaults.
pub fn ciphertext_size(class: SizeClass) -> Result<usize, CanonicalShapeError> {
    SIZE_CLASSES
        .get(usize::from(class.code()))
        .copied()
        .ok_or_else(|| CanonicalShapeError::unknown(class.code()))
}

/// Smallest registered ciphertext class covering the Inner, length and HPKE tag.
/// Checked arithmetic rejects impossible lengths before allocation.
pub fn size_class_for_inner(inner_len: usize) -> Result<SizeClass, CanonicalShapeError> {
    if inner_len > Inner::MAX_BODY_BYTES {
        return Err(CanonicalShapeError::new(
            "Inner exceeds its canonical maximum",
        ));
    }
    let needed = inner_len
        .checked_add(INNER_LENGTH_PREFIX_BYTES)
        .and_then(|n| n.checked_add(OUTER_TAG_BYTES))
        .ok_or(CanonicalShapeError::new("Inner framing length overflows"))?;
    let index = SIZE_CLASSES
        .iter()
        .position(|size| *size >= needed)
        .ok_or(CanonicalShapeError::new("Inner exceeds padding classes"))?;
    let code = u16::try_from(index).map_err(|_| CanonicalShapeError::new("padding class index"))?;
    SizeClass::from_code(code).ok_or(CanonicalShapeError::new("reserved padding class"))
}

mailbox_body! {
    /// Frozen visible copy metadata; all fields, including ext, are authenticated.
    CopyHeader, max=133, ext=64, {
        /// Deterministic identity of this logical artifact revision.
        copy_id: CopyId,
        /// Contact grant or zero for slot-authenticated own-history.
        grant_id: GrantId,
        /// Allocation encryption epoch selected before submission.
        epoch: u32,
        /// Immutable expiration in corrected Unix milliseconds.
        not_after: u64,
        /// Existing R5 wake: message 1, call 2, none 3.
        wake: Wake,
        /// Index in the six fixed ciphertext padding classes.
        size_class: SizeClass,
    }; validate = validate_header
}

fn validate_header(value: &CopyHeader) -> Result<(), CanonicalShapeError> {
    ciphertext_size(value.size_class)?;
    if !value.wake.is_known() {
        return Err(CanonicalShapeError::unknown(value.wake.code()));
    }
    Ok(())
}

mailbox_body! {
    /// One immutable HPKE seal for an allocation epoch.
    Copy, max=278762, ext=64, {
        /// Exact canonical authenticated metadata.
        header: CanonicalBytes<CopyHeader, 133>,
        /// X25519 encapsulated public key.
        enc: [u8; 32],
        /// Padded ciphertext including the 16-byte authentication tag.
        ciphertext: BoundedBytes<278528>,
    }; validate = validate_copy
}

fn validate_copy(value: &Copy) -> Result<(), CanonicalShapeError> {
    let header = value
        .header
        .decode()
        .map_err(super::validation::child_error)?;
    if value.ciphertext.len() != ciphertext_size(header.size_class)? {
        return Err(CanonicalShapeError::new(
            "ciphertext does not fill its size class",
        ));
    }
    Ok(())
}

mailbox_body! {
    /// Complete frozen plaintext, persisted before the first Put of every kind.
    Inner, max=271641, ext=64, {
        /// Packet 0, receipt 1, own-history packet 2, TicketExchange 3.
        kind: InnerKind,
        /// Same immutable deadline as the authenticated copy header.
        not_after: u64,
        /// Root-certified author evidence; required for kinds 0, 1 and 2.
        authority: Option<CanonicalBytes<OfflineAuthority, 3896>>,
        /// Exact sealed packet, receipt or ticket-exchange bytes.
        artifact: BoundedBytes<MAX_ARTIFACT_BYTES>,
    }; validate = validate_inner
}

fn validate_inner(value: &Inner) -> Result<(), CanonicalShapeError> {
    if !value.kind.is_known() {
        return Err(CanonicalShapeError::unknown(value.kind.code()));
    }
    if value.kind != InnerKind::TICKET_EXCHANGE && value.authority.is_none() {
        return Err(CanonicalShapeError::new(
            "inner requires certified author evidence",
        ));
    }
    Ok(())
}

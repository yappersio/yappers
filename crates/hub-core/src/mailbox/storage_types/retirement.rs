//! Owner-only authority retirement; ordinary sends cannot renew snapshot metadata.
//!
//! This pure helper is used only when a publication supersedes the current record.
//! RecordHead and read-grant replies deliberately carry none of these fields.

use super::super::mailbox_body;
use crate::codec::{CanonicalWireError, OpaqueExtensions, validate_nested_body};

const DAY_MS: u64 = 86_400_000;

mailbox_body! {
    /// Private metadata assigned once when an authority snapshot is superseded.
    RetiredAuthorityRecord, max=121, ext=64, {
        /// Publisher-selected snapshot identity, never the current latest record.
        record_id: [u8;32],
        /// Monotonic supersession order used before record ID for cache eviction.
        supersession_sequence: u64,
        /// Whole UTC day at whose start normal retirement is permitted.
        retire_after_day: u32,
        /// Charged encrypted page bytes held by this retired snapshot.
        charged_bytes: u64,
    }
}

/// Private retirement cannot be formed from overflowing or mismatched state.
#[derive(Debug, thiserror::Error)]
pub enum RetirementError {
    /// Time arithmetic or the UTC-day representation exceeded its bound.
    #[error("authority retirement time exceeds its bound")]
    TimeOverflow,
    /// Existing private metadata names a different snapshot.
    #[error("authority retirement snapshot identity differs")]
    IdentityMismatch,
    /// Existing private metadata requires unsupported or malformed canonical data.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}

/// Computes the maximum of the dependent deadline and conservative service floor,
/// adds allowed skew, and rounds upward to a complete UTC day.
pub fn retirement_day(
    superseded_at_ms: u64,
    retention_days: u16,
    dependent_deadline: u64,
) -> Result<u32, RetirementError> {
    let floor = superseded_at_ms
        .checked_add(u64::from(retention_days) * DAY_MS)
        .ok_or(RetirementError::TimeOverflow)?;
    let bound = floor
        .max(dependent_deadline)
        .checked_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
        .ok_or(RetirementError::TimeOverflow)?;
    u32::try_from(bound.div_ceil(DAY_MS)).map_err(|_| RetirementError::TimeOverflow)
}

impl RetiredAuthorityRecord {
    /// Builds private metadata for a supersession, preserving an existing value
    /// byte-for-byte. It is not a per-message extension or a public pin guarantee.
    pub fn retire_once(&self, existing: Option<&Self>) -> Result<Self, RetirementError> {
        validate_nested_body(self)?;
        if let Some(existing) = existing {
            validate_nested_body(existing)?;
            if existing.record_id != self.record_id {
                return Err(RetirementError::IdentityMismatch);
            }
            return Ok(existing.clone());
        }
        Ok(self.clone())
    }

    /// Creates a fresh owner-only record from an already authorized supersession.
    pub fn at_supersession(
        record_id: [u8; 32],
        sequence: u64,
        charged_bytes: u64,
        superseded_at_ms: u64,
        retention_days: u16,
        dependent_deadline: u64,
    ) -> Result<Self, RetirementError> {
        Ok(Self {
            record_id,
            supersession_sequence: sequence,
            retire_after_day: retirement_day(superseded_at_ms, retention_days, dependent_deadline)?,
            charged_bytes,
            ext: OpaqueExtensions::empty(),
        })
    }
}

#[cfg(test)]
mod tests {
    //! A later send cannot rewrite a private retirement; caps evict retired entries only.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::{CanonicalBody, encode_canonical_body};

    #[test]
    fn retirement_is_once_private_and_preserves_future_fields() {
        let mut first =
            RetiredAuthorityRecord::at_supersession([1; 32], 7, 1024, 10 * DAY_MS, 30, 0).unwrap();
        first.ext.unknown.push(2, vec![9; 32]);
        let later =
            RetiredAuthorityRecord::at_supersession([1; 32], 9, 2048, 20 * DAY_MS, 30, 80 * DAY_MS)
                .unwrap();
        assert_eq!(first.retire_after_day, 41);
        assert_eq!(
            encode_canonical_body(&later.retire_once(Some(&first)).unwrap()).unwrap(),
            encode_canonical_body(&first).unwrap()
        );
        assert_eq!(
            RetiredAuthorityRecord::STRUCTURAL_MAX_BYTES,
            RetiredAuthorityRecord::MAX_BODY_BYTES
        );
        // Read responses use RecordHead, whose fixed contract has no retirement field.
        assert_eq!(
            super::super::super::records::RecordHead::MAX_BODY_BYTES,
            296
        );
    }

    #[test]
    fn dependent_deadlines_floor_and_overflow_are_explicit() {
        assert_eq!(retirement_day(10 * DAY_MS, 30, 45 * DAY_MS).unwrap(), 46);
        assert!(retirement_day(u64::MAX, 30, 0).is_err());
        let record = RetiredAuthorityRecord::at_supersession([1; 32], 1, 1, 0, 30, 0).unwrap();
        let other = RetiredAuthorityRecord::at_supersession([2; 32], 1, 1, 0, 30, 0).unwrap();
        assert!(matches!(
            record.retire_once(Some(&other)),
            Err(RetirementError::IdentityMismatch)
        ));
    }
}

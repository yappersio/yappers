//! US-04/F4: the DM call rings a device refuses, shared with its sibling devices.
//!
//! A device that declines a call holds that caller off for a while (`hub_app`'s ring cooldown
//! book). The caller's other rings reach the account's other devices too, and those devices
//! only hear `ANSWERED_ELSEWHERE` from the caller, which they never take as a decline: the
//! caller is not trusted for it. So each device signs its own holds as an account-core record,
//! latest state per device ([`AccountOperationKind::RING_HOLDS`](crate::wire::AccountOperationKind)),
//! and each device folds its active siblings' latest records into its own book. The record
//! names a caller account and a wall-clock end only; a reader ignores an end already past.
//!
//! The extension region ([`RingHoldsExt`]) carries any later optional field.
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, extensions, private},
    ids::AccountId,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most holds one device's record carries: the longest-lasting ones are kept.
///
/// bound: live -- a ring: the oldest row goes when a new one comes.
pub const MAX_RING_HOLDS: usize = 32;
/// The largest record: version, count, and each caller with a ten-byte varint end.
pub const RING_HOLDS_BODY_BYTES: usize =
    1 + 1 + MAX_RING_HOLDS * (32 + 10) + crate::limits::SMALL_EXTENSION_BYTES;
const _: () = assert!(RING_HOLDS_BODY_BYTES <= crate::limits::ACCOUNT_OPERATION_BODY_BYTES);

extensions! { pub struct RingHoldsExt {} }

/// One caller this device refuses to ring until `until_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RingHold {
    pub caller: AccountId,
    /// Unix milliseconds, by the signing device's clock.
    pub until_ms: u64,
}

/// The signed author identifies the refusing device; an empty record withdraws its holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingHolds {
    pub version: WireVersion,
    /// Sorted by caller, each caller once.
    pub holds: BoundedVec<RingHold, MAX_RING_HOLDS>,
    pub ext: RingHoldsExt,
}
impl private::Sealed for RingHolds {}
impl CanonicalBody for RingHolds {
    const BODY_NAME: &'static str = "ring-holds-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RING_HOLDS_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self
            .holds
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].caller < pair[1].caller)
        {
            return Err(CanonicalShapeError::new(
                "ring holds must be sorted by caller and unique",
            ));
        }
        Ok(())
    }
}

impl RingHolds {
    /// A record of `holds` that end after `now_ms`: one hold per caller (the latest end), the
    /// [`MAX_RING_HOLDS`] longest-lasting, sorted by caller.
    #[must_use]
    pub fn active(holds: impl IntoIterator<Item = RingHold>, now_ms: u64) -> Self {
        let mut latest: BTreeMap<AccountId, u64> = BTreeMap::new();
        for hold in holds {
            if hold.until_ms > now_ms {
                let until_ms = latest.entry(hold.caller).or_insert(hold.until_ms);
                *until_ms = (*until_ms).max(hold.until_ms);
            }
        }
        let mut selected: Vec<RingHold> = latest
            .into_iter()
            .map(|(caller, until_ms)| RingHold { caller, until_ms })
            .collect();
        // Keep the 32 longest-lasting holds; equal ends break by caller so every
        // device selects the same set.
        selected.sort_by_key(|hold| (std::cmp::Reverse(hold.until_ms), hold.caller));
        selected.truncate(MAX_RING_HOLDS);
        selected.sort_by_key(|hold| hold.caller);
        Self {
            version: WireVersion::new(),
            holds: BoundedVec::new(selected).unwrap_or_default(),
            ext: RingHoldsExt::default(),
        }
    }

    /// When the hold of `caller` ends, if it still does after `now_ms`.
    #[must_use]
    pub fn hold(&self, caller: AccountId, now_ms: u64) -> Option<u64> {
        self.holds
            .as_slice()
            .iter()
            .find(|hold| hold.caller == caller && hold.until_ms > now_ms)
            .map(|hold| hold.until_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn hold(marker: u8, until_ms: u64) -> RingHold {
        RingHold {
            caller: AccountId::from_bytes([marker; 32]),
            until_ms,
        }
    }

    /// Golden vector: version 1, two holds, each a caller then a varint end, and an empty
    /// extension region.
    #[test]
    fn ring_holds_golden_vector_is_pinned() {
        let record = RingHolds {
            version: WireVersion::new(),
            holds: BoundedVec::new(vec![hold(1, 1_000), hold(2, 5)]).unwrap(),
            ext: RingHoldsExt::default(),
        };
        let mut golden = vec![1, 2];
        golden.extend([1; 32]);
        golden.extend([0xe8, 0x07]);
        golden.extend([2; 32]);
        golden.push(5);
        assert_eq!(encode_canonical_body(&record).unwrap(), golden);
        assert_eq!(decode_canonical_body::<RingHolds>(&golden).unwrap(), record);
    }

    #[test]
    fn unsorted_or_repeated_callers_are_refused() {
        let mut record = RingHolds::active([hold(1, 10), hold(2, 10)], 0);
        record.holds = BoundedVec::new(vec![hold(2, 10), hold(1, 10)]).unwrap();
        assert!(encode_canonical_body(&record).is_err());
        record.holds = BoundedVec::new(vec![hold(1, 10), hold(1, 20)]).unwrap();
        assert!(encode_canonical_body(&record).is_err());
    }

    /// The record keeps the 32 longest-lasting holds that have not ended, and a full one fits.
    #[test]
    fn holds_stay_bounded_at_32_and_drop_the_expired() {
        let holds = (0..40_u8).map(|marker| hold(marker, 1_000 + u64::from(marker)));
        let record = RingHolds::active(holds.chain([hold(200, 999)]), 999);
        assert_eq!(record.holds.len(), MAX_RING_HOLDS);
        assert_eq!(
            record.holds.as_slice()[0].caller,
            AccountId::from_bytes([8; 32])
        );
        assert!(record.hold(AccountId::from_bytes([200; 32]), 999).is_none());
        let full = RingHolds::active((0..32_u8).map(|marker| hold(marker, u64::MAX)), 0);
        let bytes = encode_canonical_body(&full).unwrap();
        assert!(bytes.len() <= RING_HOLDS_BODY_BYTES);
        assert_eq!(bytes.len(), 2 + 32 * (32 + 10));
        assert!(BoundedVec::<RingHold, MAX_RING_HOLDS>::new(vec![hold(1, 1); 33]).is_err());
    }

    /// Two holds for one caller merge to its latest end before the longest-32 selection, so the
    /// result keeps one hold per caller and still encodes.
    #[test]
    fn duplicate_callers_merge_before_the_longest_32_are_kept() {
        let record = RingHolds::active([hold(1, 3_000), hold(2, 2_500), hold(1, 2_000)], 0);
        assert_eq!(record.holds.as_slice(), &[hold(1, 3_000), hold(2, 2_500)]);
        assert_eq!(record.hold(AccountId::from_bytes([1; 32]), 0), Some(3_000));
        encode_canonical_body(&record).unwrap();
    }

    #[test]
    fn an_expired_hold_does_not_hold() {
        let record = RingHolds::active([hold(1, 2_000)], 1_000);
        assert_eq!(
            record.hold(AccountId::from_bytes([1; 32]), 1_500),
            Some(2_000)
        );
        assert_eq!(record.hold(AccountId::from_bytes([1; 32]), 2_000), None);
    }
}

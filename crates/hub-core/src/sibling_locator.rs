//! A4: the account's sealed sibling locator on the mainline DHT.
//!
//! A device restored from the recovery words alone needs one live device of its own account to
//! sync from. Each online device of the account keeps ONE small record under a key only the
//! account root derives (`hub_crypto::sibling_locator`), renewed within a record's two-hour
//! life: the device and endpoint it runs at, the relay it was last reached through, and the
//! account's current mailbox recovery record heads. The restored device dials that sibling and
//! takes the Space directory, contacts and DM history through the ordinary sibling sync; the
//! recovery heads let it refuse an older recovery record a mailbox serves (C4b). The cost is
//! one record per device per refresh, whatever the number of Spaces.
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    ids::{DeviceId, IrohEndpointId},
    limits::SMALL_EXTENSION_BYTES,
    mailbox::ids::StoreId,
    wire::WireVersion,
};

/// The longest relay URL a locator keeps; a longer one is left out and the endpoint id alone
/// names the sibling.
pub const SIBLING_LOCATOR_RELAY_URL_BYTES: usize = 192;
/// The most mailbox stores whose recovery head a locator names: a restore reads at most three.
pub const SIBLING_LOCATOR_RECOVERY_HEADS: usize = 3;
/// The most plaintext bytes one sealed locator record carries.
pub const SIBLING_LOCATOR_BYTES: usize = 600;

/// The newest recovery record of one mailbox store the account's devices know of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiblingLocatorRecoveryHead {
    pub store: StoreId,
    pub record_id: [u8; 32],
    pub revision: u64,
}

impl SiblingLocatorRecoveryHead {
    /// C4b: whether a recovery record of `store` with `record_id` at `revision` is older than
    /// this head: a lower revision, or another record at the same revision. A mailbox serving
    /// it replays the past.
    #[must_use]
    pub fn refuses(&self, store: StoreId, record_id: [u8; 32], revision: u64) -> bool {
        store == self.store
            && (revision < self.revision
                || (revision == self.revision && record_id != self.record_id))
    }
}

/// One live device of the account, as a words-only restore needs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiblingLocator {
    pub version: WireVersion,
    /// When the device wrote it; the newest of the epochs read stands.
    pub issued_at_ms: u64,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub endpoint_id: IrohEndpointId,
    pub relay_url: Option<BoundedString<SIBLING_LOCATOR_RELAY_URL_BYTES>>,
    /// The account's newest known recovery record per mailbox store, in store order.
    pub recovery: BoundedVec<SiblingLocatorRecoveryHead, SIBLING_LOCATOR_RECOVERY_HEADS>,
    pub ext: OpaqueExtensions,
}

impl SiblingLocator {
    /// The recovery head this locator names for `store`.
    #[must_use]
    pub fn recovery_head(&self, store: StoreId) -> Option<SiblingLocatorRecoveryHead> {
        self.recovery
            .as_slice()
            .iter()
            .find(|head| head.store == store)
            .copied()
    }
}

impl private::Sealed for SiblingLocator {}
impl CanonicalBody for SiblingLocator {
    const BODY_NAME: &'static str = "sibling-locator-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SIBLING_LOCATOR_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.device_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.endpoint_id.as_bytes() == &[0; 32]
            || self
                .recovery
                .as_slice()
                .windows(2)
                .any(|pair| matches!(pair, [first, second] if first.store >= second.store))
            || self
                .recovery
                .as_slice()
                .iter()
                .any(|head| head.revision == 0)
        {
            return Err(CanonicalShapeError::new("invalid sibling locator"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn locator() -> SiblingLocator {
        SiblingLocator {
            version: WireVersion::new(),
            issued_at_ms: 1,
            device_id: DeviceId::from_bytes([1; 32]),
            device_generation: 1,
            endpoint_id: IrohEndpointId::from_bytes([2; 32]),
            relay_url: Some(
                BoundedString::new(format!("https://{}.example/", "r".repeat(150))).unwrap(),
            ),
            recovery: BoundedVec::new(
                (0..SIBLING_LOCATOR_RECOVERY_HEADS as u8)
                    .map(|store| SiblingLocatorRecoveryHead {
                        store: StoreId::from_bytes([store; 16]),
                        record_id: [3; 32],
                        revision: 7,
                    })
                    .collect(),
            )
            .unwrap(),
            ext: OpaqueExtensions::default(),
        }
    }

    /// The fullest locator fits one sealed record, and a malformed one is refused.
    #[test]
    fn a_locator_roundtrips_within_one_record() {
        let full = locator();
        let bytes = encode_canonical_body(&full).unwrap();
        assert!(bytes.len() <= SIBLING_LOCATOR_BYTES, "{}", bytes.len());
        assert_eq!(
            decode_canonical_body::<SiblingLocator>(&bytes).unwrap(),
            full
        );
        let mut unordered = locator();
        let mut heads = unordered.recovery.as_slice().to_vec();
        heads.reverse();
        unordered.recovery = BoundedVec::new(heads).unwrap();
        assert!(encode_canonical_body(&unordered).is_err());
        let mut zero = locator();
        zero.device_generation = 0;
        assert!(encode_canonical_body(&zero).is_err());
    }

    /// C4b: a record below the head, or another record at its revision, is refused; the head
    /// itself and anything newer stand, and another store's records are not judged.
    #[test]
    fn a_recovery_head_refuses_only_older_records_of_its_store() {
        let head = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            record_id: [5; 32],
            revision: 4,
        };
        let store = head.store;
        assert!(head.refuses(store, [9; 32], 3));
        assert!(head.refuses(store, [9; 32], 4));
        assert!(!head.refuses(store, [5; 32], 4));
        assert!(!head.refuses(store, [9; 32], 5));
        assert!(!head.refuses(StoreId::from_bytes([2; 16]), [9; 32], 1));
    }
}

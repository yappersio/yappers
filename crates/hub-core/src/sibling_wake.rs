//! Account-private device notification interests and Space read positions.
//! These are account-core records, never Space operations. The read positions also travel as
//! the own-account DM history row [`crate::dm_history::DmHistoryEntryKind::SPACE_READS`], so a
//! sibling that is rarely online with its author still gets them from the account's mailbox.
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, extensions, private},
    ids::{RoomChannelId, RoomId, RoomOperationId},
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

/// bound: live -- a live set; removing an item frees its place.
pub const MAX_WAKE_CHANNELS: usize = 512;
/// As many muted Spaces as the notification settings keep (`MAX_MUTED_SPACES`).
///
/// bound: live -- follows the live Spaces and member devices; freed on leave.
pub const MAX_WAKE_MUTED_SPACES: usize = 256;
/// Per signed update, not a retention limit. Checkpoints retain every channel's latest position.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_WAKE_READS: usize = 128;
// A full wake state (see `ACCOUNT_OPERATION_BODY_BYTES`) fits an account operation body.
const _: () = assert!(
    2 + (2 + MAX_WAKE_CHANNELS * 65)
        + (2 + MAX_WAKE_MUTED_SPACES * 32)
        + crate::limits::SMALL_EXTENSION_BYTES
        <= crate::limits::ACCOUNT_OPERATION_BODY_BYTES
);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WakeChannel {
    pub room: RoomId,
    pub channel: RoomChannelId,
    /// False suppresses all wakes; absent channels admit mentions and replies only.
    pub all: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WakeRead {
    pub room: RoomId,
    pub channel: RoomChannelId,
    pub created_at_ms: u64,
    pub operation: RoomOperationId,
}
extensions! { pub struct SiblingWakeStateExt {} }
extensions! { pub struct SiblingWakeReadsExt {} }

/// The signed author identifies the declaring device; no caller-supplied device selector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiblingWakeState {
    pub version: WireVersion,
    pub enabled: bool,
    pub channels: BoundedVec<WakeChannel, MAX_WAKE_CHANNELS>,
    pub muted_spaces: BoundedVec<RoomId, MAX_WAKE_MUTED_SPACES>,
    pub ext: SiblingWakeStateExt,
}
impl private::Sealed for SiblingWakeState {}
impl CanonicalBody for SiblingWakeState {
    const BODY_NAME: &'static str = "sibling-wake-state-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = crate::limits::ACCOUNT_OPERATION_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let channel_keys: Vec<_> = self
            .channels
            .as_slice()
            .iter()
            .map(|c| (c.room, c.channel))
            .collect();
        if !channel_keys.windows(2).all(|w| w[0] < w[1])
            || !self.muted_spaces.as_slice().windows(2).all(|w| w[0] < w[1])
        {
            return Err(CanonicalShapeError::new(
                "wake selectors must be sorted and unique",
            ));
        }
        Ok(())
    }
}

/// Sparse read updates: latest positions survive interest changes and checkpoint rotation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiblingWakeReads {
    pub version: WireVersion,
    pub reads: BoundedVec<WakeRead, MAX_WAKE_READS>,
    pub ext: SiblingWakeReadsExt,
}
impl private::Sealed for SiblingWakeReads {}
impl CanonicalBody for SiblingWakeReads {
    const BODY_NAME: &'static str = "sibling-wake-reads-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 14_336;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.reads.is_empty()
            || !self
                .reads
                .as_slice()
                .windows(2)
                .all(|w| (w[0].room, w[0].channel) < (w[1].room, w[1].channel))
        {
            return Err(CanonicalShapeError::new(
                "read updates must be nonempty, sorted and unique",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sibling_wake_read_updates_fit_and_cannot_be_empty_or_duplicated() {
        let mut update = SiblingWakeReads {
            version: WireVersion::new(),
            reads: BoundedVec::new(
                (1..=128)
                    .map(|n| WakeRead {
                        room: RoomId::from_bytes([1; 32]),
                        channel: RoomChannelId::from_bytes([n; 32]),
                        created_at_ms: u64::MAX,
                        operation: RoomOperationId::from_bytes([2; 32]),
                    })
                    .collect(),
            )
            .unwrap(),
            ext: Default::default(),
        };
        let bytes = crate::codec::encode_canonical_body(&update).unwrap();
        assert_eq!(
            crate::codec::decode_canonical_body::<SiblingWakeReads>(&bytes).unwrap(),
            update
        );
        update.reads = BoundedVec::new(vec![update.reads.as_slice()[0].clone(); 2]).unwrap();
        assert!(crate::codec::encode_canonical_body(&update).is_err());
        update.reads = BoundedVec::new(vec![]).unwrap();
        assert!(crate::codec::encode_canonical_body(&update).is_err());
    }
    #[test]
    fn sibling_wake_maximum_state_fits_the_existing_signed_body_and_rejects_duplicate_selectors() {
        fn bytes(n: u32) -> [u8; 32] {
            let mut b = [1; 32];
            b[..4].copy_from_slice(&n.to_be_bytes());
            b
        }
        let mut state = SiblingWakeState {
            version: WireVersion::new(),
            enabled: true,
            channels: BoundedVec::new(
                (0..512)
                    .map(|n| WakeChannel {
                        room: RoomId::from_bytes(bytes(n)),
                        channel: RoomChannelId::from_bytes([2; 32]),
                        all: true,
                    })
                    .collect(),
            )
            .unwrap(),
            muted_spaces: BoundedVec::new(
                (0..MAX_WAKE_MUTED_SPACES as u32)
                    .map(|n| RoomId::from_bytes(bytes(n)))
                    .collect(),
            )
            .unwrap(),
            ext: Default::default(),
        };
        let encoded = crate::codec::encode_canonical_body(&state).unwrap();
        assert!(encoded.len() < crate::limits::ACCOUNT_OPERATION_BODY_BYTES);
        assert_eq!(
            crate::codec::decode_canonical_body::<SiblingWakeState>(&encoded).unwrap(),
            state
        );
        state.channels = BoundedVec::new(vec![state.channels.as_slice()[0].clone(); 2]).unwrap();
        assert!(crate::codec::encode_canonical_body(&state).is_err());
    }
}

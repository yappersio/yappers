//! Mini app realtime (webxdc `joinRealtimeChannel`, note 33 section 3).
//!
//! Nothing realtime is stored, parked, mailboxed or replayed: a frame exists
//! only on a live link. In a DM a frame is one [`DmAppRealtimeFrame`] on an
//! already-live friend-packet connection, as a typing notice is: a TLS-exporter
//! MAC binds it to that connection, so only the device at the other end of the
//! connection can have sent it, and the receiver checks the device's current
//! authority, the contact and that the instance is a DM instance with exactly
//! that peer. A peer with no live connection gets nothing.
//!
//! Every frame is at most [`WEBXDC_REALTIME_MAX_BYTES`]. Each sender gets a
//! byte bucket of [`WEBXDC_REALTIME_RATE_BYTES_PER_SECOND`] with a
//! [`WEBXDC_REALTIME_BURST_BYTES`] burst ([`RealtimeBucket`]); the sender's
//! host, every forwarder and every receiver judge it and drop, never queue.
//! A frame costs at least [`WEBXDC_REALTIME_FRAME_FLOOR_BYTES`], an empty one
//! too: every frame is work for each receiver and forwarder.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, WireBody, private,
    },
    ids::{AccountId, DeviceId},
    message::MessageType,
    webxdc::WebxdcInstanceId,
    wire::WireVersion,
};

/// The largest payload one realtime frame carries (the webxdc limit).
///
/// bound: object -- the size of one item; nothing accumulates.
pub const WEBXDC_REALTIME_MAX_BYTES: usize = 128_000;

/// One sender's sustained realtime rate, in payload bytes per second.
pub const WEBXDC_REALTIME_RATE_BYTES_PER_SECOND: u64 = 32 * 1024;

/// One sender's realtime burst, in payload bytes.
pub const WEBXDC_REALTIME_BURST_BYTES: u64 = 128 * 1024;

/// The least one frame costs its sender's bucket, whatever its payload.
pub const WEBXDC_REALTIME_FRAME_FLOOR_BYTES: u64 = 64;

/// A sender over budget this many times within
/// [`WEBXDC_REALTIME_STRIKE_WINDOW_MS`] is dropped from the session.
pub const WEBXDC_REALTIME_STRIKES: usize = 3;

/// The window [`WEBXDC_REALTIME_STRIKES`] counts in.
pub const WEBXDC_REALTIME_STRIKE_WINDOW_MS: u64 = 60_000;

/// The TLS exporter label of a DM realtime frame's connection proof.
pub const DM_APP_REALTIME_EXPORTER_LABEL: &[u8] = b"hub.dm-app-realtime-connection.v1";

/// The extension region cap of a [`DmAppRealtimeUnsigned`], its prefix included.
pub const DM_APP_REALTIME_EXTENSION_BYTES: usize = 128;

/// One encoded [`DmAppRealtimeFrame`]'s bound: the proof (32), `version` (3),
/// two accounts (64), the device (32), the generation (5), the instance (16),
/// the sequence (10), the payload (3 + 128,000) and the extension region.
pub const DM_APP_REALTIME_BODY_BYTES: usize = 32
    + 3
    + 64
    + 32
    + 5
    + 16
    + 10
    + 3
    + WEBXDC_REALTIME_MAX_BYTES
    + DM_APP_REALTIME_EXTENSION_BYTES;

/// The part of a DM realtime frame its connection proof covers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmAppRealtimeUnsigned {
    pub version: WireVersion,
    pub from_account: AccountId,
    pub to_account: AccountId,
    pub from_device: DeviceId,
    pub device_generation: u32,
    /// The DM instance the frame belongs to: a receiver delivers it only to
    /// that instance, and only when the instance is a DM with the sender.
    pub instance: WebxdcInstanceId,
    /// Strictly increasing on one connection, starting at 1.
    pub sequence: u64,
    pub payload: BoundedBytes<WEBXDC_REALTIME_MAX_BYTES>,
    pub ext: OpaqueExtensions,
}

impl private::Sealed for DmAppRealtimeUnsigned {}
impl CanonicalBody for DmAppRealtimeUnsigned {
    const BODY_NAME: &'static str = "dm-app-realtime-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DM_APP_REALTIME_BODY_BYTES - 32;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = DM_APP_REALTIME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.from_account == self.to_account
            || all_zero(self.from_account.as_bytes())
            || all_zero(self.to_account.as_bytes())
            || all_zero(self.from_device.as_bytes())
            || all_zero(&self.instance)
            || self.device_generation == 0
            || self.sequence == 0
        {
            return Err(CanonicalShapeError::new("invalid DM realtime frame scope"));
        }
        Ok(())
    }
}

/// One DM realtime frame: its body and the connection proof over it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmAppRealtimeFrame {
    pub connection_proof: [u8; 32],
    pub unsigned: DmAppRealtimeUnsigned,
}

impl private::Sealed for DmAppRealtimeFrame {}
impl CanonicalBody for DmAppRealtimeFrame {
    const BODY_NAME: &'static str = "dm-app-realtime-frame-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DM_APP_REALTIME_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = DM_APP_REALTIME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.unsigned.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_shape()?;
        if self.connection_proof == [0; 32] {
            return Err(CanonicalShapeError::new(
                "missing DM realtime connection proof",
            ));
        }
        Ok(())
    }
}

impl WireBody for DmAppRealtimeFrame {
    const MESSAGE_TYPE: MessageType = MessageType::DmAppRealtime;
}

/// What a [`RealtimeBucket`] says about one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RealtimeVerdict {
    /// Within budget: deliver or forward it.
    Pass,
    /// Over budget: drop it, never queue it.
    Drop,
    /// Over budget for the [`WEBXDC_REALTIME_STRIKES`]th time within
    /// [`WEBXDC_REALTIME_STRIKE_WINDOW_MS`]: drop it and drop the sender from
    /// the session.
    Expel,
}

/// One sender's realtime byte bucket, judged by its own host, every forwarder
/// and every receiver alike. Time is the caller's monotonic milliseconds.
#[derive(Clone, Debug)]
pub struct RealtimeBucket {
    tokens: u64,
    last_ms: u64,
    /// Fractional refill carried between calls, in byte-milliseconds.
    carry: u64,
    /// The times of the newest overruns, oldest first.
    strikes: [Option<u64>; WEBXDC_REALTIME_STRIKES],
}

impl RealtimeBucket {
    /// A full bucket at `now_ms`.
    #[must_use]
    pub const fn new(now_ms: u64) -> Self {
        Self {
            tokens: WEBXDC_REALTIME_BURST_BYTES,
            last_ms: now_ms,
            carry: 0,
            strikes: [None; WEBXDC_REALTIME_STRIKES],
        }
    }

    /// Judges a frame of `bytes` payload bytes at `now_ms`, charging at least
    /// [`WEBXDC_REALTIME_FRAME_FLOOR_BYTES`]. A frame over
    /// [`WEBXDC_REALTIME_MAX_BYTES`] is always over budget.
    pub fn admit(&mut self, bytes: usize, now_ms: u64) -> RealtimeVerdict {
        self.refill(now_ms);
        let cost = u64::try_from(bytes)
            .unwrap_or(u64::MAX)
            .max(WEBXDC_REALTIME_FRAME_FLOOR_BYTES);
        if bytes <= WEBXDC_REALTIME_MAX_BYTES && cost <= self.tokens {
            self.tokens -= cost;
            return RealtimeVerdict::Pass;
        }
        self.strike(now_ms)
    }

    fn refill(&mut self, now_ms: u64) {
        let elapsed = now_ms.saturating_sub(self.last_ms);
        self.last_ms = self.last_ms.max(now_ms);
        let earned = elapsed
            .saturating_mul(WEBXDC_REALTIME_RATE_BYTES_PER_SECOND)
            .saturating_add(self.carry);
        self.carry = earned % 1_000;
        self.tokens = self
            .tokens
            .saturating_add(earned / 1_000)
            .min(WEBXDC_REALTIME_BURST_BYTES);
        if self.tokens == WEBXDC_REALTIME_BURST_BYTES {
            self.carry = 0;
        }
    }

    /// Records an overrun at `now_ms` beside the newest earlier ones still
    /// inside the window, and says whether it was one too many.
    fn strike(&mut self, now_ms: u64) -> RealtimeVerdict {
        let recent = self
            .strikes
            .iter()
            .flatten()
            .copied()
            .filter(|at| now_ms.saturating_sub(*at) < WEBXDC_REALTIME_STRIKE_WINDOW_MS)
            .collect::<Vec<_>>();
        let earlier = &recent[recent.len().saturating_sub(WEBXDC_REALTIME_STRIKES - 1)..];
        let mut kept = [None; WEBXDC_REALTIME_STRIKES];
        for (slot, at) in kept.iter_mut().zip(earlier) {
            *slot = Some(*at);
        }
        let count = earlier.len();
        kept[count] = Some(now_ms);
        self.strikes = kept;
        if count + 1 >= WEBXDC_REALTIME_STRIKES {
            RealtimeVerdict::Expel
        } else {
            RealtimeVerdict::Drop
        }
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn unsigned(payload: Vec<u8>) -> DmAppRealtimeUnsigned {
        DmAppRealtimeUnsigned {
            version: WireVersion::new(),
            from_account: AccountId::from_bytes([1; 32]),
            to_account: AccountId::from_bytes([2; 32]),
            from_device: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            instance: [4; 16],
            sequence: 1,
            payload: BoundedBytes::new(payload).unwrap(),
            ext: OpaqueExtensions::default(),
        }
    }

    #[test]
    fn the_largest_frame_round_trips_and_one_byte_more_is_refused() {
        let frame = DmAppRealtimeFrame {
            connection_proof: [9; 32],
            unsigned: unsigned(vec![7; WEBXDC_REALTIME_MAX_BYTES]),
        };
        let bytes = encode_canonical_body(&frame).unwrap();
        assert!(bytes.len() <= DM_APP_REALTIME_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<DmAppRealtimeFrame>(&bytes).unwrap(),
            frame
        );
        assert!(
            BoundedBytes::<WEBXDC_REALTIME_MAX_BYTES>::new(vec![0; WEBXDC_REALTIME_MAX_BYTES + 1])
                .is_err()
        );
    }

    #[test]
    fn a_frame_without_scope_or_proof_is_refused() {
        let mut no_instance = unsigned(vec![1]);
        no_instance.instance = [0; 16];
        let mut to_self = unsigned(vec![1]);
        to_self.to_account = to_self.from_account;
        let mut no_sequence = unsigned(vec![1]);
        no_sequence.sequence = 0;
        for body in [no_instance, to_self, no_sequence] {
            let frame = DmAppRealtimeFrame {
                connection_proof: [9; 32],
                unsigned: body,
            };
            assert!(encode_canonical_body(&frame).is_err());
        }
        let no_proof = DmAppRealtimeFrame {
            connection_proof: [0; 32],
            unsigned: unsigned(vec![1]),
        };
        assert!(encode_canonical_body(&no_proof).is_err());
    }

    #[test]
    fn the_message_type_is_0x002e_and_its_body_bound_fits_one_frame() {
        assert_eq!(MessageType::DmAppRealtime.code(), 0x002e);
        // The type's bound holds a DM frame and a Space app frame's signed body.
        let bound = crate::limits::max_body_bytes(MessageType::DmAppRealtime);
        assert!(bound >= DM_APP_REALTIME_BODY_BYTES);
        assert!(bound >= crate::app_realtime::APP_REALTIME_UNSIGNED_BYTES);
    }

    #[test]
    fn the_bucket_passes_the_burst_then_the_rate_and_drops_the_rest() {
        let mut bucket = RealtimeBucket::new(0);
        assert_eq!(bucket.admit(128_000, 0), RealtimeVerdict::Pass);
        // 128 KiB - 128,000 = 3,072 bytes left.
        assert_eq!(bucket.admit(3_072, 0), RealtimeVerdict::Pass);
        assert_eq!(bucket.admit(1, 0), RealtimeVerdict::Drop);
        // One second earns 32 KiB.
        assert_eq!(bucket.admit(32 * 1024, 1_000), RealtimeVerdict::Pass);
        assert_eq!(bucket.admit(1, 1_000), RealtimeVerdict::Drop);
        // Never more than the burst, however long the pause.
        let mut rested = RealtimeBucket::new(0);
        assert_eq!(rested.admit(128_000, 1_000_000), RealtimeVerdict::Pass);
        assert_eq!(rested.admit(4_000, 1_000_000), RealtimeVerdict::Drop);
    }

    #[test]
    fn empty_frames_are_charged_and_a_flood_of_them_is_expelled() {
        let mut bucket = RealtimeBucket::new(0);
        let verdicts: Vec<_> = (0..10_000).map(|_| bucket.admit(0, 0)).collect();
        let passed = verdicts
            .iter()
            .filter(|verdict| **verdict == RealtimeVerdict::Pass)
            .count();
        assert!(passed < 10_000, "an empty frame costs something");
        assert_eq!(verdicts.last(), Some(&RealtimeVerdict::Expel));
    }

    #[test]
    fn an_oversized_frame_is_never_admitted() {
        let mut bucket = RealtimeBucket::new(0);
        assert_eq!(
            bucket.admit(WEBXDC_REALTIME_MAX_BYTES + 1, 0),
            RealtimeVerdict::Drop
        );
    }

    #[test]
    fn three_overruns_in_a_minute_expel_and_older_ones_do_not_count() {
        let mut bucket = RealtimeBucket::new(0);
        assert_eq!(bucket.admit(128_000, 0), RealtimeVerdict::Pass);
        assert_eq!(bucket.admit(64_000, 0), RealtimeVerdict::Drop);
        assert_eq!(bucket.admit(64_000, 10), RealtimeVerdict::Drop);
        assert_eq!(bucket.admit(64_000, 20), RealtimeVerdict::Expel);

        let mut spaced = RealtimeBucket::new(0);
        assert_eq!(spaced.admit(128_000, 0), RealtimeVerdict::Pass);
        assert_eq!(spaced.admit(200_000, 0), RealtimeVerdict::Drop);
        assert_eq!(spaced.admit(200_000, 30_000), RealtimeVerdict::Drop);
        // The first overrun left the window: two in the last minute.
        assert_eq!(spaced.admit(200_000, 60_001), RealtimeVerdict::Drop);
        assert_eq!(spaced.admit(200_000, 60_002), RealtimeVerdict::Expel);
    }
}

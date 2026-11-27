//! ROOM-D01 holders round: devices beyond the sealer that keep whole key
//! bundles and serve any reader's chunk (P-KEY-BUNDLE D1, adapted).
//!
//! **Who holds.** A device holds the bundles of the lines it reads when
//! either:
//! - it mirrors the Space (`super::cached_mirror_runtime`): the existing
//!   opt-in, always-on custody role, the desktop pattern for "keep what the
//!   Space needs";
//! - its account may rotate ([`super::epoch_rotation::may_rotate`]): a
//!   manager. Every device of such an account holds, so the sealer's own
//!   sibling devices hold too.
//!
//! The app has no desktop or metered-connection signal, so a mirror is the
//! opt-in desktop path. A holder keeps the [`HELD_BUNDLES_PER_LINE`] newest
//! bundles of each line (the current epoch and the one before it, for a
//! reader one rotation behind), so superseded bundles leave on the next
//! rotation. The Space's whole custody is bounded by its real member count:
//! two full-Space bundles' worth at about 140 bytes per member device, with
//! the oldest receipt leaving first. A bundle larger than its line's member
//! devices justify is refused, and an archived or deleted line drops its
//! bundles.
//!
//! **How a holder fetches.** Over an ordinary session it asks a peer for
//! the bundle's header, checks it against the epoch's commitment, then asks
//! for the chunks [`ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS`] at a time,
//! the next batch only once the last one arrived. Every chunk is checked
//! against the header before it is kept, and the whole bundle is stored
//! only once it is complete. One whole-bundle fetch runs per session, at
//! most [`MAX_CONCURRENT_HOLDER_FETCHES`] per device, each bounded by its
//! line's byte budget and one total deadline that per-batch receipt never
//! extends. No record names the holders: a reader finds one by asking.
//!
//! **How a reader finds one.** It asks its session peers first. When none
//! serves, it asks for an introduction to a manager holder, chosen by a hash
//! of its own device and the bundle, so readers spread over the holders.
//! Later rounds advance through every holder, the sealer included, and then
//! wrap rather than falling back to the sealer alone.
//!
//! **Pace.** A holder serves only what a session asks, at most
//! [`ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS`] parts per request, onto
//! that session's bounded bulk queue. A refused part is not sent, and the
//! asker retries later.
//!
//! [`HELD_BUNDLES_PER_LINE`]: hub_store::HELD_BUNDLES_PER_LINE
//! [`MAX_CONCURRENT_HOLDER_FETCHES`]: self::MAX_CONCURRENT_HOLDER_FETCHES
//! [`ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS`]: hub_core::limits::ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId},
    key_bundle::{KeyBundle, KeyBundleChunk, KeyBundleHeader},
    limits::{KEY_GRANT_DEVICES_PER_ACCOUNT, ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS},
    room_scoped_control::ChannelKeyBundleCommitment,
};
use hub_room::{GovernanceState, ScopedChannelKeyEpoch};
use hub_store::HeldBundleBudget;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use crate::HubApp;

/// How long a whole-bundle fetch may run in total before it gives up on the
/// peer. Per-batch receipt never extends it.
pub(super) const HOLDER_FETCH_PATIENCE: Duration = Duration::from_secs(20);

/// How many whole-bundle fetches this device runs at once. A session runs at
/// most one; the device-wide cap keeps several malicious peers from pinning a
/// buffer each.
pub(super) const MAX_CONCURRENT_HOLDER_FETCHES: usize = 2;

/// The budget for `line`'s bundles from the Space's real member count: at most
/// five devices per current member, and about 140 bytes per device for two
/// full-Space bundles. A manager cannot grow it by creating channels.
pub(super) fn held_bundle_budget(state: &GovernanceState, line: RoomChannelId) -> HeldBundleBudget {
    let space_devices = state
        .member_count()
        .saturating_mul(KEY_GRANT_DEVICES_PER_ACCOUNT);
    let line_devices = if line == state.space_line() {
        space_devices
    } else {
        state
            .members()
            .filter(|(account, _)| state.channel_lane_basis(line, *account).is_some())
            .count()
            .saturating_mul(KEY_GRANT_DEVICES_PER_ACCOUNT)
    };
    HeldBundleBudget {
        line_devices,
        space_devices,
    }
}

/// The device-wide slots for whole-bundle fetches, held by each fetch's
/// [`HolderFetchSlot`] until it ends or its session closes.
#[derive(Clone, Default)]
pub(super) struct HolderFetchSlots(Arc<AtomicUsize>);

impl HolderFetchSlots {
    pub(super) fn take(&self) -> Option<HolderFetchSlot> {
        let mut held = self.0.load(Ordering::Acquire);
        loop {
            if held >= MAX_CONCURRENT_HOLDER_FETCHES {
                return None;
            }
            match self
                .0
                .compare_exchange_weak(held, held + 1, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Some(HolderFetchSlot(Arc::clone(&self.0))),
                Err(actual) => held = actual,
            }
        }
    }
}

/// One held whole-bundle fetch slot, released when the fetch ends.
pub(super) struct HolderFetchSlot(Arc<AtomicUsize>);

impl Drop for HolderFetchSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Whether this device holds whole bundles in `state`'s Space: it mirrors
/// the Space, or its account may rotate.
pub(super) fn is_holder(app: &HubApp, state: &GovernanceState, local: AccountId) -> bool {
    super::epoch_rotation::may_rotate(state, local)
        || app
            .scoped_room_runtime
            .cached_mirrors()
            .mirrors(state.room_id())
}

/// The account a reader dials for `hash` on its `round`th try: every manager
/// holder of the Space, the sealer included as one candidate, in a
/// deterministic rotation seeded by the reader's device and the bundle so
/// different readers spread over the holders and a reader cycles all of them.
/// `None` when there is nobody to dial.
pub(super) fn holder_to_dial(
    state: &GovernanceState,
    local: AccountId,
    device: DeviceId,
    epoch: &ScopedChannelKeyEpoch,
    hash: [u8; 32],
    round: u8,
) -> Option<AccountId> {
    let sealer = epoch.epoch_id_body.issuer_account_id;
    let mut holders: Vec<AccountId> = state
        .members()
        .map(|(account, _)| account)
        .filter(|account| *account != local && super::epoch_rotation::may_rotate(state, *account))
        .collect();
    if sealer != local {
        holders.push(sealer);
    }
    holders.sort_unstable();
    holders.dedup();
    pick_holder(&holders, device, hash, round)
}

/// One of `holders` in a deterministic rotation: the reader's own start is a
/// hash of its device and the bundle, and each round advances one holder, so
/// successive rounds visit every holder and then wrap. Different readers
/// spread evenly over the first round.
pub(super) fn pick_holder<T: Copy>(
    holders: &[T],
    device: DeviceId,
    hash: [u8; 32],
    round: u8,
) -> Option<T> {
    if holders.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"hub.key-bundle-holder.v1");
    hasher.update(device.as_bytes());
    hasher.update(&hash);
    let digest = hasher.finalize();
    let value = u64::from_le_bytes(digest.as_bytes()[..8].try_into().unwrap_or([0; 8]));
    let start = usize::try_from(value % holders.len() as u64).unwrap_or(0);
    let index = start.wrapping_add(usize::from(round)) % holders.len();
    holders.get(index).copied()
}

/// One whole-bundle fetch a holder runs over one session.
pub(super) struct HolderFetch {
    pub epoch: ScopedChannelKeyEpoch,
    pub commitment: ChannelKeyBundleCommitment,
    pub header: Option<(KeyBundleHeader, Vec<u8>)>,
    pub chunks: Vec<Option<Vec<u8>>>,
    /// How many chunk slots are filled, so completion is checked in O(1).
    pub received: usize,
    /// Chunk indices asked for and not yet received.
    pub asked: Vec<usize>,
    /// This fetch's total deadline. A batch receipt never moves it.
    pub deadline: tokio::time::Instant,
    /// When the next batch ask or retry is due.
    pub due: tokio::time::Instant,
    /// The largest bundle this fetch may buffer, from its line's members.
    pub max_bytes: u64,
    /// The device-wide fetch slot this fetch holds.
    pub _slot: HolderFetchSlot,
}

impl HolderFetch {
    pub(super) fn hash(&self) -> [u8; 32] {
        self.commitment.hash
    }

    /// Takes a verified header: the chunk slots it names. A header whose
    /// total exceeds this fetch's byte budget is refused.
    pub(super) fn accept_header(&mut self, header: KeyBundleHeader, bytes: Vec<u8>) -> bool {
        if u64::from(self.commitment.bytes) > self.max_bytes {
            return false;
        }
        self.chunks = vec![None; header.chunks.len()];
        self.received = 0;
        self.header = Some((header, bytes));
        true
    }

    /// Keeps chunk `index` when it matches the header. Returns whether it
    /// was kept.
    pub(super) fn accept_chunk(&mut self, index: usize, bytes: &[u8]) -> bool {
        let Some((header, _)) = &self.header else {
            return false;
        };
        let Ok(chunk) = hub_core::codec::decode_canonical_body::<KeyBundleChunk>(bytes) else {
            return false;
        };
        if !chunk.matches(header, index, bytes)
            || self.chunks.get(index).is_none_or(Option::is_some)
        {
            return false;
        }
        self.chunks[index] = Some(bytes.to_vec());
        self.received += 1;
        self.asked.retain(|asked| *asked != index);
        true
    }

    /// The next batch of missing chunks to ask for once the last batch
    /// arrived, as part indices (`chunk + 1`); empty while a batch is out or
    /// once every chunk is in.
    pub(super) fn next_batch(&mut self) -> Vec<u16> {
        if !self.asked.is_empty() || self.received == self.chunks.len() {
            return Vec::new();
        }
        self.asked = self
            .chunks
            .iter()
            .enumerate()
            .filter(|(_, chunk)| chunk.is_none())
            .map(|(index, _)| index)
            .take(ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS)
            .collect();
        self.asked
            .iter()
            .filter_map(|index| u16::try_from(index + 1).ok())
            .collect()
    }

    /// The whole bundle once every chunk is in, built once by taking the
    /// stored parts rather than cloning them.
    pub(super) fn complete(&mut self) -> Option<KeyBundle> {
        if self.received != self.chunks.len() {
            return None;
        }
        let (header, header_bytes) = self.header.take()?;
        let chunks = std::mem::take(&mut self.chunks)
            .into_iter()
            .map(|chunk| chunk.expect("received counts every filled slot"))
            .collect();
        Some(KeyBundle {
            header,
            header_bytes,
            chunks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Readers spread over the holders: with 20 holders and 5,000 readers,
    /// no holder is picked by more than twice its fair share, and every
    /// holder is picked.
    #[test]
    fn readers_spread_over_holders() {
        let holders: Vec<u32> = (0..20).collect();
        let hash = [3; 32];
        let mut load = [0_usize; 20];
        for reader in 0..5_000_u32 {
            let mut device = [0_u8; 32];
            device[..4].copy_from_slice(&reader.to_be_bytes());
            let pick = pick_holder(&holders, DeviceId::from_bytes(device), hash, 0).unwrap();
            load[pick as usize] += 1;
        }
        let fair = 5_000 / 20;
        assert!(load.iter().all(|served| *served > 0), "{load:?}");
        assert!(
            load.iter().all(|served| *served < 2 * fair),
            "no holder serves more than twice its share: {load:?}"
        );
    }

    #[test]
    fn rounds_visit_every_holder_and_then_wrap() {
        let holders: Vec<u8> = (0..5).collect();
        let device = DeviceId::from_bytes([7; 32]);
        let hash = [9; 32];
        let first: Vec<u8> = (0..5)
            .map(|round| pick_holder(&holders, device, hash, round).unwrap())
            .collect();
        let mut seen = first.clone();
        seen.sort_unstable();
        assert_eq!(seen, holders, "five rounds visit all five holders");
        for round in 5..10 {
            assert_eq!(
                pick_holder(&holders, device, hash, round),
                Some(first[usize::from(round) - 5]),
                "round six repeats round one"
            );
        }
    }

    #[test]
    fn concurrent_fetch_slots_stop_at_two_and_release() {
        let slots = HolderFetchSlots::default();
        let first = slots.take().expect("first");
        let second = slots.take().expect("second");
        assert!(slots.take().is_none(), "no third whole-bundle fetch");
        drop(first);
        let third = slots.take().expect("a released slot is taken again");
        drop(second);
        drop(third);
        assert!(slots.take().is_some());
    }

    fn test_epoch() -> ScopedChannelKeyEpoch {
        use hub_core::{
            channel_key_epoch::ChannelKeyEpochIdBody,
            ids::{ChannelKeyEpochId, RoomOperationId},
            wire::WireVersion,
        };
        ScopedChannelKeyEpoch {
            epoch_id: ChannelKeyEpochId::from_bytes([1; 32]),
            audience: None,
            audience_root: None,
            epoch_id_body: ChannelKeyEpochIdBody {
                version: WireVersion::new(),
                room_id: hub_core::ids::RoomId::from_bytes([2; 32]),
                channel_id: RoomChannelId::from_bytes([3; 32]),
                epoch: 1,
                issuer_account_id: AccountId::from_bytes([4; 32]),
                issuer_device_id: DeviceId::from_bytes([5; 32]),
                issuer_device_generation: 1,
                nonce: [6; 32],
                previous_epoch_id: None,
                key_commitment: [7; 32],
            },
            epoch: 1,
            key_commitment: [8; 32],
            key_bundle: None,
            operation_id: RoomOperationId::from_bytes([9; 32]),
        }
    }

    fn test_bundle() -> KeyBundle {
        use hub_core::{
            channel_epoch_key_grant::CompactKeyGrantDevice,
            ids::{ManifestId, RoomOperationId},
            key_bundle::{KeyBundleEntry, KeyBundleIdentity},
            wire::{ContentKeyCiphertext, HpkeEncapsulation},
        };
        let entries = (1..=129_u16)
            .map(|byte| KeyBundleEntry {
                target_account_id: AccountId::from_bytes([(byte % 251) as u8 + 1; 32]),
                recipient_membership_operation_id: RoomOperationId::from_bytes([20; 32]),
                target_manifest_id: ManifestId::from_bytes([21; 32]),
                device: CompactKeyGrantDevice {
                    device_id: DeviceId::from_bytes([(byte % 251) as u8 + 1; 32]),
                    device_generation: 1,
                    hpke_enc: HpkeEncapsulation::from_bytes([44; 32]),
                    wrapped_key: ContentKeyCiphertext::from_bytes([45; 48]),
                    wrapped_history_key: None,
                },
            })
            .collect();
        KeyBundle::assemble(
            KeyBundleIdentity {
                room_id: hub_core::ids::RoomId::from_bytes([2; 32]),
                line_id: RoomChannelId::from_bytes([3; 32]),
                epoch_id: hub_core::ids::ChannelKeyEpochId::from_bytes([1; 32]),
                sealer: hub_core::channel_epoch_key_grant::KeyGrantor {
                    account_id: AccountId::from_bytes([4; 32]),
                    device_id: DeviceId::from_bytes([5; 32]),
                    device_generation: 1,
                    manifest_id: ManifestId::from_bytes([22; 32]),
                },
            },
            entries,
        )
        .unwrap()
    }

    #[test]
    fn complete_waits_for_every_chunk_and_assembles_only_once() {
        let bundle = test_bundle();
        let commitment = bundle.commitment().unwrap();
        let mut fetch = HolderFetch {
            epoch: test_epoch(),
            commitment,
            header: None,
            chunks: Vec::new(),
            received: 0,
            asked: Vec::new(),
            deadline: tokio::time::Instant::now(),
            due: tokio::time::Instant::now(),
            max_bytes: u64::MAX,
            _slot: HolderFetchSlots::default().take().unwrap(),
        };
        assert!(fetch.complete().is_none(), "no header yet");
        assert!(
            fetch.accept_header(bundle.header.clone(), bundle.header_bytes.clone()),
            "the header fits"
        );
        assert!(fetch.complete().is_none(), "no chunks yet");
        for (index, chunk) in bundle.chunks.iter().enumerate() {
            assert!(fetch.accept_chunk(index, chunk));
            if index + 1 < bundle.chunks.len() {
                assert!(
                    fetch.complete().is_none(),
                    "incomplete after {} chunks",
                    index + 1
                );
            }
        }
        let assembled = fetch.complete().expect("every chunk is in");
        assert_eq!(assembled.chunks, bundle.chunks);
        assert!(
            fetch.complete().is_none(),
            "the parts are taken once, never cloned per part"
        );
    }

    #[test]
    fn a_fetch_refuses_a_header_over_its_byte_budget() {
        let bundle = test_bundle();
        let commitment = bundle.commitment().unwrap();
        let mut fetch = HolderFetch {
            epoch: test_epoch(),
            commitment,
            header: None,
            chunks: Vec::new(),
            received: 0,
            asked: Vec::new(),
            deadline: tokio::time::Instant::now(),
            due: tokio::time::Instant::now(),
            max_bytes: 1,
            _slot: HolderFetchSlots::default().take().unwrap(),
        };
        assert!(
            !fetch.accept_header(bundle.header.clone(), bundle.header_bytes.clone()),
            "a bundle over the line's budget is not buffered"
        );
        assert!(fetch.header.is_none());
        assert!(fetch.chunks.is_empty());
    }
}

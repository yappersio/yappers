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
//! rotation. That bounds holder storage per line, at about 3.2 MB per
//! bundle at 5,000 members.
//!
//! **How a holder fetches.** Over an ordinary session it asks a peer for
//! the bundle's header, checks it against the epoch's commitment, then asks
//! for the chunks [`ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS`] at a time,
//! the next batch only once the last one arrived. Every chunk is checked
//! against the header before it is kept, and the whole bundle is stored
//! only once it is complete. One whole-bundle fetch runs per session, so a
//! holder's memory holds at most one bundle per session. No record names
//! the holders: a reader finds one by asking.
//!
//! **How a reader finds one.** It asks its session peers first. When none
//! serves, it asks for an introduction to a manager holder, chosen by a hash
//! of its own device and the bundle, so readers spread over the holders.
//! The sealer comes last.
//!
//! **Pace.** A holder serves only what a session asks, at most
//! [`ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS`] parts per request, onto
//! that session's bounded bulk queue. A refused part is not sent, and the
//! asker retries later.
//!
//! [`HELD_BUNDLES_PER_LINE`]: hub_store::HELD_BUNDLES_PER_LINE
//! [`ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS`]: hub_core::limits::ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS

use hub_core::{
    ids::{AccountId, DeviceId},
    key_bundle::{KeyBundle, KeyBundleChunk, KeyBundleHeader},
    limits::ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS,
    room_scoped_control::ChannelKeyBundleCommitment,
};
use hub_room::{GovernanceState, ScopedChannelKeyEpoch};
use std::time::Duration;

use crate::HubApp;

/// How long a whole-bundle fetch waits for its next part before it gives up
/// on the peer.
pub(super) const HOLDER_FETCH_PATIENCE: Duration = Duration::from_secs(20);

/// How many introductions a reader asks of other holders for one bundle
/// before it dials the sealer.
const HOLDER_ROUNDS_BEFORE_SEALER: u8 = 2;

/// Whether this device holds whole bundles in `state`'s Space: it mirrors
/// the Space, or its account may rotate.
pub(super) fn is_holder(app: &HubApp, state: &GovernanceState, local: AccountId) -> bool {
    super::epoch_rotation::may_rotate(state, local)
        || app
            .scoped_room_runtime
            .cached_mirrors()
            .mirrors(state.room_id())
}

/// The account a reader dials for `hash` on its `round`th try: a manager
/// other than itself and the sealer, picked by a hash of the reader's device
/// and the bundle so readers spread over the holders, and the sealer once
/// [`HOLDER_ROUNDS_BEFORE_SEALER`] rounds found nobody. `None` when there is
/// nobody to dial.
pub(super) fn holder_to_dial(
    state: &GovernanceState,
    local: AccountId,
    device: DeviceId,
    epoch: &ScopedChannelKeyEpoch,
    hash: [u8; 32],
    round: u8,
) -> Option<AccountId> {
    let sealer = epoch.epoch_id_body.issuer_account_id;
    if round < HOLDER_ROUNDS_BEFORE_SEALER {
        let holders: Vec<AccountId> = state
            .members()
            .map(|(account, _)| account)
            .filter(|account| {
                *account != local
                    && *account != sealer
                    && super::epoch_rotation::may_rotate(state, *account)
            })
            .collect();
        if let Some(pick) = pick_holder(&holders, device, hash, round) {
            return Some(pick);
        }
    }
    (sealer != local).then_some(sealer)
}

/// One of `holders`, by a hash of the reader's device, the bundle and the
/// round: the same reader asks the same holder again within a round, and
/// different readers spread evenly.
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
    hasher.update(&[round]);
    let digest = hasher.finalize();
    let value = u64::from_le_bytes(digest.as_bytes()[..8].try_into().unwrap_or([0; 8]));
    let index = usize::try_from(value % holders.len() as u64).unwrap_or(0);
    holders.get(index).copied()
}

/// One whole-bundle fetch a holder runs over one session.
pub(super) struct HolderFetch {
    pub epoch: ScopedChannelKeyEpoch,
    pub commitment: ChannelKeyBundleCommitment,
    pub header: Option<(KeyBundleHeader, Vec<u8>)>,
    pub chunks: Vec<Option<Vec<u8>>>,
    /// Chunk indices asked for and not yet received.
    pub asked: Vec<usize>,
    pub due: tokio::time::Instant,
}

impl HolderFetch {
    pub(super) fn hash(&self) -> [u8; 32] {
        self.commitment.hash
    }

    /// Takes a verified header: the chunk slots it names.
    pub(super) fn accept_header(&mut self, header: KeyBundleHeader, bytes: Vec<u8>) {
        self.chunks = vec![None; header.chunks.len()];
        self.header = Some((header, bytes));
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
        self.asked.retain(|asked| *asked != index);
        true
    }

    /// The next batch of missing chunks to ask for once the last batch
    /// arrived, as part indices (`chunk + 1`); empty while a batch is out or
    /// once every chunk is in.
    pub(super) fn next_batch(&mut self) -> Vec<u16> {
        if !self.asked.is_empty() {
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

    /// The whole bundle once every chunk is in.
    pub(super) fn complete(&self) -> Option<KeyBundle> {
        let (header, header_bytes) = self.header.as_ref()?;
        let chunks = self.chunks.iter().cloned().collect::<Option<Vec<_>>>()?;
        Some(KeyBundle {
            header: header.clone(),
            header_bytes: header_bytes.clone(),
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
}

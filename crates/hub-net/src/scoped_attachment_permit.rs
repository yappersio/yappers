//! Memory-only, one-use authorization permits for scoped `ATTACHMENT` Blob
//! GETs (ADR 0055 plan slice S23c1, owner decision 21).
//!
//! A permit is keyed by the requester endpoint plus the GET intent's own
//! canonical digest, stays valid for [`SCOPED_ATTACHMENT_PERMIT_TTL_MS`] and
//! is bounded by per-endpoint, account, room and global quotas. A scoped
//! `ATTACHMENT` channel object is named by its [`ContentId`] (owner decision
//! 21's own `ChannelObjectIdentity`) and an origin [`RoomOperationId`], and
//! its "is this permit still good" anchor is a live message reference.
//!
//! Granted from inside the authenticated scoped room session
//! (`hub_app::scoped_room::sync`) rather than a separate preflight protocol
//! -- decision 21's whole point -- so nothing here ever runs a handshake or
//! authenticates a peer of its own: the session that already authenticated
//! the peer is this book's only caller, and the peer's own authenticated
//! transport endpoint id (`hub_net::ScopedLink::remote`) is exactly what
//! [`ScopedAttachmentPermitBook::reserve`] binds the permit to, and what a
//! serve-time GET must present again to [`ScopedAttachmentPermitBook::consume`]
//! it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use hub_core::{
    codec::encode_canonical_body,
    ids::{
        AccountId, CiphertextBlobHash, ContentId, IrohEndpointId, RoomChannelId, RoomId,
        RoomOperationId, SpaceBlobGetIntentDigest,
    },
    space_blob_get::{SpaceBlobChunkRange, SpaceBlobGetIntentV1},
};

/// How long a reserved permit stays consumable by its serve-time GET.
pub const SCOPED_ATTACHMENT_PERMIT_TTL_MS: u64 = 15_000;

pub const SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT: usize = 32;
pub const SCOPED_ATTACHMENT_PERMIT_ACCOUNT_LIMIT: usize = 256;
pub const SCOPED_ATTACHMENT_PERMIT_ROOM_LIMIT: usize = 1_024;
pub const SCOPED_ATTACHMENT_PERMIT_GLOBAL_LIMIT: usize = 4_096;
pub const SCOPED_ATTACHMENT_PERMIT_RECORD_BYTES: usize = 2 * 1_024;

// Key, counters and fixed selectors remain comfortably under 512 bytes; the
// canonical intent consumes the remaining budget.
const SCOPED_ATTACHMENT_PERMIT_FIXED_BYTES: usize = 512;

type PermitKey = (IrohEndpointId, SpaceBlobGetIntentDigest);

/// Everything a serve-time Blob GET (`hub_app::content_serve`) needs to
/// finish admitting a scoped attachment once its permit is consumed:
/// exactly the facts the granting session resolved and is willing to
/// re-verify are still true a second time at serve, the same "reserve now,
/// revalidate again before actually serving" shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentPermitAuthority {
    pub requester_account_id: AccountId,
    pub requester_endpoint_id: IrohEndpointId,
    pub room_id: RoomId,
    /// The origin's own channel, or `None` for the members-only Space
    /// avatar (ADR 0055 plan slice S24b, owner decision 22): the avatar's
    /// own `SPACE_AVATAR_SET` operation lives in `SPACE_GOVERNANCE`, not any
    /// channel's writer scope, so it has no channel to name here.
    pub channel_id: Option<RoomChannelId>,
    pub origin_operation_id: RoomOperationId,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
}

impl ScopedAttachmentPermitAuthority {
    fn validate(&self, intent: &SpaceBlobGetIntentV1) -> Result<(), ScopedAttachmentPermitError> {
        if self.requester_account_id.as_bytes() == &[0; 32]
            || self.requester_endpoint_id.as_bytes() == &[0; 32]
            || self.room_id.as_bytes() == &[0; 32]
            || self
                .channel_id
                .is_some_and(|channel_id| channel_id.as_bytes() == &[0; 32])
            || self.origin_operation_id.as_bytes() == &[0; 32]
            || self.content_id.as_bytes() == &[0; 32]
            || self.ciphertext_bytes == 0
            || self.ciphertext_blob_hash != intent.ciphertext_blob_hash
        {
            return Err(ScopedAttachmentPermitError::InvalidAuthority);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct ScopedAttachmentPermitBook {
    state: Arc<Mutex<PermitState>>,
}

impl Default for ScopedAttachmentPermitBook {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(PermitState::default())),
        }
    }
}

impl ScopedAttachmentPermitBook {
    pub fn reserve(
        &self,
        endpoint_id: IrohEndpointId,
        intent: SpaceBlobGetIntentV1,
        authority: ScopedAttachmentPermitAuthority,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<SpaceBlobGetIntentDigest, ScopedAttachmentPermitError> {
        if endpoint_id.as_bytes() == &[0; 32]
            || ttl_ms == 0
            || ttl_ms > SCOPED_ATTACHMENT_PERMIT_TTL_MS
        {
            return Err(ScopedAttachmentPermitError::InvalidReservation);
        }
        intent
            .validate_shape()
            .map_err(|_| ScopedAttachmentPermitError::InvalidIntent)?;
        authority.validate(&intent)?;
        if authority.requester_endpoint_id != endpoint_id {
            return Err(ScopedAttachmentPermitError::InvalidAuthority);
        }
        let canonical = encode_canonical_body(&intent)
            .map_err(|_| ScopedAttachmentPermitError::InvalidIntent)?;
        if canonical
            .len()
            .checked_add(SCOPED_ATTACHMENT_PERMIT_FIXED_BYTES)
            .is_none_or(|bytes| bytes > SCOPED_ATTACHMENT_PERMIT_RECORD_BYTES)
        {
            return Err(ScopedAttachmentPermitError::RecordTooLarge);
        }
        let digest = intent
            .digest()
            .map_err(|_| ScopedAttachmentPermitError::InvalidIntent)?;
        let expires_at_ms = now_ms
            .checked_add(ttl_ms)
            .ok_or(ScopedAttachmentPermitError::InvalidReservation)?;
        let key = (endpoint_id, digest);
        let mut state = self
            .state
            .lock()
            .map_err(|_| ScopedAttachmentPermitError::Unavailable)?;
        state.prune(now_ms)?;
        if state.entries.contains_key(&key) {
            return Err(ScopedAttachmentPermitError::Duplicate);
        }
        state.require_capacity(
            endpoint_id,
            authority.requester_account_id,
            authority.room_id,
        )?;
        increment(&mut state.endpoint_counts, endpoint_id);
        increment(&mut state.account_counts, authority.requester_account_id);
        increment(&mut state.room_counts, authority.room_id);
        state
            .expiry_index
            .entry(expires_at_ms)
            .or_default()
            .insert(key);
        state.entries.insert(
            key,
            ScopedAttachmentPermitRecord {
                digest,
                intent,
                authority,
                expires_at_ms,
            },
        );
        Ok(digest)
    }

    pub fn consume(
        &self,
        endpoint_id: IrohEndpointId,
        digest: SpaceBlobGetIntentDigest,
        intent: &SpaceBlobGetIntentV1,
        now_ms: u64,
    ) -> Result<ScopedAttachmentPermitAuthority, ScopedAttachmentPermitError> {
        let mut state = self.matching(endpoint_id, digest, intent, now_ms)?;
        state
            .remove(&(endpoint_id, digest))
            .map(|record| record.authority)
    }

    /// Whether [`Self::consume`] would take a permit for this GET now, spending nothing: a serve
    /// that may refuse before spending it tells a busy answer only to a requester holding one,
    /// so a peer without one cannot learn whether this device holds the blob (M20).
    pub fn holds(
        &self,
        endpoint_id: IrohEndpointId,
        digest: SpaceBlobGetIntentDigest,
        intent: &SpaceBlobGetIntentV1,
        now_ms: u64,
    ) -> bool {
        self.matching(endpoint_id, digest, intent, now_ms).is_ok()
    }

    /// The locked book, once it holds an unexpired permit exactly matching this GET.
    fn matching(
        &self,
        endpoint_id: IrohEndpointId,
        digest: SpaceBlobGetIntentDigest,
        intent: &SpaceBlobGetIntentV1,
        now_ms: u64,
    ) -> Result<std::sync::MutexGuard<'_, PermitState>, ScopedAttachmentPermitError> {
        let calculated = intent
            .digest()
            .map_err(|_| ScopedAttachmentPermitError::InvalidIntent)?;
        if calculated != digest {
            return Err(ScopedAttachmentPermitError::Mismatch);
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| ScopedAttachmentPermitError::Unavailable)?;
        state.prune(now_ms)?;
        let record = state
            .entries
            .get(&(endpoint_id, digest))
            .ok_or(ScopedAttachmentPermitError::Missing)?;
        if record.digest != digest
            || record.intent != *intent
            || record.authority.ciphertext_blob_hash != intent.ciphertext_blob_hash
        {
            return Err(ScopedAttachmentPermitError::Mismatch);
        }
        Ok(state)
    }

    /// Whether a [`Self::reserve`] for this requester could succeed now, checked before the
    /// grant resolves anything so a full book costs no resolve: `Ok` when the four quotas
    /// [`Self::reserve`] enforces have room, or when the requester already holds an outstanding
    /// permit for the same origin and exact ranges (that one is answered again, see
    /// [`ScopedAttachmentPermitError::Duplicate`]). Otherwise the first full quota, in
    /// [`Self::reserve`]'s order. Reserves nothing; only expired permits leave.
    pub fn has_room(
        &self,
        endpoint_id: IrohEndpointId,
        account_id: AccountId,
        room_id: RoomId,
        origin_operation_id: RoomOperationId,
        chunk_ranges: &[SpaceBlobChunkRange],
        now_ms: u64,
    ) -> Result<(), ScopedAttachmentPermitError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| ScopedAttachmentPermitError::Unavailable)?;
        state.prune(now_ms)?;
        let full = match state.require_capacity(endpoint_id, account_id, room_id) {
            Ok(()) => return Ok(()),
            Err(full) => full,
        };
        // A requester's permits sit under its own endpoint, at most the endpoint quota of them.
        let first = (endpoint_id, SpaceBlobGetIntentDigest::from_bytes([0; 32]));
        let last = (
            endpoint_id,
            SpaceBlobGetIntentDigest::from_bytes([u8::MAX; 32]),
        );
        let outstanding = state.entries.range(first..=last).any(|(_, record)| {
            record.authority.requester_account_id == account_id
                && record.authority.room_id == room_id
                && record.authority.origin_operation_id == origin_operation_id
                && record.intent.chunk_ranges.as_slice() == chunk_ranges
        });
        if outstanding { Ok(()) } else { Err(full) }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.state.lock().unwrap().entries.len()
    }
}

#[derive(Debug)]
struct ScopedAttachmentPermitRecord {
    digest: SpaceBlobGetIntentDigest,
    intent: SpaceBlobGetIntentV1,
    authority: ScopedAttachmentPermitAuthority,
    expires_at_ms: u64,
}

#[derive(Debug, Default)]
struct PermitState {
    entries: BTreeMap<PermitKey, ScopedAttachmentPermitRecord>,
    endpoint_counts: BTreeMap<IrohEndpointId, usize>,
    account_counts: BTreeMap<AccountId, usize>,
    room_counts: BTreeMap<RoomId, usize>,
    expiry_index: BTreeMap<u64, BTreeSet<PermitKey>>,
}

impl PermitState {
    fn require_capacity(
        &self,
        endpoint_id: IrohEndpointId,
        account_id: AccountId,
        room_id: RoomId,
    ) -> Result<(), ScopedAttachmentPermitError> {
        if self.entries.len() >= SCOPED_ATTACHMENT_PERMIT_GLOBAL_LIMIT {
            return Err(ScopedAttachmentPermitError::GlobalQuota);
        }
        if self.endpoint_counts.get(&endpoint_id).copied().unwrap_or(0)
            >= SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT
        {
            return Err(ScopedAttachmentPermitError::EndpointQuota);
        }
        if self.account_counts.get(&account_id).copied().unwrap_or(0)
            >= SCOPED_ATTACHMENT_PERMIT_ACCOUNT_LIMIT
        {
            return Err(ScopedAttachmentPermitError::AccountQuota);
        }
        if self.room_counts.get(&room_id).copied().unwrap_or(0)
            >= SCOPED_ATTACHMENT_PERMIT_ROOM_LIMIT
        {
            return Err(ScopedAttachmentPermitError::RoomQuota);
        }
        Ok(())
    }

    fn prune(&mut self, now_ms: u64) -> Result<(), ScopedAttachmentPermitError> {
        let expiry_times = self
            .expiry_index
            .range(..=now_ms)
            .map(|(expires_at_ms, _)| *expires_at_ms)
            .collect::<Vec<_>>();
        for expires_at_ms in expiry_times {
            let keys = self
                .expiry_index
                .get(&expires_at_ms)
                .cloned()
                .ok_or(ScopedAttachmentPermitError::Unavailable)?;
            for key in keys {
                self.remove(&key)?;
            }
        }
        Ok(())
    }

    fn remove(
        &mut self,
        key: &PermitKey,
    ) -> Result<ScopedAttachmentPermitRecord, ScopedAttachmentPermitError> {
        let record = self
            .entries
            .get(key)
            .ok_or(ScopedAttachmentPermitError::Missing)?;
        if !self
            .expiry_index
            .get(&record.expires_at_ms)
            .is_some_and(|keys| keys.contains(key))
            || self.endpoint_counts.get(&key.0).copied().unwrap_or(0) == 0
            || self
                .account_counts
                .get(&record.authority.requester_account_id)
                .copied()
                .unwrap_or(0)
                == 0
            || self
                .room_counts
                .get(&record.authority.room_id)
                .copied()
                .unwrap_or(0)
                == 0
        {
            return Err(ScopedAttachmentPermitError::Unavailable);
        }
        let expires_at_ms = record.expires_at_ms;
        let account_id = record.authority.requester_account_id;
        let room_id = record.authority.room_id;
        let record = self.entries.remove(key).expect("entry checked above");
        let expiry_keys = self
            .expiry_index
            .get_mut(&expires_at_ms)
            .expect("expiry index checked above");
        expiry_keys.remove(key);
        if expiry_keys.is_empty() {
            self.expiry_index.remove(&expires_at_ms);
        }
        decrement(&mut self.endpoint_counts, key.0);
        decrement(&mut self.account_counts, account_id);
        decrement(&mut self.room_counts, room_id);
        Ok(record)
    }
}

fn increment<K: Ord + Copy>(counts: &mut BTreeMap<K, usize>, key: K) {
    let count = counts.entry(key).or_default();
    *count += 1;
}

fn decrement<K: Ord + Copy>(counts: &mut BTreeMap<K, usize>, key: K) {
    let count = counts.get_mut(&key).expect("count checked before mutation");
    *count -= 1;
    if *count == 0 {
        counts.remove(&key);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedAttachmentPermitError {
    #[error("scoped attachment permit reservation is invalid")]
    InvalidReservation,
    #[error("scoped attachment permit intent is invalid")]
    InvalidIntent,
    #[error("scoped attachment permit authority snapshot is invalid")]
    InvalidAuthority,
    #[error("scoped attachment permit record exceeds its byte bound")]
    RecordTooLarge,
    #[error("an identical scoped attachment permit is already outstanding")]
    Duplicate,
    #[error("scoped attachment permit endpoint quota is exhausted")]
    EndpointQuota,
    #[error("scoped attachment permit account quota is exhausted")]
    AccountQuota,
    #[error("scoped attachment permit room quota is exhausted")]
    RoomQuota,
    #[error("scoped attachment permit global quota is exhausted")]
    GlobalQuota,
    #[error("scoped attachment permit is missing or expired")]
    Missing,
    #[error("scoped attachment permit does not match the exact request")]
    Mismatch,
    #[error("scoped attachment permit registry is unavailable")]
    Unavailable,
}

#[cfg(test)]
mod tests {
    use hub_core::{ids::SpaceBlobGetIntentDigest, space_blob_get::SpaceBlobChunkRange};

    use super::*;

    fn intent(marker: u8) -> SpaceBlobGetIntentV1 {
        SpaceBlobGetIntentV1::new(
            CiphertextBlobHash::from_bytes([marker; 32]),
            vec![SpaceBlobChunkRange::new(0, None).unwrap()],
        )
        .unwrap()
    }

    fn authority(marker: u8, endpoint_id: IrohEndpointId) -> ScopedAttachmentPermitAuthority {
        ScopedAttachmentPermitAuthority {
            requester_account_id: AccountId::from_bytes([marker; 32]),
            requester_endpoint_id: endpoint_id,
            room_id: RoomId::from_bytes([marker + 1; 32]),
            channel_id: Some(RoomChannelId::from_bytes([marker + 2; 32])),
            origin_operation_id: RoomOperationId::from_bytes([marker + 3; 32]),
            content_id: ContentId::from_bytes([marker + 4; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([marker; 32]),
            ciphertext_bytes: 1,
        }
    }

    #[test]
    fn permit_is_exact_one_use_and_mismatch_does_not_consume() {
        let book = ScopedAttachmentPermitBook::default();
        let endpoint = IrohEndpointId::from_bytes([1; 32]);
        let intent = intent(10);
        let digest = book
            .reserve(
                endpoint,
                intent.clone(),
                authority(10, endpoint),
                100,
                15_000,
            )
            .unwrap();
        assert_eq!(
            book.reserve(
                endpoint,
                intent.clone(),
                authority(10, endpoint),
                100,
                15_000
            )
            .unwrap_err(),
            ScopedAttachmentPermitError::Duplicate
        );
        assert_eq!(
            book.consume(IrohEndpointId::from_bytes([2; 32]), digest, &intent, 101)
                .unwrap_err(),
            ScopedAttachmentPermitError::Missing
        );
        assert_eq!(
            book.consume(
                endpoint,
                SpaceBlobGetIntentDigest::from_bytes([9; 32]),
                &intent,
                101
            )
            .unwrap_err(),
            ScopedAttachmentPermitError::Mismatch
        );
        assert_eq!(book.len(), 1);
        assert_eq!(
            book.consume(endpoint, digest, &intent, 101).unwrap(),
            authority(10, endpoint)
        );
        assert_eq!(book.len(), 0);
        assert_eq!(
            book.consume(endpoint, digest, &intent, 101).unwrap_err(),
            ScopedAttachmentPermitError::Missing
        );
    }

    #[test]
    fn expiry_prunes_counts_before_new_reservation() {
        let book = ScopedAttachmentPermitBook::default();
        let endpoint = IrohEndpointId::from_bytes([1; 32]);
        let old = intent(10);
        let old_digest = book
            .reserve(endpoint, old.clone(), authority(10, endpoint), 100, 1)
            .unwrap();
        assert_eq!(
            book.consume(endpoint, old_digest, &old, 101).unwrap_err(),
            ScopedAttachmentPermitError::Missing
        );
        assert_eq!(book.len(), 0);
        book.reserve(endpoint, intent(11), authority(11, endpoint), 101, 1)
            .unwrap();
    }

    #[test]
    fn endpoint_quota_releases_after_consumption() {
        let book = ScopedAttachmentPermitBook::default();
        let endpoint = IrohEndpointId::from_bytes([1; 32]);
        let mut first = None;
        for marker in 10..10 + SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT as u8 {
            let intent = intent(marker);
            let digest = book
                .reserve(
                    endpoint,
                    intent.clone(),
                    authority(marker, endpoint),
                    100,
                    100,
                )
                .unwrap();
            first.get_or_insert((digest, intent));
        }
        assert_eq!(
            book.reserve(endpoint, intent(100), authority(100, endpoint), 100, 100)
                .unwrap_err(),
            ScopedAttachmentPermitError::EndpointQuota
        );
        let (digest, consumed_intent) = first.unwrap();
        book.consume(endpoint, digest, &consumed_intent, 100)
            .unwrap();
        book.reserve(endpoint, intent(100), authority(100, endpoint), 100, 100)
            .unwrap();
    }

    /// P6-S1: the read-only capacity check answers what a reservation would, before anything is
    /// resolved: room, a full quota, or the requester's own outstanding permit for the same
    /// origin and ranges; it reserves nothing, and expired permits free their quota.
    #[test]
    fn has_room_tells_a_full_book_from_an_outstanding_permit() {
        let book = ScopedAttachmentPermitBook::default();
        let endpoint = IrohEndpointId::from_bytes([1; 32]);
        let account = AccountId::from_bytes([7; 32]);
        let room = RoomId::from_bytes([8; 32]);
        let whole = [SpaceBlobChunkRange::new(0, None).unwrap()];
        let has_room = |origin: RoomOperationId, ranges: &[SpaceBlobChunkRange], now_ms| {
            book.has_room(endpoint, account, room, origin, ranges, now_ms)
        };
        assert_eq!(
            has_room(RoomOperationId::from_bytes([1; 32]), &whole, 100),
            Ok(())
        );
        for marker in 0..SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT as u8 {
            let mut permit = authority(10, endpoint);
            permit.requester_account_id = account;
            permit.room_id = room;
            permit.origin_operation_id = RoomOperationId::from_bytes([marker + 1; 32]);
            permit.ciphertext_blob_hash = CiphertextBlobHash::from_bytes([marker + 1; 32]);
            book.reserve(endpoint, intent(marker + 1), permit, 100, 100)
                .unwrap();
        }
        assert_eq!(book.len(), SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT);
        assert_eq!(
            has_room(RoomOperationId::from_bytes([200; 32]), &whole, 100),
            Err(ScopedAttachmentPermitError::EndpointQuota),
            "a new origin finds the endpoint quota full"
        );
        assert_eq!(
            has_room(RoomOperationId::from_bytes([1; 32]), &whole, 100),
            Ok(()),
            "an outstanding permit for the same origin and ranges is answered again"
        );
        let other_ranges = [SpaceBlobChunkRange::new(4, None).unwrap()];
        assert_eq!(
            has_room(RoomOperationId::from_bytes([1; 32]), &other_ranges, 100),
            Err(ScopedAttachmentPermitError::EndpointQuota),
            "other ranges of the same origin are a new permit"
        );
        assert_eq!(book.len(), SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT);
        assert_eq!(
            has_room(RoomOperationId::from_bytes([200; 32]), &whole, 200),
            Ok(()),
            "expired permits free their quota"
        );
        assert_eq!(book.len(), 0);
    }

    /// One range permit of `requester`'s `range`th concurrent fetch, all in one Space: every
    /// requester its own account and endpoint, every permit its own intent.
    fn burst_permit(
        requester: u16,
        range: u16,
    ) -> (
        IrohEndpointId,
        SpaceBlobGetIntentV1,
        ScopedAttachmentPermitAuthority,
    ) {
        let mut account = [0x11; 32];
        account[..2].copy_from_slice(&requester.to_be_bytes());
        let mut hash = [0x22; 32];
        hash[..2].copy_from_slice(&requester.to_be_bytes());
        hash[2..4].copy_from_slice(&range.to_be_bytes());
        let endpoint = IrohEndpointId::from_bytes(account);
        let intent = SpaceBlobGetIntentV1::new(
            CiphertextBlobHash::from_bytes(hash),
            vec![SpaceBlobChunkRange::new(0, None).unwrap()],
        )
        .unwrap();
        let authority = ScopedAttachmentPermitAuthority {
            requester_account_id: AccountId::from_bytes(account),
            requester_endpoint_id: endpoint,
            room_id: RoomId::from_bytes([0x33; 32]),
            channel_id: Some(RoomChannelId::from_bytes([0x44; 32])),
            origin_operation_id: RoomOperationId::from_bytes([0x55; 32]),
            content_id: ContentId::from_bytes([0x66; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes(hash),
            ciphertext_bytes: 1,
        };
        (endpoint, intent, authority)
    }

    /// Reserves `ranges` permits for each of `requesters` at one instant, every one within the
    /// TTL of the others; how many a quota refused.
    fn burst(requesters: u16, ranges: u16) -> usize {
        let book = ScopedAttachmentPermitBook::default();
        let mut refused = 0;
        for requester in 0..requesters {
            for range in 0..ranges {
                let (endpoint, intent, authority) = burst_permit(requester, range);
                match book.reserve(endpoint, intent, authority, 100, 15_000) {
                    Ok(_) => {}
                    Err(
                        ScopedAttachmentPermitError::EndpointQuota
                        | ScopedAttachmentPermitError::AccountQuota
                        | ScopedAttachmentPermitError::RoomQuota
                        | ScopedAttachmentPermitError::GlobalQuota,
                    ) => refused += 1,
                    Err(error) => panic!("unexpected reservation error {error:?}"),
                }
            }
        }
        refused
    }

    /// The download burst the bloat scenario puts on one holder -- the uploader of a new file,
    /// asked by every other member at once -- fits the book many times over: a requester asks a
    /// holder for one range per fetch at a time (the swarm), and runs at most four downloads,
    /// one mirror fetch and one retry, so 19 members hold at most 114 permits, against an
    /// endpoint quota of 32 and a room quota of 1,024. A full book is not what failed the bloat
    /// run's downloads; the quota stays. At Space scale the room quota is the bound: a 5k-member
    /// burst is held to 1,024 outstanding permits (2 MiB of records) per Space and 4,096 (8 MiB)
    /// per device, the requesters past it asking another holder or waiting for one.
    #[test]
    fn a_space_burst_fits_the_permit_book_and_its_room_quota_bounds_a_crowd() {
        assert_eq!(
            burst(19, 6),
            0,
            "the bloat scenario's burst is never refused"
        );
        // Up to the endpoint quota, one requester is never refused either.
        assert_eq!(burst(1, 32), 0);
        assert_eq!(burst(1, 33), 1);
        // A crowd of single-range requesters fills the room quota, then is refused.
        assert_eq!(burst(1_100, 1), 1_100 - SCOPED_ATTACHMENT_PERMIT_ROOM_LIMIT);
    }

    #[test]
    fn endpoint_binding_is_enforced_at_reservation() {
        let book = ScopedAttachmentPermitBook::default();
        let endpoint = IrohEndpointId::from_bytes([1; 32]);
        let other_endpoint = IrohEndpointId::from_bytes([2; 32]);
        let mut mismatched = authority(10, endpoint);
        mismatched.requester_endpoint_id = other_endpoint;
        assert_eq!(
            book.reserve(endpoint, intent(10), mismatched, 100, 100)
                .unwrap_err(),
            ScopedAttachmentPermitError::InvalidAuthority
        );
    }

    #[test]
    fn ttl_over_the_shared_ceiling_is_rejected() {
        let book = ScopedAttachmentPermitBook::default();
        let endpoint = IrohEndpointId::from_bytes([1; 32]);
        assert_eq!(
            book.reserve(
                endpoint,
                intent(10),
                authority(10, endpoint),
                100,
                SCOPED_ATTACHMENT_PERMIT_TTL_MS + 1,
            )
            .unwrap_err(),
            ScopedAttachmentPermitError::InvalidReservation
        );
    }
}

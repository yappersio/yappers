//! P6-S4: a file no shown message references any more leaves this device.
//!
//! When a message stops showing -- deleted, or its standing lost -- or stops
//! referencing a file, the transaction that drops its attachment reference
//! also writes a release row for the origin in the decrypt queue table
//! (`super::derived`). The row is durable with the drop, so a crash between
//! the two never leaves a file kept for good, and nothing needs to sweep.
//!
//! The content reconciliation worker ([`release_deleted_attachments`]) reads
//! the rows of each room that wrote some, under the room lock and once no
//! content of the room waits to be derived: an edit drops its message's
//! references until its revision is derived, and an edit never releases. A
//! row whose origin a shown message of its channel still references is only
//! dropped. Otherwise every owner this device holds the origin's file under
//! goes: the user's own upload, a downloaded copy and a mirror's copy alike
//! (coordinator decisions 1 and 2). Avatars, member photos and DM files have
//! content ids of their own and are never touched.
//!
//! A released file waits for the ordinary content collection, after its
//! grace (`hub_store::PHYSICAL_BLOB_GC_GRACE_MS`): a delete undone in that
//! time re-owns it without the network, and a transfer serving it holds its
//! bytes while its lease lasts.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use hub_core::{
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    ids::{RoomChannelId, RoomId, RoomOperationId},
};
use hub_store::{
    MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobOwnerRemoval, RoomScopedIndexDelta, RoomScopedIndexTable as Table,
};

use super::{ScopedRoomError, ScopedRoomUseCases, derived, governance, index};
use crate::HubApp;

/// The release rows one room transaction reads.
const RELEASE_PAGE: usize = 256;

/// How often every known room is read for release rows, not only the rooms
/// this process saw write some: what the first pass after a start finds.
const SWEEP_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// The rooms whose release rows wait for the worker.
#[derive(Default)]
pub(crate) struct Releases(Mutex<Pending>);

#[derive(Default)]
struct Pending {
    rooms: BTreeSet<RoomId>,
    swept_at: Option<Instant>,
}

impl Releases {
    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The rooms to read now: the noted ones, and every known room when a
    /// sweep is due.
    fn take(&self, now: Instant) -> (BTreeSet<RoomId>, bool) {
        let mut pending = self.pending();
        let sweep = pending
            .swept_at
            .is_none_or(|at| now.duration_since(at) >= SWEEP_EVERY);
        if sweep {
            pending.swept_at = Some(now);
        }
        (std::mem::take(&mut pending.rooms), sweep)
    }

    fn keep(&self, rooms: impl IntoIterator<Item = RoomId>) {
        self.pending().rooms.extend(rooms);
    }

    #[cfg(test)]
    pub(crate) fn pending_rooms_for_test(&self) -> BTreeSet<RoomId> {
        self.pending().rooms.clone()
    }
}

impl ScopedRoomUseCases {
    /// Whether a message of `channel_id` this account is shown now references the attachment
    /// `origin_operation_id`: what keeps its file here when another message of it is deleted.
    /// False once this account no longer reads the channel.
    pub(crate) fn attachment_still_shown(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> Result<bool, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        self.channel_has_attachment_reference_visible_to(
            &state,
            room_id,
            channel_id,
            origin_operation_id,
            account_id,
            None,
        )
    }
}

/// `room_id` wrote release rows: the worker reads them on its next page.
pub(super) fn note(app: &HubApp, room_id: RoomId) {
    app.scoped_room_runtime.attachment_releases.keep([room_id]);
    // A Yapp's message is one that may have stopped showing: its local data follows.
    super::yapp_cleanup::note_gone(app, room_id);
    app.content_reconciliation_wake.notify_one();
}

/// Releases the files of every release row the noted rooms hold, or every
/// known room's once a sweep is due: the count of files released. A room
/// whose lock is taken, or whose content waits to be derived, stays noted
/// for the next call.
pub(crate) async fn release_deleted_attachments(
    app: &HubApp,
    now_ms: u64,
) -> Result<usize, ScopedRoomError> {
    let releases = &app.scoped_room_runtime.attachment_releases;
    let (mut rooms, sweep) = releases.take(Instant::now());
    if sweep {
        rooms.extend(crate::run_store_work(|| {
            app.store().room_scoped_known_rooms()
        })?);
    }
    if rooms.is_empty() {
        return Ok(0);
    }
    let Ok(_content) = app.begin_content_operation() else {
        // A content operation in flight holds the rooms for its next pass;
        // dropping them here would leave the file until the six-hour sweep.
        releases.keep(rooms);
        return Ok(0);
    };
    let _operation = app.acquire_physical_blob_operation().await;
    let mut released = BTreeSet::new();
    let mut left = Vec::new();
    let mut failure = None;
    crate::run_store_work(|| {
        for room_id in rooms {
            match release_room(app, room_id, now_ms, &mut released) {
                Ok(true) => {}
                Ok(false) => left.push(room_id),
                Err(error) => {
                    left.push(room_id);
                    failure.get_or_insert(error);
                }
            }
        }
    });
    releases.keep(left);
    crate::content_resource_policy::refresh_released_cards(app, &released);
    match failure {
        Some(error) => Err(error),
        None => Ok(released.len()),
    }
}

/// One page of `room_id`'s release rows, under its lock: whether the room is
/// done. The caller holds the physical blob barrier.
fn release_room(
    app: &HubApp,
    room_id: RoomId,
    now_ms: u64,
    released: &mut BTreeSet<PhysicalBlobKey>,
) -> Result<bool, ScopedRoomError> {
    let owner = app
        .room_owners
        .owner(room_id)
        .map_err(|_| ScopedRoomError::RoomLockUnavailable)?;
    let _guard = match owner.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return Ok(false),
    };
    let store = app.store();
    let (start, end) = derived::release_range(room_id);
    let rows = store.room_scoped_index_range(Table::DecryptQueue, &start, &end, RELEASE_PAGE)?;
    if rows.is_empty() {
        return Ok(true);
    }
    if derived::deriving(store, room_id)? {
        return Ok(false);
    }
    let physical_blobs = store.physical_blobs();
    let mut delta = RoomScopedIndexDelta::for_room(room_id);
    let mut removals = Vec::new();
    for (key, _) in &rows {
        delta.delete(Table::DecryptQueue, key);
        let (topic, origin) = derived::release_entry(key)?;
        if !derived::referencing_creates(store, topic, origin)?.is_empty() {
            continue;
        }
        let Some(operation) = index::attachment_origin(store, origin)? else {
            continue;
        };
        let Ok(publication) = decode_scoped_channel_publication(&operation) else {
            continue;
        };
        if publication.kind != ChannelPublicationKind::ATTACHMENT {
            continue;
        }
        let binding = publication.commitment.binding;
        // M11: a mirror of the room keeps no interest in a file nothing references; before
        // its owners go, so a failure in between leaves the row to retry both.
        store
            .release_unreferenced_mirror_interest(room_id, binding.content_id)
            .map_err(|error| match error {
                hub_store::MirrorBookkeepingError::Store(error) => ScopedRoomError::Store(error),
                error => {
                    tracing::warn!(?error, "a released file's mirror interest stays");
                    ScopedRoomError::Store(hub_store::StoreError::Corrupt(
                        "mirror interest release failed",
                    ))
                }
            })?;
        let blob = PhysicalBlobKey::from_bytes(*binding.ciphertext_blob_hash.as_bytes());
        let Some(record) = physical_blobs.get(blob)? else {
            continue;
        };
        let content_id = binding.content_id;
        let owners: Vec<PhysicalBlobOwner> = physical_blobs
            .owners(blob, MAX_PHYSICAL_BLOB_OWNERS)?
            .into_iter()
            .filter(|owner| {
                matches!(
                    owner.kind,
                    PhysicalBlobOwnerKind::ScopedAttachment(id)
                        | PhysicalBlobOwnerKind::ScopedAttachmentCopy(id)
                        | PhysicalBlobOwnerKind::ScopedAttachmentMirror(id)
                        if id == content_id
                )
            })
            .collect();
        if owners.is_empty() {
            continue;
        }
        removals.push(PhysicalBlobOwnerRemoval {
            key: blob,
            exact_bytes: record.exact_bytes,
            owners,
            now_ms: now_ms.max(record.last_used_at_ms),
        });
    }
    // The owners go first: a failure keeps the rows for the next pass.
    physical_blobs.remove_owners(&removals)?;
    released.extend(removals.iter().map(|removal| removal.key));
    store.commit_room_scoped_index(&delta)?;
    Ok(rows.len() < RELEASE_PAGE)
}

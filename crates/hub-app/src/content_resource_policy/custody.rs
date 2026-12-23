//! What this device keeps of other people's files, counted and held to the
//! contribution settings' limits (test round 1, T38). See the parent module
//! doc for what is a copy and what is the user's own.
//!
//! Only a copy of another account's Space attachment or avatar is ever
//! released. Every DM file -- sent, received or kept for reseeding -- is
//! protected: its sender may be gone for good, so it could never be fetched
//! again. So is every upload of the local account and every file of a
//! mirrored Space.
//!
//! Copies are a cache bounded by size and count alone, released the least
//! recently used first; none is released by age (decision, 2026-10-24).
//!
//! Releasing a copy drops the custody that keeps it, the
//! `hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy` owner, and
//! nothing else: the blob waits on disk for the ordinary content collection,
//! and until then fetching it again re-owns it without the network. From the
//! moment it is released the file shows as not downloaded. A copy being read
//! or served keeps its bytes while its lease lasts.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hub_core::ids::{CiphertextBlobHash, ContentId, RoomChannelId, RoomId};
use hub_store::{
    ContentPinReason, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobOwnerRemoval,
};

use super::{ContentResourcePolicyError, ContentResourceUsage};
use crate::{HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope};

/// The copies one write transaction releases (review R4-A-01).
const RELEASE_BATCH: usize = 256;

/// R6-I-06: how many files [`ShownCopies`] keeps the channels of.
const MAX_SHOWN_FILES: usize = 1_024;
/// The channels one file is kept in: a file posted again elsewhere.
const MAX_SHOWN_CHANNELS: usize = 4;

/// R6-I-06: the channels whose message cards this process last read each
/// Space file in as available, so that releasing a copy refreshes exactly
/// those cards: no store row leads from a file back to its messages. At
/// most [`MAX_SHOWN_FILES`], the least recently read leaving first; a
/// mounted card is read again whenever its channel is.
#[derive(Default)]
pub(crate) struct ShownCopies(Mutex<Shown>);

#[derive(Default)]
struct Shown {
    /// Each file, when it was last read, and its channels.
    files: BTreeMap<PhysicalBlobKey, (u64, Vec<(RoomId, RoomChannelId)>)>,
    /// The files by when each was read, oldest first; a row a later read
    /// of its file outdated is skipped.
    order: VecDeque<(u64, PhysicalBlobKey)>,
    reads: u64,
}

impl ShownCopies {
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The channels whose cards showed any of `released`, which no longer
    /// show available.
    fn take(&self, released: &BTreeSet<PhysicalBlobKey>) -> BTreeSet<(RoomId, RoomChannelId)> {
        let mut shown = self.shown();
        released
            .iter()
            .filter_map(|key| shown.files.remove(key))
            .flat_map(|(_, channels)| channels)
            .collect()
    }
}

/// R6-I-06: a message card of `channel_id` in `room_id` read the file
/// `hash` as available (see [`ShownCopies`]). One lock and no store read.
pub(crate) fn note_copy_shown(
    app: &HubApp,
    hash: CiphertextBlobHash,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    let mut guard = app.content_custody_shown.shown();
    let shown = &mut *guard;
    shown.reads += 1;
    let read = shown.reads;
    let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
    let (at, channels) = shown.files.entry(key).or_default();
    *at = read;
    if !channels.contains(&(room_id, channel_id)) {
        if channels.len() >= MAX_SHOWN_CHANNELS {
            channels.remove(0);
        }
        channels.push((room_id, channel_id));
    }
    shown.order.push_back((read, key));
    if shown.order.len() > 2 * MAX_SHOWN_FILES {
        let files = &shown.files;
        shown
            .order
            .retain(|(read, key)| files.get(key).is_some_and(|(at, _)| at == read));
    }
    while shown.files.len() > MAX_SHOWN_FILES {
        let Some((read, key)) = shown.order.pop_front() else {
            break;
        };
        if shown.files.get(&key).is_some_and(|(at, _)| *at == read) {
            shown.files.remove(&key);
        }
    }
}

/// R6-I-06: each channel whose cards showed a file of `released` as
/// available is invalidated, once, so its cards read it as not downloaded
/// and offer to download it again.
pub(crate) fn refresh_released_cards(app: &HubApp, released: &BTreeSet<PhysicalBlobKey>) {
    if released.is_empty() {
        return;
    }
    let channels = app.content_custody_shown.take(released);
    if channels.is_empty() {
        return;
    }
    let Ok(Some(identity)) = app.store().local_identity() else {
        return;
    };
    let scopes: Vec<StateInvalidationScope> = channels
        .into_iter()
        .map(
            |(room_id, channel_id)| StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            },
        )
        .collect();
    for chunk in scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
        let _ = app.publish_state_invalidation(identity.account_id(), chunk.iter().cloned());
    }
}

/// What one [`enforce_content_custody`] pass released.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentCustodyReport {
    pub released_count: u32,
    pub released_bytes: u64,
    /// Copies the pass meant to release but could not, left for the next.
    pub deferred_count: u32,
}

/// Releases copies of other people's files until what remains fits the
/// contribution settings' disk and content limits, the least recently used
/// first. The user's own uploads are never released. The releases commit in
/// batches of [`RELEASE_BATCH`]; a copy that cannot be released now is
/// counted in the report, later copies are released in its place, and it is
/// tried again on the next pass.
pub async fn enforce_content_custody(
    app: &HubApp,
    now_ms: u64,
) -> Result<ContentCustodyReport, ContentResourcePolicyError> {
    let content = app
        .begin_content_operation()
        .map_err(|_| ContentResourcePolicyError::ContentClosed)?;
    let operation = app.acquire_physical_blob_operation().await;
    let arrivals = &app.content_custody_arrivals;
    arrivals.begin_scan();
    // R-DESK-1: the walk reads every copy this device keeps and releases some.
    let pass = crate::run_store_work(|| -> Result<_, ContentResourcePolicyError> {
        let policy = app.store().content_resource_policy().get()?.policy;
        let mut copies = copy_entries(app)?;
        let mut report = ContentCustodyReport::default();
        let mut failed = BTreeSet::new();
        let mut released_keys = BTreeSet::new();
        loop {
            // Planned as if every release succeeds; a failed one is never planned again.
            let mut planned = Vec::new();
            walk_copies(&copies, policy, |blob, copy_owners| {
                if failed.contains(&blob.key) {
                    return false;
                }
                planned.push(removal(blob, copy_owners, now_ms));
                true
            })?;
            if planned.is_empty() {
                break;
            }
            let released = release_copies(app, &planned, &mut failed);
            released_keys.extend(released.iter().copied());
            copies.retain(|(blob, _)| {
                if !released.contains(&blob.key) {
                    return true;
                }
                report.released_count = report.released_count.saturating_add(1);
                report.released_bytes = report.released_bytes.saturating_add(blob.exact_bytes);
                false
            });
            if released.len() == planned.len() {
                break;
            }
        }
        report.deferred_count = u32::try_from(failed.len()).unwrap_or(u32::MAX);
        let bytes = copies.iter().map(|(blob, _)| blob.exact_bytes).sum::<u64>();
        Ok((report, policy, bytes, copies.len() as u64, released_keys))
    });
    let pass = match pass {
        Ok((report, policy, bytes, count, released)) => {
            arrivals.settle(bytes, count, policy);
            Ok((report, released))
        }
        Err(error) => {
            arrivals.forget();
            Err(error)
        }
    };
    drop(operation);
    drop(content);
    let (report, released) = pass?;
    refresh_released_cards(app, &released);
    Ok(report)
}

/// Commits `planned` in batches of [`RELEASE_BATCH`]: the keys released. A
/// batch that fails is retried one copy at a time, and each copy that still
/// fails joins `failed`.
pub(crate) fn release_copies(
    app: &HubApp,
    planned: &[PhysicalBlobOwnerRemoval],
    failed: &mut BTreeSet<PhysicalBlobKey>,
) -> BTreeSet<PhysicalBlobKey> {
    let physical_blobs = app.store().physical_blobs();
    let mut released = BTreeSet::new();
    for batch in planned.chunks(RELEASE_BATCH) {
        if physical_blobs.remove_owners(batch).is_ok() {
            released.extend(batch.iter().map(|removal| removal.key));
            continue;
        }
        for removal in batch {
            if physical_blobs
                .remove_owners(std::slice::from_ref(removal))
                .is_ok()
            {
                released.insert(removal.key);
            } else {
                failed.insert(removal.key);
            }
        }
    }
    released
}

fn removal(blob: &CustodyBlob, copy_owners: &[ContentId], now_ms: u64) -> PhysicalBlobOwnerRemoval {
    PhysicalBlobOwnerRemoval {
        key: blob.key,
        exact_bytes: blob.exact_bytes,
        owners: copy_owners
            .iter()
            .map(|content_id| PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(*content_id),
            })
            .collect(),
        now_ms: now_ms.max(blob.last_used_at_ms),
    }
}

/// Estimated custody released by a draft policy. Physical deletion happens later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentCustodyPreview {
    pub policy_revision: u64,
    pub release_count: u32,
    pub release_bytes: u64,
    pub remaining_count: u32,
    pub remaining_bytes: u64,
}

/// Reads the same custody and decisions as enforcement, without changing policy,
/// references, physical ownership, last-use times, signals or network state.
pub async fn preview_content_custody(
    app: &HubApp,
    expected_revision: u64,
    policy: hub_store::ContentResourcePolicy,
) -> Result<ContentCustodyPreview, ContentResourcePolicyError> {
    policy.validate()?;
    let _operation = app.acquire_physical_blob_operation().await;
    // review R4-A-01: the walk reads every copy, off the async worker.
    crate::run_store_work(|| preview_in_store(app, expected_revision, policy))
}

fn preview_in_store(
    app: &HubApp,
    expected_revision: u64,
    policy: hub_store::ContentResourcePolicy,
) -> Result<ContentCustodyPreview, ContentResourcePolicyError> {
    let require_revision = || -> Result<(), ContentResourcePolicyError> {
        let actual = app.store().content_resource_policy().get()?.revision;
        if actual != expected_revision {
            return Err(hub_store::ContentResourcePolicyStoreError::Conflict {
                expected: expected_revision,
                actual,
            }
            .into());
        }
        Ok(())
    };
    require_revision()?;
    let (report, remaining_bytes, remaining_count) =
        walk_copies(&copy_entries(app)?, policy, |_, _| true)?;
    require_revision()?;
    Ok(ContentCustodyPreview {
        policy_revision: expected_revision,
        release_count: report.released_count,
        release_bytes: report.released_bytes,
        remaining_count: u32::try_from(remaining_count)
            .map_err(|_| ContentResourcePolicyError::UsageOverflow)?,
        remaining_bytes,
    })
}

fn copy_entries(
    app: &HubApp,
) -> Result<Vec<(CustodyBlob, Vec<ContentId>)>, ContentResourcePolicyError> {
    let mut copies = custody_entries(app)?
        .into_iter()
        .filter_map(|entry| match entry.holding {
            Holding::Copy(copy_owners) => Some((entry.blob, copy_owners)),
            Holding::Own | Holding::Received | Holding::Pending => None,
        })
        .collect::<Vec<_>>();
    copies.sort_by_key(|(blob, _)| (blob.last_used_at_ms, blob.key));
    Ok(copies)
}

/// The one eviction decision loop: the least recently used first while the
/// copies exceed a limit. Failed execution leaves usage unchanged and
/// considers later candidates, whereas a preview estimates successful
/// releases.
fn walk_copies(
    copies: &[(CustodyBlob, Vec<ContentId>)],
    policy: hub_store::ContentResourcePolicy,
    mut release_copy: impl FnMut(&CustodyBlob, &[ContentId]) -> bool,
) -> Result<(ContentCustodyReport, u64, u64), ContentResourcePolicyError> {
    let mut bytes = copies
        .iter()
        .try_fold(0_u64, |total, (blob, _)| {
            total.checked_add(blob.exact_bytes)
        })
        .ok_or(ContentResourcePolicyError::UsageOverflow)?;
    let mut count = copies.len() as u64;
    let mut report = ContentCustodyReport::default();
    for (blob, copy_owners) in copies {
        if bytes <= policy.max_disk_bytes && count <= u64::from(policy.max_content_count) {
            break;
        }
        if release_copy(blob, copy_owners) {
            bytes -= blob.exact_bytes;
            count -= 1;
            report.released_count = report.released_count.saturating_add(1);
            report.released_bytes = report.released_bytes.saturating_add(blob.exact_bytes);
        } else {
            report.deferred_count = report.deferred_count.saturating_add(1);
        }
    }
    Ok((report, bytes, count))
}
/// Marks the blob `hash` used now: opening a copy keeps it from being the
/// least recently used. Best effort.
pub(crate) fn note_content_use(app: &HubApp, hash: CiphertextBlobHash) {
    if let Some(now_ms) = system_now_ms() {
        let _ = app
            .store()
            .physical_blobs()
            .touch(PhysicalBlobKey::from_bytes(*hash.as_bytes()), now_ms);
    }
}

/// The usage figures of [`super::evaluate_content_resource_policy`].
pub(super) fn usage(
    app: &HubApp,
    active_serves: u16,
) -> Result<ContentResourceUsage, ContentResourcePolicyError> {
    let mut usage = ContentResourceUsage {
        ciphertext_bytes: 0,
        content_count: 0,
        own_ciphertext_bytes: 0,
        own_content_count: 0,
        received_ciphertext_bytes: 0,
        received_content_count: 0,
        active_serves,
    };
    for entry in custody_entries(app)? {
        let (bytes, count) = match entry.holding {
            Holding::Own => (
                &mut usage.own_ciphertext_bytes,
                &mut usage.own_content_count,
            ),
            Holding::Received => (
                &mut usage.received_ciphertext_bytes,
                &mut usage.received_content_count,
            ),
            Holding::Copy(_) => (&mut usage.ciphertext_bytes, &mut usage.content_count),
            Holding::Pending => continue,
        };
        *bytes = bytes
            .checked_add(entry.blob.exact_bytes)
            .ok_or(ContentResourcePolicyError::UsageOverflow)?;
        *count = count
            .checked_add(1)
            .ok_or(ContentResourcePolicyError::UsageOverflow)?;
    }
    Ok(usage)
}

/// One blob this device holds.
struct CustodyBlob {
    key: PhysicalBlobKey,
    exact_bytes: u64,
    last_used_at_ms: u64,
}

struct CustodyEntry {
    blob: CustodyBlob,
    holding: Holding,
}

enum Holding {
    /// The user's own: a Space attachment or avatar the local account
    /// authored, or a locally owned DM file.
    Own,
    /// Received DM files stay protected, but are not the user's uploads.
    Received,
    /// A copy of another account's Space attachment or avatar, with the
    /// content ids of the copy owners that keep it.
    Copy(Vec<ContentId>),
    /// Held only by an operation in flight (a download not yet kept): neither
    /// counted nor released.
    Pending,
}

/// Every blob this device holds, classified as own or a copy.
fn custody_entries(app: &HubApp) -> Result<Vec<CustodyEntry>, ContentResourcePolicyError> {
    let mut entries = Vec::new();
    for custody in app.store().physical_blobs().custody()? {
        let mut own = false;
        let mut received = false;
        let mut copy_owners = Vec::new();
        for owner in custody.owners {
            match owner {
                PhysicalBlobOwnerKind::ScopedAttachment(_)
                | PhysicalBlobOwnerKind::ScopedAttachmentMirror(_) => {
                    own = true;
                }
                PhysicalBlobOwnerKind::Content(content_id) => {
                    let pin = app.store().content_pins().get(content_id)?;
                    let references = pin
                        .as_ref()
                        .map(|pin| pin.references.as_slice())
                        .unwrap_or_default();
                    if references
                        .iter()
                        .any(|r| r.reason == ContentPinReason::ReceivedCopy)
                        && !references
                            .iter()
                            .any(|r| r.reason == ContentPinReason::OutgoingTransfer)
                    {
                        received = true;
                    } else {
                        own = true;
                    }
                }
                PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id) => {
                    copy_owners.push(content_id);
                }
            }
        }
        let holding = if own {
            Holding::Own
        } else if received {
            Holding::Received
        } else if copy_owners.is_empty() {
            Holding::Pending
        } else {
            Holding::Copy(copy_owners)
        };
        entries.push(CustodyEntry {
            blob: CustodyBlob {
                key: custody.record.key,
                exact_bytes: custody.record.exact_bytes,
                last_used_at_ms: custody.record.last_used_at_ms,
            },
            holding,
        });
    }
    Ok(entries)
}

fn system_now_ms() -> Option<u64> {
    hub_core::time::unix_now_ms().ok()
}

#[cfg(test)]
mod tests;

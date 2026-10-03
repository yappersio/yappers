//! What this device keeps of other people's files, counted and held to the
//! contribution settings' limits (test round 1, T38). See the parent module
//! doc for what is a copy and what is the user's own.
//!
//! Releasing a copy drops the custody that keeps it -- a Space copy's
//! `hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy` owner, a received
//! DM file's pin reference -- and nothing else: the blob waits on disk for
//! the ordinary content collection, and until then fetching it again re-owns
//! it without the network. From the moment it is released the file shows as
//! not downloaded.

use std::collections::BTreeMap;

use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    ContentPinReason, ContentPinReference, PhysicalBlobKey, PhysicalBlobOwner,
    PhysicalBlobOwnerKind,
};

use super::{ContentResourcePolicyError, ContentResourceUsage};
use crate::HubApp;

/// Recent use postpones age-only eviction, never a hard disk or content quota.
const IN_USE_MS: u64 = 60 * 60 * 1_000;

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
/// first, and releases every copy unused for their retention. The user's own
/// uploads are never released. Recent use delays age-only eviction, but hard
/// disk and content limits still release recent copies. A copy that
/// cannot be released now is counted in the report and tried again on the
/// next pass.
pub async fn enforce_content_custody(
    app: &HubApp,
    now_ms: u64,
) -> Result<ContentCustodyReport, ContentResourcePolicyError> {
    let _content = app
        .begin_content_operation()
        .map_err(|_| ContentResourcePolicyError::ContentClosed)?;
    let _operation = app.acquire_physical_blob_operation().await;
    let policy = app.store().content_resource_policy().get()?.policy;
    let copies = copy_entries(app, now_ms)?;
    let (report, _, _) = walk_copies(copies, policy, now_ms, |blob, releases| {
        release(app, blob, releases, now_ms).is_ok()
    })?;
    Ok(report)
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
    now_ms: u64,
) -> Result<ContentCustodyPreview, ContentResourcePolicyError> {
    policy.validate()?;
    let _operation = app.acquire_physical_blob_operation().await;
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
        walk_copies(copy_entries(app, now_ms)?, policy, now_ms, |_, _| true)?;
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
    now_ms: u64,
) -> Result<Vec<(CustodyBlob, Vec<Release>)>, ContentResourcePolicyError> {
    let mut copies = custody_entries(app, now_ms)?
        .into_iter()
        .filter_map(|entry| match entry.holding {
            Holding::Copy(releases) => Some((entry.blob, releases)),
            Holding::Own | Holding::Pending => None,
        })
        .collect::<Vec<_>>();
    copies.sort_by_key(|(blob, _)| (blob.last_used_at_ms, blob.key));
    Ok(copies)
}

/// The one eviction decision loop. Failed execution leaves usage unchanged and
/// considers later candidates, whereas a preview estimates successful releases.
fn walk_copies(
    copies: Vec<(CustodyBlob, Vec<Release>)>,
    policy: hub_store::ContentResourcePolicy,
    now_ms: u64,
    mut release_copy: impl FnMut(&CustodyBlob, &[Release]) -> bool,
) -> Result<(ContentCustodyReport, u64, u64), ContentResourcePolicyError> {
    let mut bytes = copies
        .iter()
        .try_fold(0_u64, |total, (blob, _)| {
            total.checked_add(blob.exact_bytes)
        })
        .ok_or(ContentResourcePolicyError::UsageOverflow)?;
    let mut count = copies.len() as u64;
    let mut report = ContentCustodyReport::default();
    for (blob, releases) in copies {
        let expired = policy.retention_ms != 0
            && blob.last_used_at_ms.saturating_add(policy.retention_ms) <= now_ms;
        let over = bytes > policy.max_disk_bytes || count > u64::from(policy.max_content_count);
        if !over && blob.last_used_at_ms.saturating_add(IN_USE_MS) > now_ms {
            break;
        }
        if !expired && !over {
            break;
        }
        if release_copy(&blob, &releases) {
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
    let now_ms = system_now_ms().unwrap_or(u64::MAX);
    let mut usage = ContentResourceUsage {
        ciphertext_bytes: 0,
        content_count: 0,
        own_ciphertext_bytes: 0,
        own_content_count: 0,
        active_serves,
    };
    for entry in custody_entries(app, now_ms)? {
        let (bytes, count) = match entry.holding {
            Holding::Own => (
                &mut usage.own_ciphertext_bytes,
                &mut usage.own_content_count,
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
    /// The user's own upload: a Space attachment or avatar the local account
    /// authored, a DM file it sent, or a file the user pinned.
    Own,
    /// A copy of someone else's file, with what keeps it.
    Copy(Vec<Release>),
    /// Held only by an operation in flight (a download not yet kept): neither
    /// counted nor released.
    Pending,
}

/// One custody that keeps a copy.
enum Release {
    ScopedCopy(ContentId),
    ContentReference {
        content_id: ContentId,
        reference: ContentPinReference,
        pin_last_used_at_ms: u64,
    },
}

/// Every blob this device holds, classified as own or a copy, with the
/// content pin references live at `now_ms`.
fn custody_entries(
    app: &HubApp,
    now_ms: u64,
) -> Result<Vec<CustodyEntry>, ContentResourcePolicyError> {
    let pins = app
        .store()
        .content_pins()
        .list()?
        .into_iter()
        .map(|record| (record.content_id, record))
        .collect::<BTreeMap<_, _>>();
    let mut entries = Vec::new();
    for custody in app.store().physical_blobs().custody()? {
        let mut own = false;
        let mut releases = Vec::new();
        for owner in custody.owners {
            match owner {
                PhysicalBlobOwnerKind::ScopedAttachment(_) => own = true,
                PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id) => {
                    releases.push(Release::ScopedCopy(content_id));
                }
                PhysicalBlobOwnerKind::Content(content_id) => {
                    let Some(pin) = pins.get(&content_id) else {
                        continue;
                    };
                    let live = pin.references.iter().filter(|reference| {
                        reference
                            .expires_at_ms
                            .is_none_or(|expires_at_ms| expires_at_ms > now_ms)
                    });
                    for reference in live {
                        match reference.reason {
                            ContentPinReason::OutgoingTransfer | ContentPinReason::User => {
                                own = true;
                            }
                            ContentPinReason::ReceivedCopy | ContentPinReason::Reseed => {
                                releases.push(Release::ContentReference {
                                    content_id,
                                    reference: reference.clone(),
                                    pin_last_used_at_ms: pin.last_used_at_ms,
                                });
                            }
                        }
                    }
                }
            }
        }
        let holding = if own {
            Holding::Own
        } else if releases.is_empty() {
            Holding::Pending
        } else {
            Holding::Copy(releases)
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

fn release(
    app: &HubApp,
    blob: &CustodyBlob,
    releases: &[Release],
    now_ms: u64,
) -> Result<(), ContentResourcePolicyError> {
    for release in releases {
        match release {
            Release::ScopedCopy(content_id) => {
                app.store().physical_blobs().remove_owner(
                    blob.key,
                    blob.exact_bytes,
                    &PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(*content_id),
                    },
                    now_ms.max(blob.last_used_at_ms),
                )?;
            }
            Release::ContentReference {
                content_id,
                reference,
                pin_last_used_at_ms,
            } => {
                app.store().content_pins().remove_reference(
                    *content_id,
                    reference,
                    now_ms.max(*pin_last_used_at_ms),
                )?;
            }
        }
    }
    Ok(())
}

fn system_now_ms() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
}

#[cfg(test)]
mod tests;

/// One account's photo file as the recovery tick last verified it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct VerifiedPhotoFile {
    reference: ProfileAvatarBlobRef,
    len: u64,
    modified: SystemTime,
    /// A damaged file is not re-hashed while its metadata is unchanged.
    healthy: bool,
}

/// ADR 0056 section 3 (profile row): this device keeps its own account's photos
/// as user content and caches friends' photos on demand. The recovery tick
/// verifies a present file by metadata (len + mtime) and re-hashes it only when
/// first seen or changed; adopting a friend's newer revision deletes that
/// account's superseded file. The map is in memory only and lives in the
/// runtime's task.
#[derive(Debug, Default)]
pub(super) struct PhotoRecoveryState {
    verified: BTreeMap<AccountId, VerifiedPhotoFile>,
    owners: BTreeMap<AccountId, OwnerRecovery>,
    own_custodied: Option<hub_core::ids::OperationId>,
    next_retention: Option<tokio::time::Instant>,
    accepted: std::collections::BTreeSet<AccountId>,
    cleanup_pending: std::collections::BTreeSet<AccountId>,
    own_pending_operation: Option<hub_core::ids::OperationId>,
    own_due: Option<tokio::time::Instant>,
    own_failures: u8,
}
impl PhotoRecoveryState {
    pub(super) fn prepare_own_custody(&mut self, operation: Option<hub_core::ids::OperationId>) {
        if operation == self.own_custodied || operation.is_none() {
            self.own_due = None;
            return;
        }
        if operation != self.own_pending_operation {
            self.own_pending_operation = operation;
            self.own_failures = 0;
            self.own_due = Some(tokio::time::Instant::now());
        }
    }

    pub(super) fn finish_own_custody(&mut self, success: bool) {
        if success {
            self.own_custodied = self.own_pending_operation;
            self.own_due = None;
            self.own_failures = 0;
        } else {
            self.own_failures = self.own_failures.saturating_add(1);
            self.own_due = Some(
                tokio::time::Instant::now()
                    + RECOVERY_TICK
                        .saturating_mul(
                            1_u32 << u32::from(self.own_failures.saturating_sub(1)).min(8),
                        )
                        .min(MAX_BACKOFF),
            );
        }
    }
    #[cfg(test)]
    pub(super) fn own_custody_due(&self) -> Option<tokio::time::Instant> {
        self.own_due
    }
}

/// What one recovery tick found for an account's current photo file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PhotoPresence {
    /// Present, verified by unchanged metadata or by one full read this tick.
    Present,
    /// Present but damaged; it keeps its per-tick warning without a re-hash.
    Damaged,
    /// Absent; the runtime fetches it.
    Missing,
}

/// One account's current photo for one recovery tick: it evicts what the
/// account superseded (never the local account's own photos, which are user
/// content), then verifies the present file by metadata, re-hashing only a
/// first-seen or changed file.
pub(super) fn retain_current_photo(
    app: &HubApp,
    local: AccountId,
    owner: AccountId,
    reference: &ProfileAvatarBlobRef,
    state: &mut PhotoRecoveryState,
) -> PhotoPresence {
    if owner == local {
        let _ = custody::mark_owned(app, local);
    } else {
        let changed = state
            .verified
            .get(&owner)
            .is_none_or(|file| file.reference != *reference);
        if changed || state.cleanup_pending.contains(&owner) {
            if custody::prune_friend_directory(app, local, owner, Some(reference)) {
                state.cleanup_pending.remove(&owner);
            } else {
                state.cleanup_pending.insert(owner);
            }
        }
    }
    let metadata = match std::fs::metadata(photo_path(app, owner, reference)) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            state.verified.remove(&owner);
            return PhotoPresence::Missing;
        }
        Err(_) => return reverify_photo(app, local, owner, reference, None, state),
    };
    let cacheable = metadata
        .modified()
        .ok()
        .map(|modified| (metadata.len(), modified));
    if let Some((len, modified)) = cacheable
        && let Some(file) = state.verified.get(&owner)
        && file.reference == *reference
        && file.len == len
        && file.modified == modified
    {
        if file.healthy {
            return PhotoPresence::Present;
        }
        tracing::warn!("profile photo: stored optional photo is unavailable");
        return PhotoPresence::Damaged;
    }
    reverify_photo(app, local, owner, reference, cacheable, state)
}

/// A full re-verification (BLAKE3 and container header) of a first-seen or
/// changed file, recorded by metadata so unchanged later ticks skip the hash.
/// Without metadata the file is hashed again next tick instead.
fn reverify_photo(
    app: &HubApp,
    local: AccountId,
    owner: AccountId,
    reference: &ProfileAvatarBlobRef,
    metadata: Option<(u64, SystemTime)>,
    state: &mut PhotoRecoveryState,
) -> PhotoPresence {
    match read_photo(app, owner, reference) {
        Ok(Some(_)) => {
            if let Some((len, modified)) = metadata {
                state.verified.insert(
                    owner,
                    VerifiedPhotoFile {
                        reference: *reference,
                        len,
                        modified,
                        healthy: true,
                    },
                );
            }
            PhotoPresence::Present
        }
        Ok(None) => {
            state.verified.remove(&owner);
            PhotoPresence::Missing
        }
        Err(error) => {
            if owner != local && custody::discard_damaged_friend_photo(app, local, owner, reference)
            {
                state.verified.remove(&owner);
                return PhotoPresence::Missing;
            }
            // Own user content stays; cache repair is handled with its explicit local-owner gate.
            tracing::warn!(
                ?error,
                "profile photo: stored optional photo is unavailable"
            );
            if let Some((len, modified)) = metadata {
                state.verified.insert(
                    owner,
                    VerifiedPhotoFile {
                        reference: *reference,
                        len,
                        modified,
                        healthy: false,
                    },
                );
            }
            PhotoPresence::Damaged
        }
    }
}

//! What the store found wrong with its own tables and how full its content
//! storage is (todo T48, reviewer findings R-STORE-2 and R-STORE-3).
//!
//! Only identity and key material stop [`Store::open`]: the identity
//! journal and marker (which also requires the account's own manifest and
//! authorization to be present and decode), the vaults and their backup, and
//! the pairing bootstrap a paired identity is staged in. Every other table is
//! checked in one of two places, and a failed check never stops the store:
//!
//! - [`OPEN_CHECKS`] run during the open: recoveries the running app relies
//!   on and checks bounded by a fixed limit rather than by history;
//! - [`DEFERRED_AUDITS`] run once after the open, by
//!   [`Store::run_deferred_audits`] on a background thread: every check that
//!   decodes rows the user keeps accumulating.
//!
//! A cache or setting that fails is repaired (dropped back to empty or
//! default) and reported [`StoreTableState::Repaired`]. A table holding the
//! user's own or a peer's authoritative data is never dropped: it is reported
//! [`StoreTableState::Degraded`] and the feature it backs fails closed on the
//! bad rows until they are fixed. Findings are kept for [`Store::health`].

use std::{
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use redb::ReadableDatabase;

use crate::{
    PhysicalBlobKey, PhysicalBlobStoreError, Store, StoreError,
    physical_blobs::budget::{self, StorageBudget},
    schema,
};

/// The content storage budget when the free space of the data folder's
/// volume cannot be read.
///
/// bound: live -- device-local content budget; old content is evicted under it.
pub const DEFAULT_CONTENT_STORAGE_BUDGET_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// The free space the content storage leaves on the data folder's volume.
pub const CONTENT_STORAGE_FREE_RESERVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Once a write that grows the content had to scan the blobs for the budget,
/// how long later writes skip that scan.
const BUDGET_SCAN_INTERVAL_MS: u64 = 60 * 1_000;

/// The store's own health: what the checks found, and the content storage
/// budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreHealthReport {
    /// Every table a check found wrong, in the order found.
    pub tables: Vec<StoreTableHealth>,
    /// Whether [`Store::run_deferred_audits`] has finished.
    pub deferred_audits_done: bool,
    pub storage: StorageBudgetStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreTableHealth {
    pub table: &'static str,
    pub state: StoreTableState,
    /// Why the check failed.
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreTableState {
    /// Derived or cached rows were dropped or rebuilt; the feature works.
    Repaired,
    /// Rows the store must not drop failed their check; the feature may
    /// fail until they are fixed.
    Degraded,
}

/// What the blobs this device holds add up to, against the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageBudgetStatus {
    pub budget_bytes: u64,
    /// The user's own content: DM files and the account's Space uploads.
    pub own_bytes: u64,
    /// Copies of other people's files, released when over budget.
    pub cache_bytes: u64,
    /// Blobs only an operation in flight holds.
    pub pending_bytes: u64,
    /// Own and pending content alone exceed the budget: new own content is
    /// still kept, but the user should free space.
    pub full: bool,
}

/// The data folder's volume: what is free for this user and its whole size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeSpace {
    pub free_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Default)]
pub(crate) struct StoreHealth {
    tables: Mutex<Vec<StoreTableHealth>>,
    download_reserved: Arc<Mutex<u64>>,
    deferred_run: Mutex<()>,
    deferred_done: AtomicBool,
    relationship_repair_epoch: AtomicU64,
    /// Content-lease clock time before which a write skips its budget scan.
    budget_scan_after_ms: AtomicU64,
    #[cfg(test)]
    pub(crate) budget_override: Mutex<Option<StorageBudget>>,
    #[cfg(test)]
    pub(crate) deferred_runs: AtomicU64,
    #[cfg(test)]
    pub(crate) budget_scans: AtomicU64,
}

/// What a download that goes on from stored bytes reserves beyond the missing ones, besides
/// one 256th of the file for its hash tree: room for allocation units and bookkeeping.
const RESUMED_DOWNLOAD_MARGIN_BYTES: u64 = 1024 * 1024;

/// What a download of `bytes` may still allocate with `held` verified bytes stored: everything
/// without any, else the missing bytes and a margin, never more than everything.
fn download_growth(bytes: u64, held: u64) -> u64 {
    if held == 0 {
        return bytes;
    }
    bytes
        .saturating_sub(held)
        .saturating_add(bytes / 256)
        .saturating_add(RESUMED_DOWNLOAD_MARGIN_BYTES)
        .min(bytes)
}

/// Process-owned disk admission, held through GET and owner commit. Dropping a
/// cancelled or failed fetch releases its reservation without a blocking task.
pub struct BlobDownloadReservation {
    reserved: Arc<Mutex<u64>>,
    key: PhysicalBlobKey,
    bytes: u64,
    /// What it still holds of `reserved`; changed only under that lock.
    charged: AtomicU64,
    /// Whether the admission reads the volume's free space, which stored bytes already lower.
    measured: bool,
}
impl Drop for BlobDownloadReservation {
    fn drop(&mut self) {
        let mut held = self.reserved.lock().unwrap_or_else(PoisonError::into_inner);
        *held = held.saturating_sub(self.charged.load(Ordering::Relaxed));
    }
}
impl BlobDownloadReservation {
    /// `bytes` more of the download are stored: the free space says so now, so the other
    /// downloads are not charged for them a second time.
    pub fn note_written(&self, bytes: u64) {
        if !self.measured {
            return;
        }
        let mut held = self.reserved.lock().unwrap_or_else(PoisonError::into_inner);
        let charged = self.charged.load(Ordering::Relaxed);
        let written = bytes.min(charged);
        self.charged.store(charged - written, Ordering::Relaxed);
        *held = held.saturating_sub(written);
    }
    pub(crate) fn covers(&self, store: &Store, key: PhysicalBlobKey, bytes: u64) -> bool {
        Arc::ptr_eq(&self.reserved, &store.store_health.download_reserved)
            && self.key == key
            && self.bytes == bytes
    }
}
impl Store {
    /// Reserves what a fetched copy may still allocate before any network GET: all of
    /// `bytes`, or what is missing beside the `held` verified bytes a download that goes on
    /// finds stored ([`download_growth`]). All concurrent transfers using this store share the
    /// same admission counter, each less what it wrote since
    /// ([`BlobDownloadReservation::note_written`]). Without the volume's free space to read,
    /// stored bytes prove nothing and all of `bytes` stays reserved. Own content remains
    /// admitted below the reserve, as on ordinary owner writes.
    pub fn reserve_blob_download(
        &self,
        key: PhysicalBlobKey,
        bytes: u64,
        held: u64,
        cache: bool,
    ) -> Result<BlobDownloadReservation, PhysicalBlobStoreError> {
        let mut reserved = self
            .store_health
            .download_reserved
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let budget = self.storage_budget();
        let measured = matches!(budget, StorageBudget::FreeSpace(_));
        let charged = download_growth(bytes, if measured { held } else { 0 });
        let total = reserved
            .checked_add(charged)
            .ok_or(PhysicalBlobStoreError::StorageFull)?;
        let available = match budget {
            StorageBudget::FreeSpace(free) => {
                free.saturating_sub(CONTENT_STORAGE_FREE_RESERVE_BYTES)
            }
            StorageBudget::Fixed(_) => {
                let status = self.health()?.storage;
                status.budget_bytes.saturating_sub(
                    status
                        .own_bytes
                        .saturating_add(status.cache_bytes)
                        .saturating_add(status.pending_bytes),
                )
            }
        };
        if cache && charged > 0 && total > available {
            return Err(PhysicalBlobStoreError::StorageFull);
        }
        *reserved = total;
        Ok(BlobDownloadReservation {
            reserved: Arc::clone(&self.store_health.download_reserved),
            key,
            bytes,
            charged: AtomicU64::new(charged),
            measured,
        })
    }
    /// A complete blob already occupies disk; only its owner commit remains.
    #[must_use]
    pub fn reserve_present_blob(
        &self,
        key: PhysicalBlobKey,
        bytes: u64,
    ) -> BlobDownloadReservation {
        BlobDownloadReservation {
            reserved: Arc::clone(&self.store_health.download_reserved),
            key,
            bytes,
            charged: AtomicU64::new(0),
            measured: false,
        }
    }
}

/// One check of a table, and how to repair it when the table only holds what
/// can be fetched or rebuilt again.
struct StoreCheck {
    table: &'static str,
    check: fn(&Store) -> Result<(), String>,
    #[expect(
        clippy::type_complexity,
        reason = "Only rebuildable tables have a repair function; authoritative tables deliberately have none."
    )]
    repair: Option<fn(&Store) -> Result<(), StoreError>>,
}

/// A check whose table holds authoritative data: reported, never repaired.
const fn degraded(table: &'static str, check: fn(&Store) -> Result<(), String>) -> StoreCheck {
    StoreCheck {
        table,
        check,
        repair: None,
    }
}

/// Run during the open, after the identity checks. None decodes history.
const OPEN_CHECKS: &[StoreCheck] = &[
    // Reported, never fatal: the rows are signed install evidence and are kept; every reader
    // checks the row it uses.
    degraded("pairing_bootstraps", |store| {
        crate::pairing_bootstrap::audit_pairing_bootstraps(&store.database()).map_err(reason)
    }),
];

/// How often the checks after open run in full on a store that was closed cleanly.
const FULL_AUDIT_INTERVAL_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const FULL_AUDIT_KEY: &str = "last_full_audit_ms";

/// Run after the open when a full pass is due (`full_audit_due`). The peer-authority tables
/// come last.
const DEFERRED_AUDITS: &[StoreCheck] = &[
    // The pin rows' byte total and the lease indexes are derived from the rows and rebuilt from
    // them when they disagree.
    StoreCheck {
        table: "content_pin_usage",
        check: |store| {
            crate::pins::persistence::audit_derived_rows(&store.database()).map_err(reason)
        },
        repair: Some(crate::pins::persistence::rebuild_derived_rows),
    },
    // BE-02: the records by collection time are derived from the records and rebuilt from them
    // when they disagree.
    StoreCheck {
        table: "physical_blob_eligible",
        check: |store| {
            crate::physical_blobs::gc::audit_eligible_rows(&store.database()).map_err(reason)
        },
        repair: Some(crate::physical_blobs::gc::rebuild_eligible_rows),
    },
    StoreCheck {
        table: "content_resource_policy",
        check: |store| crate::content_resource_policy::audit(&store.database()).map_err(reason),
        repair: Some(|store| {
            clear_tables(store, |write| {
                write.delete_table(schema::CONTENT_RESOURCE_POLICY)?;
                write.open_table(schema::CONTENT_RESOURCE_POLICY)?;
                Ok(())
            })?;
            store.content_resource_policy_cache.forget();
            Ok(())
        }),
    },
    // R-STORE-3, R-STORE-7: the repair fixes every table derived from the message records in
    // resumable batches and keeps the records that do not decode aside, reported Degraded on
    // their own; a repair that did not fix a failure is not run again for it.
    StoreCheck {
        table: "message_archive",
        check: |store| crate::message_archive::audit(&store.database()).map_err(reason),
        repair: Some(crate::message_archive::repair),
    },
    StoreCheck {
        table: "profile_cache",
        check: |store| crate::profile_cache::audit(store).map_err(reason),
        repair: Some(crate::profile_cache::reset_keeping_own),
    },
    StoreCheck {
        table: "local_diagnostics",
        check: |store| crate::local_diagnostics::audit(&store.database()).map_err(reason),
        // The records held in memory go with the rows: their sequences follow the rows'.
        repair: Some(|store| {
            let mut pending = store.local_diagnostic_buffer.lock();
            clear_tables(store, |write| {
                write.delete_table(schema::LOCAL_DIAGNOSTICS)?;
                write.delete_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
                write.open_table(schema::LOCAL_DIAGNOSTICS)?;
                write.open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
                Ok(())
            })?;
            pending.clear();
            Ok(())
        }),
    },
    StoreCheck {
        table: "room_scoped_member_profiles",
        check: |store| crate::room_scoped_member_profile::audit(&store.database()).map_err(reason),
        repair: Some(|store| {
            clear_tables(store, |write| {
                write.delete_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
                write.delete_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
                write.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
                write.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
                Ok(())
            })
        }),
    },
    degraded("packet_allocators", |store| {
        crate::outbox::audit_packet_allocators(&store.database()).map_err(reason)
    }),
    // Derived from the outbox rows: a bad index is rebuilt from them.
    StoreCheck {
        table: "outbox_terminal_index",
        check: |store| crate::outbox::audit_terminal_index(&store.database()).map_err(reason),
        repair: Some(crate::outbox::rebuild_terminal_index),
    },
    StoreCheck {
        table: "outbox_pending_routes",
        check: |store| crate::outbox::audit_pending_index(&store.database()).map_err(reason),
        repair: Some(crate::outbox::rebuild_pending_index),
    },
    // The records are authoritative; the usage rows and the processing and compaction indexes are
    // derived from them, checked here instead of rebuilt at every open, and rebuilt when they
    // disagree (R-STORE-3 phase 2). A record that does not decode fails the rebuild, and the
    // table stays Degraded.
    StoreCheck {
        table: "inbox",
        check: |store| crate::inbox::audit_inbox(&store.database()).map_err(reason),
        repair: Some(|store| {
            let mut write = store.database().begin_write()?;
            write.set_durability(redb::Durability::Immediate)?;
            crate::schema_init::rebuild_inbox_derived_rows_in_write(&write, false)?;
            write.commit()?;
            Ok(())
        }),
    },
    // Derived from the source log and its heads: the usage rows are rebuilt from them. A chain
    // that does not check out fails the rebuild, and the table stays Degraded.
    StoreCheck {
        table: "local_source_usage",
        check: |store| crate::source_log::audit_local_usage(&store.database()).map_err(reason),
        repair: Some(|store| {
            crate::source_log::rebuild_local_usage(&store.database()).map_err(|error| match error {
                crate::SourceStoreError::Store(error) => error,
                _ => StoreError::Corrupt("source usage rebuild failed"),
            })
        }),
    },
    // Local and derived: the count rows are rebuilt from the rows, a row that does not decode
    // is dropped (P-ACCOUNT-LOG AL2).
    StoreCheck {
        table: "local_packet_activity",
        check: |store| crate::local_packet_activity::audit(&store.database()).map_err(reason),
        repair: Some(|store| crate::local_packet_activity::rebuild_counts(&store.database())),
    },
    // A card that does not decode is dropped and its peer's next publication brings it back.
    StoreCheck {
        table: "hub_cards",
        check: |store| crate::hub_card::audit_hub_cards(&store.database()).map_err(reason),
        repair: Some(crate::hub_card::repair_hub_cards),
    },
    StoreCheck {
        table: "device_routes",
        check: |store| crate::device_route::audit_device_routes(&store.database()).map_err(reason),
        repair: Some(crate::device_route::repair_device_routes),
    },
    StoreCheck {
        table: "relationships",
        check: |store| crate::relationship::audit(&store.database()).map_err(reason),
        // Rebuilds only what the signed event rows derive (#43); the check runs again after.
        repair: Some(crate::relationship::rebuild_derived),
    },
    // Not repaired: a refresh marker is tied one to one to its peer frontier's fail-closed flag.
    // Dropping an unreadable marker would either clear that flag over unverified evidence or
    // leave the contact fail-closed with nothing left to clear it, so the rows stay for a fix.
    degraded("peer_governance_refresh", |store| {
        crate::peer_governance_refresh::audit(&store.database()).map_err(reason)
    }),
    // Not repaired: dropping a row of the block index would lift a block.
    degraded("account_blocks", |store| {
        crate::account_blocks::audit(&store.database()).map_err(reason)
    }),
    // Not repaired: dropping an interval would show what its peer wrote during that block.
    degraded("account_block_intervals", |store| {
        crate::account_blocks::audit_intervals(&store.database()).map_err(reason)
    }),
    // Checkpoints are derived: a bad one is dropped and the next read of the view rebuilds it.
    StoreCheck {
        table: "account_views",
        check: |store| crate::account_view::audit(&store.database()).map_err(reason),
        repair: Some(|store| crate::account_view::drop_invalid_checkpoints(&store.database())),
    },
];

fn reason(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn clear_tables(
    store: &Store,
    clear: impl FnOnce(&redb::WriteTransaction) -> Result<(), redb::TableError>,
) -> Result<(), StoreError> {
    let write = store.database().begin_write()?;
    clear(&write)?;
    write.commit()?;
    Ok(())
}

impl Store {
    /// Counts relationship repairs in this process, so a quarantined sync retries after one.
    pub fn relationship_repair_epoch(&self) -> u64 {
        self.store_health
            .relationship_repair_epoch
            .load(Ordering::Acquire)
    }

    pub(crate) fn note_relationship_index_repair(&self) {
        self.store_health
            .relationship_repair_epoch
            .fetch_add(1, Ordering::Release);
    }

    /// The tables the checks found wrong so far and the content storage
    /// budget, measured now.
    pub fn health(&self) -> Result<StoreHealthReport, PhysicalBlobStoreError> {
        let read = self.database().begin_read()?;
        let storage = budget::status_in_read(
            &read,
            self.storage_budget(),
            hub_core::time::unix_now_ms_saturating(),
            self.content_lease_now_ms(),
        )?;
        Ok(StoreHealthReport {
            tables: self.table_findings(),
            deferred_audits_done: self.store_health.deferred_done.load(Ordering::Acquire),
            storage,
        })
    }

    /// Runs the checks [`Store::open`] leaves for later, repairs what it may,
    /// holds the content to its storage budget, and returns every finding so
    /// far, those of the open included. Runs once per open; a later call only
    /// returns the findings, and a concurrent one waits for the first.
    pub fn run_deferred_audits(&self) -> Vec<StoreTableHealth> {
        self.run_deferred_audits_until(&AtomicBool::new(false))
    }

    /// [`Self::run_deferred_audits`], stopping between two checks once
    /// `cancel` is set: the application sets it when it closes, so the pass
    /// never holds the store open after the application is gone. A cancelled
    /// pass is not marked done.
    pub fn run_deferred_audits_until(&self, cancel: &AtomicBool) -> Vec<StoreTableHealth> {
        let _run = self
            .store_health
            .deferred_run
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !self.store_health.deferred_done.load(Ordering::Acquire) {
            #[cfg(test)]
            self.store_health
                .deferred_runs
                .fetch_add(1, Ordering::Relaxed);
            let audited = !self.full_audit_due()
                || self.run_checks(DEFERRED_AUDITS, Some(cancel)) && self.note_full_audit();
            if audited {
                if let Err(error) =
                    self.enforce_storage_budget(hub_core::time::unix_now_ms_saturating())
                {
                    self.note_table_health(
                        "physical_blob_records",
                        StoreTableState::Degraded,
                        format!("storage budget: {error}"),
                    );
                }
                self.store_health
                    .deferred_done
                    .store(true, Ordering::Release);
            }
        }
        self.table_findings()
    }

    /// Releases copies of other people's files, the least recently used
    /// first, until the content fits its storage budget. Own content is never
    /// released; the status says when it alone fills the budget. Scans every
    /// blob: for the pass after open, not for a write path.
    pub fn enforce_storage_budget(
        &self,
        now_ms: u64,
    ) -> Result<StorageBudgetStatus, PhysicalBlobStoreError> {
        let budget = self.storage_budget();
        let lease_now_ms = self.content_lease_now_ms();
        let status = {
            let read = self.database().begin_read()?;
            budget::status_in_read(&read, budget, now_ms, lease_now_ms)?
        };
        if status
            .own_bytes
            .saturating_add(status.cache_bytes)
            .saturating_add(status.pending_bytes)
            <= status.budget_bytes
        {
            return Ok(status);
        }
        let write = self.database().begin_write()?;
        let status = budget::enforce_in_write(&write, budget, now_ms, lease_now_ms, None)?;
        write.commit()?;
        Ok(status)
    }

    /// The budget step of a write that grows the held content by
    /// `incoming_bytes`: releases copies, never `keep`, when the content would
    /// exceed the budget. O(1) in the common case: with the free-space budget
    /// it scans only once the volume is down to its reserve, and then, as with
    /// the fallback budget, at most once a minute. The pass after open always
    /// scans. A new copy of someone else's file (`cache`) is refused while the
    /// volume is below its reserve; own content never is (R-STORE-6).
    /// Record the returned scan deadline with `note_budget_commit` only after this write commits.
    pub(crate) fn make_room_in_write(
        &self,
        write: &redb::WriteTransaction,
        incoming_bytes: u64,
        now_ms: u64,
        keep: Option<PhysicalBlobKey>,
        cache: bool,
    ) -> Result<Option<u64>, PhysicalBlobStoreError> {
        let budget = self.storage_budget();
        // Free space alone decides whether the disk is short: with room to spare no row needs
        // reading.
        let short = match budget {
            StorageBudget::FreeSpace(free) => {
                free.saturating_sub(incoming_bytes) < CONTENT_STORAGE_FREE_RESERVE_BYTES
            }
            StorageBudget::Fixed(_) => true,
        };
        if !short {
            return Ok(None);
        }
        if cache && matches!(budget, StorageBudget::FreeSpace(_)) {
            return Err(PhysicalBlobStoreError::StorageFull);
        }
        // Otherwise one scan a minute: a nearly full disk with nothing left to release must not
        // make every write read every blob.
        let lease_now_ms = self.content_lease_now_ms();
        let after = &self.store_health.budget_scan_after_ms;
        if lease_now_ms >= after.load(Ordering::Relaxed) {
            #[cfg(test)]
            self.store_health
                .budget_scans
                .fetch_add(1, Ordering::Relaxed);
            budget::enforce_in_write(write, budget, now_ms, lease_now_ms, keep)?;
            return Ok(Some(lease_now_ms.saturating_add(BUDGET_SCAN_INTERVAL_MS)));
        }
        Ok(None)
    }

    pub(crate) fn note_budget_commit(&self, after: Option<u64>) {
        if let Some(after) = after {
            self.store_health
                .budget_scan_after_ms
                .fetch_max(after, Ordering::Relaxed);
        }
    }

    // The refused insertion is already rolled back; reclamation must survive its failure.
    pub(crate) fn reclaim_refused_copy(
        &self,
        incoming_bytes: u64,
        now_ms: u64,
        keep: PhysicalBlobKey,
    ) -> Result<(), PhysicalBlobStoreError> {
        let write = self.database().begin_write()?;
        let after = self.make_room_in_write(&write, incoming_bytes, now_ms, Some(keep), false)?;
        write.commit()?;
        self.note_budget_commit(after);
        Ok(())
    }

    /// Runs the checks that the open no longer fails on.
    /// Whether the checks after open run in full now: after redb repaired the file (the store
    /// was not closed cleanly), on a store that never ran them or whose last pass left a table
    /// degraded, and once [`FULL_AUDIT_INTERVAL_MS`] passed since they last did. Any other launch skips them: a commit is atomic, so a clean
    /// store's derived rows only disagree after a bug, and each read skips a row it cannot decode.
    fn full_audit_due(&self) -> bool {
        if self.database_repaired() {
            return true;
        }
        let last = (|| {
            let read = self.database().begin_read()?;
            let table = read.open_table(schema::STORE_AUDIT_STATE)?;
            Ok::<_, StoreError>(table.get(FULL_AUDIT_KEY)?.map(|value| value.value()))
        })();
        let now = hub_core::time::unix_now_ms_saturating();
        match last {
            Ok(Some(last)) => now < last || now - last >= FULL_AUDIT_INTERVAL_MS,
            Ok(None) | Err(_) => true,
        }
    }

    /// Records a finished full pass that left no table degraded; one that did runs again at the
    /// next launch, so its findings are reported again (a repair that did not help is not run
    /// again: each records that itself). `true` also when the record fails.
    fn note_full_audit(&self) -> bool {
        if self
            .table_findings()
            .iter()
            .any(|finding| finding.state == StoreTableState::Degraded)
        {
            return true;
        }
        let written = (|| {
            let write = self.database().begin_write()?;
            write
                .open_table(schema::STORE_AUDIT_STATE)?
                .insert(FULL_AUDIT_KEY, hub_core::time::unix_now_ms_saturating())?;
            write.commit()?;
            Ok::<_, StoreError>(())
        })();
        if let Err(error) = written {
            self.note_table_health(
                "store_audit_state",
                StoreTableState::Degraded,
                error.to_string(),
            );
        }
        true
    }

    pub(crate) fn run_open_checks(&self) {
        self.run_checks(OPEN_CHECKS, None);
    }

    /// Records a finding for [`Self::health`]; the application logs it.
    pub(crate) fn note_table_health(
        &self,
        table: &'static str,
        state: StoreTableState,
        reason: String,
    ) {
        self.store_health
            .tables
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(StoreTableHealth {
                table,
                state,
                reason,
            });
    }

    pub(crate) fn storage_budget(&self) -> StorageBudget {
        #[cfg(test)]
        if let Some(budget) = *self
            .store_health
            .budget_override
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            return budget;
        }
        volume_space(self.data_dir()).map_or(
            StorageBudget::Fixed(DEFAULT_CONTENT_STORAGE_BUDGET_BYTES),
            |space| StorageBudget::FreeSpace(space.free_bytes),
        )
    }

    /// The free and total bytes of the data folder's volume, `None` when the
    /// platform does not say.
    pub fn data_volume_space(&self) -> Option<VolumeSpace> {
        volume_space(self.data_dir())
    }

    /// Replaces the budget for a test and lets the next write scan at once.
    #[cfg(test)]
    pub(crate) fn set_storage_budget(&self, budget: StorageBudget) {
        *self
            .store_health
            .budget_override
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(budget);
        self.store_health
            .budget_scan_after_ms
            .store(0, Ordering::Relaxed);
    }

    /// The state the checks last reported for `table`, if any.
    #[cfg(test)]
    pub(crate) fn table_state(&self, table: &str) -> Option<StoreTableState> {
        self.table_findings()
            .into_iter()
            .rev()
            .find(|entry| entry.table == table)
            .map(|entry| entry.state)
    }

    pub(crate) fn table_findings(&self) -> Vec<StoreTableHealth> {
        self.store_health
            .tables
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Runs `checks` in order; `false` when `cancel` stopped them early.
    fn run_checks(&self, checks: &[StoreCheck], cancel: Option<&AtomicBool>) -> bool {
        for check in checks {
            if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
                return false;
            }
            self.run_check(check);
        }
        true
    }

    fn run_check(&self, check: &StoreCheck) {
        let Err(failure) = (check.check)(self) else {
            return;
        };
        let Some(repair) = check.repair else {
            self.note_table_health(check.table, StoreTableState::Degraded, failure);
            return;
        };
        match repair(self)
            .map_err(reason)
            .and_then(|()| (check.check)(self))
        {
            Ok(()) => self.note_table_health(check.table, StoreTableState::Repaired, failure),
            Err(still) => self.note_table_health(
                check.table,
                StoreTableState::Degraded,
                format!("{failure}; repair failed: {still}"),
            ),
        }
    }
}

#[cfg(windows)]
fn volume_space(path: &Path) -> Option<VolumeSpace> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};

    let path = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut free = 0_u64;
    let mut total = 0_u64;
    // SAFETY: `path` is NUL-terminated and outlives the call; `free` and
    // `total` are valid places for the two values asked for.
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(path.as_ptr()),
            Some(std::ptr::addr_of_mut!(free)),
            Some(std::ptr::addr_of_mut!(total)),
            None,
        )
    }
    .ok()?;
    Some(VolumeSpace {
        free_bytes: free,
        total_bytes: total,
    })
}

#[cfg(unix)]
fn volume_space(path: &Path) -> Option<VolumeSpace> {
    use std::os::unix::ffi::OsStrExt;

    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `stat` is valid for one write.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: `statvfs` succeeded, so it filled `stat`.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::useless_conversion)]
    let block = u64::from(stat.f_frsize);
    #[allow(clippy::useless_conversion)]
    let space = VolumeSpace {
        free_bytes: u64::from(stat.f_bavail).saturating_mul(block),
        total_bytes: u64::from(stat.f_blocks).saturating_mul(block),
    };
    Some(space)
}

#[cfg(not(any(windows, unix)))]
fn volume_space(_: &Path) -> Option<VolumeSpace> {
    None
}

#[cfg(test)]
mod tests;

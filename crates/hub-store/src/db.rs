use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use hub_core::time::elapsed::{ElapsedCounter, Sample};

use crate::{
    DataDir, StoreResult, data_dir::InstanceLock, room_scoped_admission::RelayedDurability,
    schema_init,
};

const DATABASE_FILE: &str = "hub.redb";
/// The outbox queue clock's file and context ([`Store::queue_clock`]).
const QUEUE_CLOCK_FILE: &str = "queue-clock";
const QUEUE_CLOCK_CONTEXT: &str = "hub.outbox-queue-clock.v1";
/// The most one reading of the outbox queue clock moves past the monotonic time that passed: a
/// long sleep, or a long time closed, counts a day at a time. Bound class: per-reading credit;
/// time frees it.
///
/// bound: object -- one reading's step; time frees it.
const QUEUE_CLOCK_MAX_STEP_MS: u64 = 24 * 60 * 60 * 1_000;

pub struct Store {
    data_dir: DataDir,
    /// The folder's data-at-rest key (ADR 0067), for the files beside the database.
    data_key: hub_crypto::DataAtRestKey,
    /// The redb database, opened again in place after an I/O error (SW-16,
    /// see [`crate::database_handle`]).
    database: crate::database_handle::DatabaseHandle,
    /// The newest database generation whose reopen this store has handled
    /// (see [`Self::database`]); the mutex orders the handling itself, the
    /// atomic lets every later call see it is done without locking.
    handled_generation: AtomicU64,
    reopen_handling: Mutex<u64>,
    pub(crate) vault_guard: Mutex<()>,
    /// Test-only: the vault payloads this store unlocked (see
    /// [`crate::vault::VaultOpenCounts`]).
    #[cfg(feature = "test-support")]
    pub(crate) vault_opens: crate::vault::VaultOpenCounts,
    pub(crate) report_maintenance:
        Mutex<std::collections::BTreeMap<Option<hub_core::ids::RoomId>, u64>>,
    #[cfg(test)]
    pub(crate) report_room_scans: AtomicU64,
    #[cfg(test)]
    pub(crate) report_global_scans: AtomicU64,
    pub(crate) account_backup_guard: Mutex<()>,
    /// Local restore capabilities cannot cross a store open/restart.
    pub(crate) restore_activation_owner: std::sync::Arc<()>,
    /// The restored-history audit completed last (see `identity_init::marker`).
    pub(crate) restored_history_audit:
        Mutex<Option<crate::identity_init::marker::RestoredHistoryAudit>>,
    /// Test-only: how many restored-history audits ran.
    #[cfg(test)]
    pub(crate) restored_history_audits: AtomicU64,
    pub(crate) mirror_source_observer:
        Mutex<Option<std::sync::Weak<crate::mirror_source_changes::MirrorSourceObserver>>>,
    pub(crate) account_view_publications:
        Mutex<crate::account_view::publication_receipt::PublicationRegistry>,
    /// H8: each peer's validated governance context while its evidence is unchanged.
    pub(crate) peer_context_cache: crate::PeerContextCache,
    /// M19 3.1: each relationship pair's reduced view while its inputs are unchanged.
    pub(crate) pair_view_cache: crate::account_view::PairViewCache,
    /// M19 3.3: each relationship pair's request verdicts from its last reduction.
    pub(crate) request_verdict_cache: crate::account_view::RequestVerdictCache,
    /// P-2: the published header, per-peer rows and state, per account.
    pub(crate) account_view_fold: crate::account_view::AccountViewFold,
    pub(crate) pairing_publications:
        Mutex<std::collections::BTreeSet<hub_core::ids::PairingSessionId>>,
    /// ADR 0055 plan slice PB-B: which relayed admissions have not reached
    /// the disk yet, and who flushes them (see
    /// [`Self::flush_relayed_admissions`]).
    pub(crate) relayed_durability: RelayedDurability,
    /// The delivery watermark raises held until the relayed flusher writes
    /// them (see `room_scoped_delivery`).
    pub(crate) room_scoped_delivery_buffer: crate::room_scoped_delivery::DeliveryBuffer,
    /// The local diagnostics held until they are written (see
    /// `local_diagnostics`).
    pub(crate) local_diagnostic_buffer: crate::local_diagnostics::DiagnosticBuffer,
    /// What the checks after open found, and the storage budget's test
    /// override (see [`crate::store_health`]).
    pub(crate) store_health: crate::store_health::StoreHealth,
    pub(crate) content_resource_policy_cache:
        crate::content_resource_policy::ContentResourcePolicyCache,
    /// The account-view evidence revision's test oracle: per account, the revision of its last
    /// published checkpoint and the full evidence token then (see `account_view`).
    #[cfg(test)]
    pub(crate) account_evidence_oracle:
        Mutex<std::collections::BTreeMap<hub_core::ids::AccountId, (u64, [u8; 32])>>,
    content_lease_clock: Instant,
    /// The outbox queue clock (never-brick R4, [`Self::queue_clock`]).
    queue_clock: ElapsedCounter,
    /// The earliest time a stored last-seen row can expire (see `room_scoped_last_seen`):
    /// 0 until the first prune of this process reads the table.
    pub(crate) room_scoped_last_seen_expiry: AtomicU64,
    /// One lock per outbox sender: its enqueues run one at a time (see `outbox`).
    outbox_sender_locks: Mutex<Vec<(crate::SenderSelector, std::sync::Arc<Mutex<()>>)>>,
    _lock: InstanceLock,
}

impl Store {
    /// The clock outbox queue times are recorded and measured with (never-brick R4): the time
    /// this device counted, kept across restarts beside the database ([`ElapsedCounter`]). A
    /// message's own stamp is never used for that: a wrong clock may have put it far back or far
    /// ahead. A wall clock set back moves this clock by the monotonic time alone, one set forward
    /// moves it at most a day a reading, and the time the app was closed
    /// counts up to the same step, so one jump can never make a fresh delivery look a month old.
    /// The give-up sweep moves it on ([`ElapsedCounter::advance`] writes its file); an enqueue
    /// records its total as of then.
    #[must_use]
    pub fn queue_clock(&self) -> &ElapsedCounter {
        &self.queue_clock
    }
}

impl Store {
    /// The folder's data-at-rest key (ADR 0067).
    pub fn data_key(&self) -> &hub_crypto::DataAtRestKey {
        &self.data_key
    }

    /// P-2: the process-local account-view fold, patched by every row publication.
    pub fn account_view_fold(&self) -> &crate::account_view::AccountViewFold {
        &self.account_view_fold
    }

    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        Self::open_with_compaction(data_dir, None)
    }

    /// Startup only; the observer runs synchronously before the store is shared.
    ///
    /// HUNT-sync-5: redb panics on some damaged files (an allocator bitmap read out of range)
    /// instead of reporting them; such a panic during the open is the file's damage, so it
    /// fails as [`crate::StoreError::Corrupt`] and the startup screen offers Start fresh.
    pub fn open_with_compaction(
        data_dir: Option<&Path>,
        progress: Option<&dyn Fn(bool)>,
    ) -> StoreResult<Self> {
        let data_dir = DataDir::resolve(data_dir)?;
        let instance_lock = data_dir.lock()?;
        let path = data_dir.path().join(DATABASE_FILE);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let database = crate::database_handle::DatabaseHandle::open(path, progress)?;
            Self::finish_open(data_dir, database, instance_lock)
        }))
        .unwrap_or(Err(crate::StoreError::Corrupt(
            "the database panicked while it opened",
        )))
    }

    /// Test-only: [`Self::open`], every database write failing as on a full
    /// disk while `write_fault` is on.
    #[cfg(test)]
    pub(crate) fn open_with_write_fault(
        data_dir: &Path,
        write_fault: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> StoreResult<Self> {
        Self::open_with_compaction_fault(data_dir, None, write_fault)
    }

    #[cfg(test)]
    pub(crate) fn open_with_compaction_fault(
        data_dir: &Path,
        progress: Option<&dyn Fn(bool)>,
        write_fault: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> StoreResult<Self> {
        let data_dir = DataDir::resolve(Some(data_dir))?;
        let instance_lock = data_dir.lock()?;
        let database = crate::database_handle::DatabaseHandle::open_with_write_fault(
            data_dir.path().join(DATABASE_FILE),
            progress,
            write_fault,
        )?;
        Self::finish_open(data_dir, database, instance_lock)
    }

    /// Fails only on identity and key material (R-STORE-3). Every other table
    /// is checked by [`crate::store_health`]: bounded checks and recoveries
    /// here, reported and never fatal, the rest by
    /// [`Self::run_deferred_audits`] after the open.
    fn finish_open(
        data_dir: DataDir,
        database: crate::database_handle::DatabaseHandle,
        instance_lock: InstanceLock,
    ) -> StoreResult<Self> {
        let data_key = crate::data_key::for_data_dir(data_dir.path())?;
        let queue_clock = ElapsedCounter::open(
            data_dir.path().join(QUEUE_CLOCK_FILE),
            QUEUE_CLOCK_CONTEXT,
            QUEUE_CLOCK_MAX_STEP_MS,
            Sample::now(),
            None,
        );
        let store = Self {
            data_key,
            data_dir,
            database,
            handled_generation: AtomicU64::new(0),
            reopen_handling: Mutex::new(0),
            vault_guard: Mutex::new(()),
            #[cfg(feature = "test-support")]
            vault_opens: Default::default(),
            report_maintenance: Mutex::new(Default::default()),
            #[cfg(test)]
            report_room_scans: AtomicU64::new(0),
            #[cfg(test)]
            report_global_scans: AtomicU64::new(0),
            account_backup_guard: Mutex::new(()),
            restore_activation_owner: std::sync::Arc::new(()),
            restored_history_audit: Mutex::new(None),
            #[cfg(test)]
            restored_history_audits: AtomicU64::new(0),
            mirror_source_observer: Mutex::new(None),
            account_view_publications: Mutex::new(Default::default()),
            peer_context_cache: crate::PeerContextCache::default(),
            pair_view_cache: crate::account_view::PairViewCache::default(),
            request_verdict_cache: crate::account_view::RequestVerdictCache::default(),
            account_view_fold: crate::account_view::AccountViewFold::default(),
            pairing_publications: Mutex::new(std::collections::BTreeSet::new()),
            relayed_durability: RelayedDurability::default(),
            room_scoped_delivery_buffer: Default::default(),
            local_diagnostic_buffer: Default::default(),
            store_health: crate::store_health::StoreHealth::default(),
            content_resource_policy_cache: Default::default(),
            #[cfg(test)]
            account_evidence_oracle: Mutex::new(std::collections::BTreeMap::new()),
            content_lease_clock: Instant::now(),
            queue_clock,
            room_scoped_last_seen_expiry: AtomicU64::new(0),
            outbox_sender_locks: Mutex::new(Vec::new()),
            _lock: instance_lock,
        };
        // The queue clock never starts below a stamp the outbox already carries (a lost or
        // damaged clock file would otherwise reset every queued delivery's age).
        match crate::outbox::newest_queued_at_ms(&store) {
            Ok(Some(newest)) => store.queue_clock.raise_total_to(newest),
            Ok(None) => {}
            Err(error) => tracing::warn!(?error, "the outbox queue stamps could not be read"),
        }
        // Identity and key material: without them the account cannot exist, so these stay fatal.
        crate::identity_init::recover_pending(&store)?;
        crate::account_restore::recover_pending(&store)?;
        crate::identity_init::marker::audit(&store)?;
        crate::account_backup::reconcile(&store)?;
        store.run_open_checks();
        store.recover_process_leases();
        Ok(store)
    }

    /// The lock that runs one outbox enqueue of `sender` at a time. A process has a handful of
    /// local senders, so the list stays short.
    pub(crate) fn outbox_sender_lock(
        &self,
        sender: crate::SenderSelector,
    ) -> std::sync::Arc<Mutex<()>> {
        let mut locks = self
            .outbox_sender_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, lock)) = locks.iter().find(|(known, _)| *known == sender) {
            return std::sync::Arc::clone(lock);
        }
        let lock = std::sync::Arc::new(Mutex::new(()));
        locks.push((sender, std::sync::Arc::clone(&lock)));
        lock
    }

    #[must_use]
    pub fn data_dir(&self) -> &Path {
        self.data_dir.path()
    }

    #[must_use]
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.path().join(DATABASE_FILE)
    }

    pub fn schema_version(&self) -> StoreResult<u64> {
        schema_init::read_version(&self.database())
    }

    #[must_use]
    pub const fn supported_schema_version() -> u64 {
        schema_init::CURRENT_SCHEMA_VERSION
    }

    #[must_use]
    pub fn vault(&self) -> crate::VaultRepository<'_> {
        crate::VaultRepository::new(self)
    }

    pub fn webxdc_storage(&self) -> crate::WebxdcStorageRepository<'_> {
        crate::WebxdcStorageRepository::new(self)
    }

    #[must_use]
    pub fn webxdc_state(&self) -> crate::WebxdcStateRepository<'_> {
        crate::WebxdcStateRepository::new(self)
    }

    #[must_use]
    pub fn account_backup(&self) -> crate::AccountBackupRepository<'_> {
        crate::AccountBackupRepository::new(self)
    }

    #[must_use]
    pub fn local_sources(&self) -> crate::LocalSourceRepository<'_> {
        crate::LocalSourceRepository::new(self)
    }

    #[must_use]
    pub fn governance(&self) -> crate::GovernanceRepository<'_> {
        crate::GovernanceRepository::new(self)
    }

    #[must_use]
    pub fn manifests(&self) -> crate::ManifestRepository<'_> {
        crate::ManifestRepository::new(self)
    }

    #[must_use]
    pub fn hub_cards(&self) -> crate::HubCardRepository<'_> {
        crate::HubCardRepository::new(self)
    }

    #[must_use]
    pub fn device_routes(&self) -> crate::DeviceRouteRepository<'_> {
        crate::DeviceRouteRepository::new(self)
    }

    #[must_use]
    pub fn peer_destinations(&self) -> crate::PeerDestinationRepository<'_> {
        crate::PeerDestinationRepository::new(self)
    }

    #[must_use]
    pub fn documents(&self) -> crate::DocumentRepository<'_> {
        crate::DocumentRepository::new(self)
    }

    #[must_use]
    pub fn document_recovery(&self) -> crate::DocumentRecoveryRepository<'_> {
        crate::DocumentRecoveryRepository::new(self)
    }

    #[must_use]
    pub fn peer_governance(&self) -> crate::PeerGovernanceRepository<'_> {
        crate::PeerGovernanceRepository::new(self)
    }

    #[must_use]
    pub fn peer_governance_refresh(&self) -> crate::PeerGovernanceRefreshRepository<'_> {
        crate::PeerGovernanceRefreshRepository::new(self)
    }

    #[must_use]
    pub fn relationships(&self) -> crate::RelationshipRepository<'_> {
        crate::RelationshipRepository::new(self)
    }

    #[must_use]
    pub fn account_views(&self) -> crate::AccountViewRepository<'_> {
        crate::AccountViewRepository::new(self)
    }

    #[must_use]
    pub fn local_diagnostics(&self) -> crate::LocalDiagnosticRepository<'_> {
        crate::LocalDiagnosticRepository::new(self)
    }

    #[must_use]
    pub fn profile_cache(&self) -> crate::ProfileCacheRepository<'_> {
        crate::ProfileCacheRepository::new(self)
    }

    #[must_use]
    pub fn packet_activity(&self) -> crate::PacketActivityRepository<'_> {
        crate::PacketActivityRepository::new(self)
    }

    #[must_use]
    pub fn inbox(&self) -> crate::InboxRepository<'_> {
        crate::InboxRepository::new(self)
    }

    #[must_use]
    pub fn outbox(&self) -> crate::OutboxRepository<'_> {
        crate::OutboxRepository::new(self)
    }

    #[must_use]
    pub fn message_archive(&self) -> crate::MessageArchiveRepository<'_> {
        crate::MessageArchiveRepository::new(self)
    }

    #[must_use]
    pub fn pairing_bootstraps(&self) -> crate::PairingBootstrapRepository<'_> {
        crate::PairingBootstrapRepository::new(self)
    }

    #[must_use]
    pub fn pairing_catch_up(&self) -> crate::PairingCatchUpRepository<'_> {
        crate::PairingCatchUpRepository::new(self)
    }

    #[must_use]
    pub fn content_pins(&self) -> crate::ContentPinRepository<'_> {
        crate::ContentPinRepository::new(self)
    }

    #[must_use]
    pub fn content_gc(&self) -> crate::ContentGcRepository<'_> {
        crate::ContentGcRepository::new(self)
    }

    #[must_use]
    pub fn physical_blobs(&self) -> crate::PhysicalBlobRepository<'_> {
        crate::PhysicalBlobRepository::new(self)
    }

    #[must_use]
    pub fn audio_sessions(&self) -> crate::AudioSessionRepository<'_> {
        crate::AudioSessionRepository::new(self)
    }

    /// The database to use now, never waiting for a reopen (see
    /// [`crate::database_handle`]); a caller holds its generation for as long
    /// as it keeps the reference. The first call that gets a generation
    /// opened again after an I/O error handles the reopen before any caller
    /// uses it ([`Self::forget_what_a_reopen_lost`]); callers that come
    /// meanwhile wait for that.
    /// Whether redb repaired the file at an open of this store.
    pub(crate) fn database_repaired(&self) -> bool {
        self.database.repaired()
    }

    pub(crate) fn database(&self) -> crate::database_handle::DatabaseRef<'_> {
        let database = self.database.get();
        let generation = database.generation();
        if generation > self.handled_generation.load(Ordering::Acquire) {
            self.forget_what_a_reopen_lost(generation);
        }
        database
    }

    /// The generation of the database this store uses now (SW-16): 0 as it
    /// opened, one more each time it opened the database again in place
    /// after an I/O error, reading the file as the last durable commit left
    /// it. By the time this returns, the store forgot what it kept in memory
    /// of the commits an earlier generation lost
    /// ([`Self::forget_what_a_reopen_lost`]); a caller that keeps in memory
    /// what it read of an earlier generation reads it again. The same number
    /// as [`crate::RelayedCommitCounts::epoch`].
    #[must_use]
    pub fn database_generation(&self) -> u64 {
        self.database().generation()
    }

    /// SW-16 (review HIGH-1): the database was opened again in place as
    /// `generation`, from the file as the last durable commit left it, so
    /// every `Durability::None` commit since then is gone. What this store
    /// keeps in memory of them goes too, before anyone reads or writes the
    /// new generation: the relayed commits' epoch moves on, so no evidence
    /// stamped before counts on disk ever (`RelayedCommitCounts::epoch`),
    /// the closure cache is emptied, and the relayed flusher is woken to
    /// flush what the new generation holds and wake the writers that wait on
    /// it.
    #[cold]
    fn forget_what_a_reopen_lost(&self, generation: u64) {
        let waker = {
            let mut handled = self
                .reopen_handling
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if *handled >= generation {
                return;
            }
            let waker = self.relayed_durability.reopened(generation);
            *handled = generation;
            self.handled_generation.store(generation, Ordering::Release);
            waker
        };
        if let Some(waker) = waker {
            waker();
        }
    }

    /// Test-only: the database handle itself.
    #[cfg(test)]
    pub(crate) fn database_handle(&self) -> &crate::database_handle::DatabaseHandle {
        &self.database
    }

    /// How many times the database was opened again in place after an I/O
    /// error (a full disk, say) since the store opened (SW-16).
    #[must_use]
    pub fn database_reopens(&self) -> u64 {
        self.database.reopens()
    }

    /// Test support: every database write fails as on a full disk while
    /// `full`, so a test can make the store open its database again in place
    /// (SW-16).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_disk_full_for_test(&self, full: bool) {
        self.database.set_write_fault(full);
    }

    /// Why the last attempt to open the database again failed, while none
    /// has succeeded since (the disk may still be full).
    #[must_use]
    pub fn database_reopen_error(&self) -> Option<String> {
        self.database.last_reopen_error()
    }

    /// Test support: takes the store's one writer, says so on `held`, and keeps it until
    /// `release` yields or closes, or 30 s pass -- as a long write would -- for tests of what
    /// waits on the writer. Writes nothing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_writer_until(
        &self,
        held: &std::sync::mpsc::Sender<()>,
        release: &std::sync::mpsc::Receiver<()>,
    ) -> StoreResult<()> {
        let write = self.database().begin_write()?;
        let _ = held.send(());
        let _ = release.recv_timeout(std::time::Duration::from_secs(30));
        write.abort()?;
        Ok(())
    }

    /// The leases are the previous process's, so all go. A lease row that
    /// does not decode is dropped with them and reported repaired; a failure
    /// is reported degraded, never fatal.
    fn recover_process_leases(&self) {
        let now_ms = hub_core::time::unix_now_ms_saturating();
        let content = crate::pins::persistence::recover_process_leases(&self.database(), now_ms)
            .map_err(|error| error.to_string());
        let physical = crate::physical_blobs::gc::recover_process_leases(&self.database(), now_ms)
            .map_err(|error| error.to_string());
        let recoveries = [
            ("content_leases", content),
            ("physical_blob_leases", physical),
        ];
        for (table, recovered) in recoveries {
            match recovered {
                Ok(0) => {}
                Ok(dropped) => self.note_table_health(
                    table,
                    crate::StoreTableState::Repaired,
                    format!("dropped {dropped} unreadable leases"),
                ),
                Err(reason) => {
                    self.note_table_health(table, crate::StoreTableState::Degraded, reason);
                }
            }
        }
    }

    pub(crate) fn content_lease_now_ms(&self) -> u64 {
        u64::try_from(self.content_lease_clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// A clean close writes what the store holds in memory for the disk: the local diagnostics and
/// the delivery watermarks held, and every commit that did not wait for the disk (redb's own close
/// commits those with quick repair too). A failure is logged; what it kept is what a crash loses.
impl Drop for Store {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        if let Err(error) = self.flush_local_diagnostics() {
            tracing::warn!(%error, "store close: writing the local diagnostics held failed");
        }
        if let Err(error) = self.flush_relayed_admissions() {
            tracing::warn!(%error, "store close: writing what waits for the disk failed");
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static DURABLE_WRITES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static DURABLE_COMMITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many durable writes began since the last call, for tests that bound commits.
#[cfg(any(test, feature = "test-support"))]
pub fn take_durable_writes_for_test() -> u64 {
    DURABLE_WRITES.with(|count| count.replace(0))
}

/// How many marked durable commits finished since the last call, for tests that skip no-ops.
#[cfg(any(test, feature = "test-support"))]
pub fn take_durable_commits_for_test() -> u64 {
    DURABLE_COMMITS.with(|count| count.replace(0))
}

pub(crate) fn note_durable_commit() {
    #[cfg(any(test, feature = "test-support"))]
    DURABLE_COMMITS.with(|count| count.set(count.get() + 1));
}

/// A write transaction on disk before its commit returns, with every commit before it
/// (two-phase, quick repair): the one setup every durable store write uses. The bot swarm's
/// write churn (`swarm_hooks`) counts it at its caller.
#[cfg_attr(feature = "swarm-hooks", track_caller)]
pub(crate) fn durable_write(database: &redb::Database) -> StoreResult<redb::WriteTransaction> {
    #[cfg(any(test, feature = "test-support"))]
    DURABLE_WRITES.with(|count| count.set(count.get() + 1));
    #[cfg(feature = "swarm-hooks")]
    let site = std::panic::Location::caller();
    let mut write = database.begin_write()?;
    #[cfg(feature = "swarm-hooks")]
    crate::swarm_hooks::write_began(site);
    write.set_durability(redb::Durability::Immediate)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(write)
}

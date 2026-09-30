use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use crate::{
    DataDir, StoreError, StoreResult,
    data_dir::InstanceLock,
    room_scoped_admission::{RelayedDurability, RoomScopedClosureCache},
    schema_init,
};

const DATABASE_FILE: &str = "hub.redb";

pub struct Store {
    data_dir: DataDir,
    database: redb::Database,
    pub(crate) vault_guard: Mutex<()>,
    pub(crate) account_backup_guard: Mutex<()>,
    pub(crate) pairing_publications:
        Mutex<std::collections::BTreeSet<hub_core::ids::PairingSessionId>>,
    /// ADR 0055, plan slice S28a: the per-`(scope, generation)` cache of
    /// decoded admitted operations behind
    /// [`Self::room_scoped_admission_operations`]. A plain `Mutex`, like
    /// every other cross-thread guard on this struct, not `RwLock`: every
    /// access either reads a small owned snapshot or writes one back, never
    /// holding the guard across redb I/O (see that method), so there is no
    /// read-heavy section a `RwLock` would help.
    pub(crate) room_scoped_closure_cache: Mutex<RoomScopedClosureCache>,
    /// Test-only observable for that same cache: counts durable operation
    /// rows decoded by its delta walk, so a test can prove a cache hit
    /// touches no row and a delta decodes only the operations it must.
    /// Never read outside `room_scoped_admission`'s own `#[cfg(test)]`
    /// tests; an `AtomicU64` rather than a field on the cache itself because
    /// the decode it counts happens outside the cache's own lock.
    #[cfg(test)]
    pub(crate) room_scoped_closure_rows_decoded: std::sync::atomic::AtomicU64,
    /// ADR 0055 plan slice PB-B: which relayed admissions have not reached
    /// the disk yet, and who flushes them (see
    /// [`Self::flush_relayed_admissions`]).
    pub(crate) relayed_durability: RelayedDurability,
    content_lease_clock: Instant,
    _lock: InstanceLock,
}

impl Store {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        let data_dir = DataDir::resolve(data_dir)?;
        let instance_lock = data_dir.lock()?;
        let database = open_database(&data_dir)?;
        Self::finish_open(data_dir, database, instance_lock)
    }

    fn finish_open(
        data_dir: DataDir,
        database: redb::Database,
        instance_lock: InstanceLock,
    ) -> StoreResult<Self> {
        let store = Self {
            data_dir,
            database,
            vault_guard: Mutex::new(()),
            account_backup_guard: Mutex::new(()),
            pairing_publications: Mutex::new(std::collections::BTreeSet::new()),
            room_scoped_closure_cache: Mutex::new(RoomScopedClosureCache::default()),
            #[cfg(test)]
            room_scoped_closure_rows_decoded: std::sync::atomic::AtomicU64::new(0),
            relayed_durability: RelayedDurability::default(),
            content_lease_clock: Instant::now(),
            _lock: instance_lock,
        };
        crate::identity_init::recover_pending(&store)?;
        crate::identity_init::marker::audit(&store)?;
        crate::account_backup::reconcile(&store)?;
        crate::device_route::bootstrap_device_route_state(&store.database)?;
        crate::manifest::audit_trusted(&store.database)?;
        crate::manifest::audit_candidates(&store.database)?;
        crate::pairing_bootstrap::state::audit(&store.database)?;
        crate::pairing_bootstrap::audit_pairing_bootstraps(&store.database)?;
        crate::pairing_catch_up::audit_pairing_catch_up(&store.database)?;
        crate::relationship::audit(&store.database)?;
        crate::account_view::audit(&store.database)?;
        crate::activity_retention::audit(&store.database)?;
        crate::local_diagnostics::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("local diagnostic audit failed"))?;
        crate::profile_cache::audit(&store)?;
        crate::peer_governance::audit(&store.database)?;
        crate::peer_governance_refresh::audit(&store.database)?;
        crate::governance::audit(&store.database)?;
        crate::room_support_staging::audit(&store.database)?;
        crate::documents::audit_documents(&store.database)?;
        crate::document_recovery::audit(&store.database)?;
        crate::outbox::audit_packet_evidence(&store.database)?;
        crate::outbox::audit_delivery_history(&store.database)
            .map_err(|_| StoreError::Corrupt("outbox delivery history audit failed"))?;
        crate::inbox::audit_inbox(&store.database)?;
        crate::mailbox_terminal::audit(&store.database)?;
        crate::mailbox_receipt_obligation::audit(&store.database)?;
        crate::hub_card::audit_hub_cards(&store.database)?;
        crate::device_route::audit_device_routes(&store.database)?;
        crate::hub_card::local_route::recover_stale_transport_routes(&store.database)?;
        crate::hub_card::local_route::audit(&store.database)?;
        crate::content_meta::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("content transfer audit failed"))?;
        crate::pins::persistence::recover_process_leases(&store.database, unix_now_ms())
            .map_err(|_| StoreError::Corrupt("content lease recovery failed"))?;
        crate::pins::persistence::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("content pin audit failed"))?;
        crate::physical_blobs::gc::recover_process_leases(&store.database, unix_now_ms())
            .map_err(|_| StoreError::Corrupt("physical blob lease recovery failed"))?;
        crate::physical_blobs::gc::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("physical blob audit failed"))?;
        crate::content_resource_policy::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("content resource policy audit failed"))?;
        match crate::content_provider_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::ContentProviderStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("content provider audit failed")),
        }
        match crate::stream_session::audit(&store.database) {
            Ok(()) => {}
            Err(crate::StreamSessionStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("stream session audit failed")),
        }
        match crate::audio_session::audit(&store.database) {
            Ok(()) => {}
            Err(crate::AudioSessionStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("audio session audit failed")),
        }
        match crate::stream_resume::audit(&store.database) {
            Ok(()) => {}
            Err(crate::StreamResumeStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("stream resume audit failed")),
        }
        match crate::stream_resume_ticket::audit(&store.database) {
            Ok(()) => {}
            Err(crate::StreamResumeTicketStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("stream resume ticket audit failed")),
        }
        crate::message_archive::audit(&store.database)?;
        crate::room_scoped_read_marker::audit(&store.database)?;
        crate::room_scoped_last_seen::audit(&store.database)?;
        crate::room_scoped_room_origin::audit(&store.database)?;
        // Cached cards an older version stored in a shape this one no longer reads are dropped
        // before the audit, so an update never keeps the store from opening.
        crate::room_scoped_member_profile::drop_undecodable(&store.database)?;
        crate::room_scoped_member_profile::audit(&store.database)?;
        crate::profile_card_publication::audit(&store.database)?;
        crate::room_scoped_delivery::audit(&store.database)?;
        crate::room_scoped_join_request::audit(&store.database)?;
        crate::room_scoped_mailbox_intake::audit(&store.database)?;
        crate::room_scoped_mailbox_fanout::recover(&store.database)?;
        Ok(store)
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
        schema_init::read_version(&self.database)
    }

    #[must_use]
    pub const fn supported_schema_version() -> u64 {
        schema_init::CURRENT_SCHEMA_VERSION
    }

    #[must_use]
    pub fn vault(&self) -> crate::VaultRepository<'_> {
        crate::VaultRepository::new(self)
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
    pub fn activity_publications(&self) -> crate::ActivityPublicationRepository<'_> {
        crate::ActivityPublicationRepository::new(self)
    }

    #[must_use]
    pub fn activity_retention(&self) -> crate::ActivityRetentionRepository<'_> {
        crate::ActivityRetentionRepository::new(self)
    }

    #[must_use]
    pub fn inbox(&self) -> crate::InboxRepository<'_> {
        crate::InboxRepository::new(self)
    }

    #[must_use]
    pub fn mailbox_terminal(&self) -> crate::MailboxTerminalRepository<'_> {
        crate::MailboxTerminalRepository::new(self)
    }

    #[must_use]
    pub fn mailbox_receipt_obligations(&self) -> crate::MailboxReceiptObligationRepository<'_> {
        crate::MailboxReceiptObligationRepository::new(self)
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
    pub fn content_transfers(&self) -> crate::ContentTransferRepository<'_> {
        crate::ContentTransferRepository::new(self)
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
    pub fn content_providers(&self) -> crate::ContentProviderRepository<'_> {
        crate::ContentProviderRepository::new(self)
    }

    #[must_use]
    pub fn stream_sessions(&self) -> crate::StreamSessionRepository<'_> {
        crate::StreamSessionRepository::new(self)
    }

    #[must_use]
    pub fn audio_sessions(&self) -> crate::AudioSessionRepository<'_> {
        crate::AudioSessionRepository::new(self)
    }

    #[must_use]
    pub fn stream_resumes(&self) -> crate::StreamResumeRepository<'_> {
        crate::StreamResumeRepository::new(self)
    }

    #[must_use]
    pub fn stream_resume_tickets(&self) -> crate::StreamResumeTicketRepository<'_> {
        crate::StreamResumeTicketRepository::new(self)
    }

    pub(crate) fn database(&self) -> &redb::Database {
        &self.database
    }

    pub(crate) fn content_lease_now_ms(&self) -> u64 {
        u64::try_from(self.content_lease_clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

fn open_database(data_dir: &DataDir) -> StoreResult<redb::Database> {
    let database_path = data_dir.path().join(DATABASE_FILE);
    let database =
        redb::Database::create(&database_path).map_err(|source| StoreError::DatabaseOpen {
            path: database_path.clone(),
            source,
        })?;
    schema_init::initialize(&database)?;
    Ok(database)
}

fn unix_now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

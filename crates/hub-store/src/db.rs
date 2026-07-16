use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::{DataDir, StoreError, StoreResult, data_dir::InstanceLock, schema_init};

const DATABASE_FILE: &str = "hub.redb";

pub struct Store {
    data_dir: DataDir,
    database: redb::Database,
    pub(crate) vault_guard: Mutex<()>,
    pub(crate) account_backup_guard: Mutex<()>,
    _lock: InstanceLock,
}

impl Store {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        let data_dir = DataDir::resolve(data_dir)?;
        let instance_lock = data_dir.lock()?;
        let database_path = data_dir.path().join(DATABASE_FILE);
        let database =
            redb::Database::create(&database_path).map_err(|source| StoreError::DatabaseOpen {
                path: database_path.clone(),
                source,
            })?;
        schema_init::initialize(&database)?;
        let store = Self {
            data_dir,
            database,
            vault_guard: Mutex::new(()),
            account_backup_guard: Mutex::new(()),
            _lock: instance_lock,
        };
        crate::identity_init::recover_pending(&store)?;
        crate::identity_init::marker::audit(&store)?;
        crate::account_backup::reconcile(&store)?;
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
        crate::documents::audit_documents(&store.database)?;
        crate::document_recovery::audit(&store.database)?;
        crate::outbox::audit_packet_evidence(&store.database)?;
        crate::outbox::audit_delivery_history(&store.database)
            .map_err(|_| StoreError::Corrupt("outbox delivery history audit failed"))?;
        crate::inbox::audit_inbox(&store.database)?;
        crate::hub_card::audit_hub_cards(&store.database)?;
        crate::hub_card::local_route::audit(&store.database)?;
        crate::hub_card::audit_mailbox_route_grace(&store.database)?;
        crate::transport_binding::audit_transport_bindings(&store.database)?;
        crate::room_core::audit(&store.database)?;
        crate::room_genesis_freeze::audit(&store.database)?;
        crate::room_freeze::audit(&store.database)?;
        crate::room_segment::audit(&store.database)?;
        crate::room_channel_index::audit(&store.database)?;
        crate::room_peer_sync_state::audit(&store.database)?;
        match crate::room_durability_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomDurabilityStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room durability audit failed")),
        }
        match crate::room_outbox_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomOutboxStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room outbox audit failed")),
        }
        crate::room_revision_audit::audit(&store.database)?;
        crate::room_join_request::audit(&store.database)?;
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
    pub fn transport_bindings(&self) -> crate::TransportBindingRepository<'_> {
        crate::TransportBindingRepository::new(self)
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
    pub fn outbox(&self) -> crate::OutboxRepository<'_> {
        crate::OutboxRepository::new(self)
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
    pub fn room_core(&self) -> crate::RoomCoreRepository<'_> {
        crate::RoomCoreRepository::new(self)
    }

    #[must_use]
    pub fn room_freezes(&self) -> crate::RoomFreezeRepository<'_> {
        crate::RoomFreezeRepository::new(self)
    }

    #[must_use]
    pub fn room_genesis_freezes(&self) -> crate::RoomGenesisFreezeRepository<'_> {
        crate::RoomGenesisFreezeRepository::new(self)
    }

    #[must_use]
    pub fn room_segments(&self) -> crate::RoomSegmentRepository<'_> {
        crate::RoomSegmentRepository::new(self)
    }

    #[must_use]
    pub fn room_channel_indexes(&self) -> crate::RoomChannelIndexRepository<'_> {
        crate::RoomChannelIndexRepository::new(self)
    }

    #[must_use]
    pub fn room_channel_catch_up(&self) -> crate::RoomChannelCatchUpRepository<'_> {
        crate::RoomChannelCatchUpRepository::new(self)
    }

    #[must_use]
    pub fn room_peer_sync_states(&self) -> crate::RoomPeerSyncRepository<'_> {
        crate::RoomPeerSyncRepository::new(self)
    }

    #[must_use]
    pub fn room_durability(&self) -> crate::RoomDurabilityRepository<'_> {
        crate::RoomDurabilityRepository::new(self)
    }

    #[must_use]
    pub fn room_outbox(&self) -> crate::RoomOutboxRepository<'_> {
        crate::RoomOutboxRepository::new(self)
    }

    #[must_use]
    pub fn room_join_requests(&self) -> crate::RoomJoinRequestRepository<'_> {
        crate::RoomJoinRequestRepository::new(self)
    }

    pub(crate) fn database(&self) -> &redb::Database {
        &self.database
    }
}

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::{DataDir, StoreError, StoreResult, data_dir::InstanceLock, migration};

const DATABASE_FILE: &str = "hub.redb";

pub struct Store {
    data_dir: DataDir,
    database: redb::Database,
    pub(crate) vault_guard: Mutex<()>,
    _lock: InstanceLock,
}

impl Store {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        let data_dir = DataDir::resolve(data_dir)?;
        let instance_lock = data_dir.lock()?;
        let database_path = data_dir.path().join(DATABASE_FILE);
        let database_existed = database_path.exists();
        if database_existed {
            let mut probe = redb::Database::create(&database_path).map_err(|source| {
                StoreError::DatabaseOpen {
                    path: database_path.clone(),
                    source,
                }
            })?;
            let version = migration::read_initialized_version(&probe)?;
            if version.is_some_and(|version| version < migration::CURRENT_SCHEMA_VERSION) {
                probe
                    .check_integrity()
                    .map_err(|source| StoreError::DatabaseIntegrity {
                        path: database_path.clone(),
                        source,
                    })?;
                drop(probe);
                crate::backup::create_pre_migration(
                    &database_path,
                    version.expect("checked as initialized"),
                )?;
            }
        }
        let database =
            redb::Database::create(&database_path).map_err(|source| StoreError::DatabaseOpen {
                path: database_path.clone(),
                source,
            })?;
        migration::initialize(&database)?;
        crate::relationship::audit(&database)?;
        crate::account_view_v2::audit(&database)?;
        crate::peer_governance::audit(&database)?;
        crate::peer_governance_refresh::audit(&database)?;
        crate::documents::audit_documents(&database)?;
        crate::outbox::audit_packet_evidence(&database)?;
        crate::outbox::audit_delivery_history(&database)
            .map_err(|_| StoreError::Corrupt("outbox delivery history audit failed"))?;
        crate::inbox::audit_inbox(&database)?;
        crate::hub_card::audit_hub_cards(&database)?;
        crate::hub_card::audit_mailbox_route_grace(&database)?;
        crate::transport_binding::audit_transport_bindings(&database)?;
        Ok(Self {
            data_dir,
            database,
            vault_guard: Mutex::new(()),
            _lock: instance_lock,
        })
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
        migration::read_version(&self.database)
    }

    #[must_use]
    pub const fn supported_schema_version() -> u64 {
        migration::CURRENT_SCHEMA_VERSION
    }

    #[must_use]
    pub fn vault(&self) -> crate::VaultRepository<'_> {
        crate::VaultRepository::new(self)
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
    pub fn account_views_v2(&self) -> crate::AccountViewV2Repository<'_> {
        crate::AccountViewV2Repository::new(self)
    }

    #[must_use]
    pub fn activity(&self) -> crate::ActivityRepository<'_> {
        crate::ActivityRepository::new(self)
    }

    #[must_use]
    pub fn inbox(&self) -> crate::InboxRepository<'_> {
        crate::InboxRepository::new(self)
    }

    #[must_use]
    pub fn outbox(&self) -> crate::OutboxRepository<'_> {
        crate::OutboxRepository::new(self)
    }

    pub(crate) fn database(&self) -> &redb::Database {
        &self.database
    }
}

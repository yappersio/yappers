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
        let database =
            redb::Database::create(&database_path).map_err(|source| StoreError::DatabaseOpen {
                path: database_path,
                source,
            })?;
        migration::initialize(&database)?;
        crate::outbox::audit_packet_evidence(&database)?;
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
    pub fn sources(&self) -> crate::SourceRepository<'_> {
        crate::SourceRepository::new(self)
    }

    #[must_use]
    pub fn governance(&self) -> crate::GovernanceRepository<'_> {
        crate::GovernanceRepository::new(self)
    }

    #[must_use]
    pub fn outbox(&self) -> crate::OutboxRepository<'_> {
        crate::OutboxRepository::new(self)
    }

    pub(crate) fn database(&self) -> &redb::Database {
        &self.database
    }
}

//! Dedicated-host identity and process ownership, separate from protocol configuration.
//! Stable private keys are durable before a database/listener opens. Unreadable
//! keys or missing identity beside existing data never create a replacement identity.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod identity;
mod platform;
mod runtime;
pub use runtime::{HostedService, ServeError, ServeOptions, acknowledge_clock_correction};
#[cfg(test)]
mod tests;

use crate::{ClockSource, ServiceConfig, ServiceConfigError};
use hub_core::mailbox::ids::StoreId;
use hub_crypto::mailbox::MailboxSigningKey;
use std::sync::Arc;
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

/// Current dedicated-host message image; the store validates its marker before reading rows.
pub const MESSAGE_FILE: &str = "mailbox.redb";
/// Independent admission ledger retained across message-image loss.
pub const LEDGER_FILE: &str = "admission.redb";

/// Exclusive process ownership and stable configured service/transport identities.
/// No secret-bearing Debug implementation or serialized config is exposed.
pub struct HostIdentity {
    directory: PathBuf,
    store: StoreId,
    service: MailboxSigningKey,
    endpoint: MailboxSigningKey,
    _lock: File,
}

/// Startup failure leaves every authoritative key and database file in place.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// A configured stable service identity must be nonzero.
    #[error("mailbox StoreId is zero")]
    StoreId,
    /// Another live process owns this directory.
    #[error("mailbox data directory is already locked: {0}")]
    Locked(PathBuf),
    /// Identity must be explicitly restored with existing custody/ledger data.
    #[error("mailbox identity is missing beside existing data: {0}")]
    MissingIdentity(PathBuf),
    /// A private seed is not exactly 32 bytes or is not a regular file.
    #[error("mailbox identity file is invalid: {0}")]
    InvalidIdentity(PathBuf),
    /// A bounded local filesystem operation failed.
    #[error("mailbox host filesystem operation failed at {path}: {source}")]
    Io {
        /// Exact local path; never includes private key contents.
        path: PathBuf,
        /// Native failure, retained for operator diagnosis.
        #[source]
        source: std::io::Error,
    },
    /// Native private-key entropy was unavailable.
    #[error("mailbox identity entropy is unavailable")]
    Entropy(#[source] getrandom::Error),
    /// Current protocol configuration rejected its clock/routing inputs.
    #[error(transparent)]
    Config(#[from] ServiceConfigError),
}

pub(super) fn io(path: &Path, source: std::io::Error) -> HostError {
    HostError::Io {
        path: path.to_path_buf(),
        source,
    }
}

impl HostIdentity {
    /// Acquires the process lock and loads/creates independent service and endpoint keys.
    /// Existing database paths require both authoritative key files to be present.
    /// No listener, database, gateway or discovery service is contacted here.
    pub fn open(directory: &Path, store: StoreId) -> Result<Self, HostError> {
        if store.is_zero() {
            return Err(HostError::StoreId);
        }
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(directory).map_err(|e| io(directory, e))?;
        let directory = fs::canonicalize(directory).map_err(|e| io(directory, e))?;
        let lock_path = directory.join(".hub-mailbox.lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|e| io(&lock_path, e))?;
        match platform::try_lock(&lock) {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(HostError::Locked(directory)),
            Err(std::fs::TryLockError::Error(e)) => return Err(io(&lock_path, e)),
        }
        let mut existing = false;
        for name in [MESSAGE_FILE, LEDGER_FILE] {
            let path = directory.join(name);
            match fs::symlink_metadata(&path) {
                Ok(_) => existing = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io(&path, e)),
            }
        }
        // Check the complete identity before creating either key beside existing custody.
        if existing {
            for name in ["service.key", "endpoint.key"] {
                let path = directory.join(name);
                match fs::symlink_metadata(&path) {
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Err(HostError::MissingIdentity(path));
                    }
                    Err(e) => return Err(io(&path, e)),
                }
            }
        }
        let service = identity::load(&directory, "service.key", !existing)?;
        let endpoint = identity::load(&directory, "endpoint.key", !existing)?;
        Ok(Self {
            directory,
            store,
            service,
            endpoint,
            _lock: lock,
        })
    }

    /// Canonical dedicated host directory held under the instance lock.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Configured stable StoreId; neither a contact nor a response can change it.
    pub const fn store_id(&self) -> StoreId {
        self.store
    }

    /// Wiping-copy import into the shared endpoint factory and existing R5 signer.
    pub fn endpoint_key(&self) -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&self.endpoint.export_seed())
    }

    /// Builds protocol configuration while retaining exclusive directory ownership.
    pub fn service_config(
        self: &Arc<Self>,
        clock: ClockSource,
    ) -> Result<ServiceConfig, HostError> {
        Ok(ServiceConfig::new(
            MailboxSigningKey::from_seed(self.service.export_seed()),
            MailboxSigningKey::from_seed(self.endpoint.export_seed()),
            clock,
        )?
        .hold_process_lock(Arc::clone(self)))
    }
}

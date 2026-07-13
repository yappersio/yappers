use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_app::HubApp;
use hub_store::{LocalIdentity, StoreError, StoreResult};
use serde::Serialize;

pub struct DesktopState {
    app: Arc<HubApp>,
    revision: AtomicU64,
    account: StartupAccount,
}

#[derive(Clone, Copy)]
enum StartupAccount {
    Uninitialized,
    Ready(LocalIdentity),
    RecoveryRequired(Option<LocalIdentity>),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    revision: u64,
    backend: BackendSnapshot,
    account: AccountSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BackendSnapshot {
    store_open: bool,
    schema_version: u64,
    supported_schema_version: u64,
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum AccountSnapshot {
    Uninitialized,
    Ready {
        account_id: String,
        device_id: String,
        device_generation: u32,
    },
    RecoveryRequired {
        account_id: Option<String>,
        device_id: Option<String>,
        device_generation: Option<u32>,
    },
}

impl DesktopState {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        let app = Arc::new(HubApp::open(data_dir)?);
        let account = match app.activate_local_account() {
            Ok(Some(identity)) => StartupAccount::Ready(identity),
            Ok(None) => StartupAccount::Uninitialized,
            Err(_) => StartupAccount::RecoveryRequired(app.store().local_identity()?),
        };
        Ok(Self {
            app,
            revision: AtomicU64::new(0),
            account,
        })
    }

    pub fn snapshot(&self) -> Result<AppSnapshot, StoreError> {
        Ok(AppSnapshot {
            revision: self.revision.load(Ordering::Acquire),
            backend: BackendSnapshot {
                store_open: true,
                schema_version: self.app.store().schema_version()?,
                supported_schema_version: hub_store::Store::supported_schema_version(),
            },
            account: account_snapshot(self.account),
        })
    }
}

fn account_snapshot(account: StartupAccount) -> AccountSnapshot {
    match account {
        StartupAccount::Uninitialized => AccountSnapshot::Uninitialized,
        StartupAccount::Ready(identity) => AccountSnapshot::Ready {
            account_id: encode_id(identity.account_id().as_bytes()),
            device_id: encode_id(identity.device_id().as_bytes()),
            device_generation: identity.device_generation(),
        },
        StartupAccount::RecoveryRequired(identity) => AccountSnapshot::RecoveryRequired {
            account_id: identity.map(|value| encode_id(value.account_id().as_bytes())),
            device_id: identity.map(|value| encode_id(value.device_id().as_bytes())),
            device_generation: identity.map(|value| value.device_generation()),
        },
    }
}

fn encode_id(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_store_reports_uninitialized_account() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let snapshot = state.snapshot().unwrap();

        assert_eq!(snapshot.revision, 0);
        assert!(snapshot.backend.store_open);
        assert_eq!(
            snapshot.backend.schema_version,
            snapshot.backend.supported_schema_version
        );
        assert!(matches!(snapshot.account, AccountSnapshot::Uninitialized));
    }
}

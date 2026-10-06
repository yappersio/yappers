//! A real device: an account in its own [`HubApp`] and store, which a
//! scenario can close for a probe and reopen, as a restart would.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use hub_app::{HubApp, InitialVaultProtector};
use hub_core::ids::AccountId;
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::AcceptedRoomAccountAuthority;

use crate::{
    LabContext, LabError, LabResult, disk,
    probe::{self, StoreProbe},
};

/// One account's device. `dir` is declared last, so the app closes its
/// store before the directory is deleted.
pub struct LabDevice {
    app: Option<Arc<HubApp>>,
    signing: Arc<DeviceKeyBundle>,
    account_id: AccountId,
    password: String,
    database_path: PathBuf,
    dir: tempfile::TempDir,
}

impl LabDevice {
    /// A new account with a password vault, in a fresh lab dir.
    pub fn create(label: &str) -> LabResult<Self> {
        let dir = disk::store_dir(label)?;
        let app = Arc::new(HubApp::open(Some(dir.path())).lab("open a lab app")?);
        let password = format!("scale-lab-{label}");
        let vault_password = VaultPassword::new(password.as_str());
        app.create_account(InitialVaultProtector::Password(&vault_password))
            .lab("create a lab account")?;
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .lab("unlock a lab account")?;
        let account_id = unlocked.identity().account_id();
        let signing = unlocked.into_shared_signing_device();
        Ok(Self::adopt(dir, app, signing, account_id, password))
    }

    /// An account some other path installed in `dir`, its app still open.
    #[must_use]
    pub fn adopt(
        dir: tempfile::TempDir,
        app: Arc<HubApp>,
        signing: Arc<DeviceKeyBundle>,
        account_id: AccountId,
        password: String,
    ) -> Self {
        let database_path = app.store().database_path();
        disk::sample_peak();
        Self {
            app: Some(app),
            signing,
            account_id,
            password,
            database_path,
            dir,
        }
    }

    pub fn app(&self) -> LabResult<&Arc<HubApp>> {
        self.app
            .as_ref()
            .ok_or_else(|| LabError::new("the lab device is closed"))
    }

    /// The device key bundle, which outlives a restart of the app.
    #[must_use]
    pub const fn signing(&self) -> &Arc<DeviceKeyBundle> {
        &self.signing
    }

    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    /// Closes the app and its store, as a process exit would. Fails while
    /// anything else still holds the app.
    pub fn close(&mut self) -> LabResult<()> {
        let app = self
            .app
            .take()
            .ok_or_else(|| LabError::new("close: the lab device is already closed"))?;
        match Arc::try_unwrap(app) {
            Ok(app) => {
                drop(app);
                Ok(())
            }
            Err(app) => {
                self.app = Some(app);
                Err(LabError::new("close: the lab app is still shared"))
            }
        }
    }

    /// Opens the app again and returns how long the open took.
    pub fn reopen(&mut self) -> LabResult<Duration> {
        if self.app.is_some() {
            return Err(LabError::new("reopen: the lab device is already open"));
        }
        let start = Instant::now();
        let app = HubApp::open(Some(self.dir.path())).lab("reopen a lab app")?;
        let elapsed = start.elapsed();
        self.app = Some(Arc::new(app));
        Ok(elapsed)
    }

    /// Reopens the app, with `authorities` registered, if a failed run left
    /// it closed.
    pub fn ensure_open(
        &mut self,
        authorities: &[Arc<AcceptedRoomAccountAuthority>],
    ) -> LabResult<()> {
        if self.app.is_none() {
            self.reopen()?;
            self.register(authorities)?;
        }
        Ok(())
    }

    /// Unlocks the device vault with its password, as a start does, and
    /// returns how long it took. The unlocked session is dropped: the lab
    /// keeps signing with [`Self::signing`].
    pub fn unlock(&self) -> LabResult<Duration> {
        let app = self.app()?;
        let password = VaultPassword::new(self.password.as_str());
        let start = Instant::now();
        let unlocked = app
            .unlock_local_device_password(&password, 1)
            .lab("unlock a reopened lab account")?;
        let elapsed = start.elapsed();
        drop(unlocked);
        Ok(elapsed)
    }

    /// Registers every authority of `authorities` but this account's own,
    /// which the scoped rooms keep in memory only, so a reopened app needs
    /// them again.
    pub fn register(&self, authorities: &[Arc<AcceptedRoomAccountAuthority>]) -> LabResult<()> {
        let rooms = self.app()?.scoped_rooms();
        for authority in authorities {
            if authority.account_id() != self.account_id {
                rooms.register_account_authority(Arc::clone(authority));
            }
        }
        Ok(())
    }

    /// Probes the store; the device must be closed.
    pub fn probe(&self) -> LabResult<StoreProbe> {
        if self.app.is_some() {
            return Err(LabError::new("probe: close the lab device first"));
        }
        probe::probe(&self.database_path)
    }

    /// Every byte the device's dir holds.
    #[must_use]
    pub fn dir_bytes(&self) -> u64 {
        disk::dir_bytes(self.dir.path())
    }
}

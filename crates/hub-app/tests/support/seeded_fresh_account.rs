//! Explicit fresh-account fixtures with known roots, using normal public creation primitives.
//! User recovery-word import intentionally follows the staged restore path instead.
use hub_app::{HubApp, InitialVaultProtector};
use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, OsEntropy, VaultRecord};

/// Installs known-root fixture identities through the current public account primitives.
pub trait SeededFreshAccountFixture {
    /// Uses the supplied words and vault protector only in an isolated test account.
    fn create_seeded_account_fixture(
        &self,
        words: &str,
        protector: InitialVaultProtector<'_>,
    ) -> Result<hub_store::LocalIdentity, Box<dyn std::error::Error>>;
}

impl SeededFreshAccountFixture for HubApp {
    fn create_seeded_account_fixture(
        &self,
        words: &str,
        protector: InitialVaultProtector<'_>,
    ) -> Result<hub_store::LocalIdentity, Box<dyn std::error::Error>> {
        let mnemonic = AccountMnemonic::import(words)?;
        let root = mnemonic.derive_root_signing_key()?;
        let mut entropy = OsEntropy;
        let device = DeviceKeyBundle::generate(1, &mut entropy)?;
        let endpoint = IrohEndpointSecret::generate(&mut entropy)?;
        let endpoint_id = IrohEndpointId::from_bytes(
            *hub_net::IrohSecretKey::from_bytes(&endpoint.to_bytes())
                .public()
                .as_bytes(),
        );
        let authorization =
            root.authorize_device(&device, endpoint_id, GovernanceRefs::new(vec![])?, 0)?;
        let (root_vault, device_vault) = match protector {
            InitialVaultProtector::Password(password) => (
                VaultRecord::seal_root_password(&mnemonic, password, &mut entropy)?,
                VaultRecord::seal_device_password(
                    root.account_id(),
                    &device,
                    &endpoint,
                    password,
                    &mut entropy,
                )?,
            ),
            #[cfg(windows)]
            InitialVaultProtector::WindowsUser => (
                VaultRecord::seal_root_windows(&mnemonic, &mut entropy)?,
                VaultRecord::seal_device_windows(
                    root.account_id(),
                    &device,
                    &endpoint,
                    &mut entropy,
                )?,
            ),
            #[cfg(not(windows))]
            InitialVaultProtector::WindowsUser => {
                return Err("platform fixture needs Windows".into());
            }
        };
        let identity = hub_store::InitialIdentity::new(root_vault, device_vault, authorization)?;
        self.store().install_initial_identity(&identity)?;
        self.activate_local_account()?
            .ok_or_else(|| "fresh fixture did not activate".into())
    }
}

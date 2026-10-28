//! Real application account fixtures retain actual root/device credentials and current controls.
//! Setup is local and explicit; no request receipt, delivery or consent is fabricated.
#![allow(clippy::unwrap_used)]
use hub_app::HubApp;
use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::{HubCard, HubCardUnsigned},
    ids::AccountId,
    wire::{ContactState, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, VaultPassword, VaultRecord,
};
use hub_store::{InitialIdentity, mailbox_next::test_support::Entropy};
use std::sync::Arc;
#[path = "../../src/friend_test_support/setup.rs"]
mod setup;

/// A real account with isolated durable storage, certified device and current owner control.
pub(crate) struct Account {
    _directory: tempfile::TempDir,
    /// Shared real application instance.
    pub(crate) app: Arc<HubApp>,
    /// Fixture root words used only for explicitly signed owner controls.
    pub(crate) mnemonic: AccountMnemonic,
    /// The actual device installed in this account database.
    pub(crate) device: Arc<DeviceKeyBundle>,
    /// Complete root-signed fixture governance.
    pub(crate) operations: Vec<GovernanceEnvelope>,
    /// Current compact signed live card.
    pub(crate) card: HubCard,
    /// Account identifier derived from the fixture root.
    pub(crate) id: AccountId,
}
impl Account {
    /// Releases application/key handles while keeping this real database alive for restart tests.
    #[allow(dead_code, reason = "used by restart-only integration targets")]
    pub(crate) fn into_directory(self) -> tempfile::TempDir {
        self._directory
    }
    /// Installs actual password vaults, governance, current controls and the compact card.
    pub(crate) fn new(words: &str, marker: u8) -> Self {
        Self::initial(words, marker, true)
    }
    /// Installs a fresh real identity without inventing a mailbox signup or control image.
    #[allow(dead_code, reason = "used by explicit fresh-setup integration targets")]
    pub(crate) fn new_unconfigured(words: &str, marker: u8) -> Self {
        Self::initial(words, marker, false)
    }
    fn initial(words: &str, marker: u8, configured: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let mnemonic = AccountMnemonic::import(words).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let id = root.account_id();
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut Entropy(marker)).unwrap());
        let endpoint = IrohEndpointSecret::from_bytes([marker.wrapping_add(40); 32]);
        let authorization = root
            .authorize_device(
                &device,
                endpoint.endpoint_id(),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let password = VaultPassword::new("current-first-contact-fixture");
        let root_vault = VaultRecord::seal_root_password(
            &mnemonic,
            &password,
            &mut Entropy(marker.wrapping_add(1)),
        )
        .unwrap();
        let device_vault = VaultRecord::seal_device_password(
            id,
            &device,
            &endpoint,
            &password,
            &mut Entropy(marker.wrapping_add(2)),
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(root_vault, device_vault, authorization.clone()).unwrap(),
            )
            .unwrap();
        app.activate_local_account().unwrap().unwrap();
        let operations = vec![authorization];
        if configured {
            setup::install_local(&app, &mnemonic, &device, &operations);
        }
        let authority = app.current_manifest_authority(id).unwrap();
        let card = device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: id,
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: endpoint.endpoint_id(),
                route: None,
                manifest_id: authority.manifest().manifest_id,
                manifest_generation: authority.manifest().id_body.generation,
                inline_manifest_proof: None,
                ext: Default::default(),
            })
            .unwrap();
        app.install_local_hub_card(&card, 1000).unwrap();
        Self {
            _directory: directory,
            app,
            mnemonic,
            device,
            operations,
            card,
            id,
        }
    }
    /// Installs verified current discovery and the exact peer card, granting no consent.
    pub(crate) fn knows(&self, peer: &Self) {
        setup::install_peer(&self.app, &peer.mnemonic, &peer.device, &peer.operations);
        setup::install_peer_card(&self.app, &peer.card, &peer.operations);
    }
    /// Rebuilds the public projection and returns only its reduced contact state.
    pub(crate) fn state(&self, peer: AccountId) -> Option<ContactState> {
        self.app
            .rebuild_account_view(self.id)
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
            .map(|contact| contact.state)
    }
    /// Installs higher root/service-signed components without replacing the live card.
    pub(crate) fn advance_epoch(&self, epoch: u32) {
        setup::advance_epoch(
            &self.app,
            &self.mnemonic,
            &self.device,
            &self.operations,
            epoch,
        );
    }
}

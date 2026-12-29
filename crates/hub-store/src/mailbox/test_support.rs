//! Real current-family authority, packet crypto and isolated store fixtures.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod authority;
mod blocks;
mod grants;
mod identity;
pub use grants::install_receive_grants;
mod governance_loss;
mod owner;
mod parked;
mod publication;
pub use publication::{peer_record_jobs, publication_census};
mod staged;
pub use staged::{inject_publication_failure, inject_staged_page_failure};
pub(crate) use staged::{publication_failure, staged_page_failure};
mod pressure;
mod requests;
pub use pressure::{fill_expired_pools, fill_expired_rows, fill_lasting_rows};
/// Verified peer ticket fixtures shared by store and production-path application tests.
pub mod tickets;
mod writer;
use super::inbox_state::CopyIdentityKey;
pub use super::quarantine::make_quarantine_due;
pub use authority::{authorize, certificate, evidence};
pub use blocks::record_block_interval;
pub use governance_loss::lose_peer_governance;
use hub_core::{
    ids::AccountId,
    mailbox::{
        ids::{GrantId, StoreId},
        ticket::DeviceCertificate,
    },
    manifest::DeviceManifest,
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey,
};
use hub_viewbase::ValidatedMailboxAuthority;
pub use owner::{
    owner_access_hash, owner_description, owner_image, owner_image_for, owner_publication_image,
    owner_publication_image_for, owner_service,
};
pub use parked::{corrupt_parked_body, lower_parked_format, lower_receipt_format};
pub use requests::retain_unknown_request_body;
pub use writer::{TestWriterHold, hold_test_writer};
use zeroize::Zeroizing;

/// Predictable test entropy, never used by product code.
pub struct Entropy(
    /// Next repeated byte.
    pub u8,
);
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

/// Independent account keys and a closed current governance witness.
pub struct TestAccount {
    /// Deterministic test recovery words.
    pub mnemonic: AccountMnemonic,
    /// Root authority for the test account.
    pub root: RootSigningKey,
    /// Current local device keys.
    pub device: DeviceKeyBundle,
    /// Stable test endpoint secret; no endpoint is started.
    pub endpoint: IrohEndpointSecret,
    /// Complete verified current account governance.
    pub authority: ValidatedMailboxAuthority,
    /// Root-certified current device author.
    pub certificate: DeviceCertificate,
}
impl TestAccount {
    /// Builds deterministic account material from a public test seed.
    pub fn new(seed: u8) -> Self {
        let mnemonic = AccountMnemonic::generate(&mut Entropy(seed)).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let device = DeviceKeyBundle::generate(1, &mut Entropy(seed.wrapping_add(20))).unwrap();
        let endpoint = IrohEndpointSecret::from_bytes([seed.wrapping_add(40); 32]);
        let operation = authorize(&root, &device, endpoint.endpoint_id(), vec![], 0);
        let certificate = certificate(
            &root,
            &device,
            operation.unsigned.governance_op_id.into_bytes(),
        );
        let authority =
            ValidatedMailboxAuthority::validate(root.account_id(), vec![operation]).unwrap();
        Self {
            mnemonic,
            root,
            device,
            endpoint,
            authority,
            certificate,
        }
    }
    /// Test account identity.
    pub fn account(&self) -> AccountId {
        self.root.account_id()
    }
    /// Exact current manifest projected by the shared governance reducer.
    pub fn manifest(&self) -> &DeviceManifest {
        self.authority.manifest().unwrap()
    }
}

/// Isolated on-disk receive fixture with local identity and accepted peer.
pub struct Fixture {
    /// Lifetime of the isolated test directory.
    pub directory: tempfile::TempDir,
    /// Application database opened inside the test directory.
    pub store: crate::Store,
    /// Installed local account and device.
    pub local: TestAccount,
    /// Accepted peer account and device.
    pub peer: TestAccount,
    /// A second active device of the local account.
    pub sibling: DeviceKeyBundle,
    /// Root authority for the sibling carrier author.
    pub sibling_certificate: DeviceCertificate,
    acceptance: PeerAcceptance,
}
/// Explicit fixture user action; this never accepts a peer in production code.
#[derive(Clone)]
pub struct PeerAcceptance {
    account: AccountId,
    peer: AccountId,
    manifest: hub_core::manifest::DeviceManifest,
}
impl PeerAcceptance {
    /// Applies the existing house relationship acceptance only when the test requests it.
    pub fn accept_peer(&self, store: &crate::Store) {
        assert_eq!(
            store.local_identity().unwrap().unwrap().account_id(),
            self.account
        );
        identity::accept(store, self.account, &self.manifest, self.peer);
    }
}
impl Fixture {
    /// Installs real local identity and current authority in a fresh database.
    pub fn new() -> Self {
        Self::with_accounts(11, 22, true)
    }
    /// Builds independent current accounts with an explicitly selected initial relationship state.
    pub fn with_accounts(local_seed: u8, peer_seed: u8, accepted: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(directory.path())).unwrap();
        let mut local = TestAccount::new(local_seed);
        let peer = TestAccount::new(peer_seed);
        let manifest = identity::install(&store, &local);
        let acceptance = PeerAcceptance {
            account: local.account(),
            peer: peer.account(),
            manifest,
        };
        if accepted {
            acceptance.accept_peer(&store);
        }
        let sibling = DeviceKeyBundle::generate(1, &mut Entropy(73)).unwrap();
        let operation = authorize(
            &local.root,
            &sibling,
            IrohEndpointSecret::from_bytes([77; 32]).endpoint_id(),
            local.authority.governance_heads().to_vec(),
            1,
        );
        let sibling_certificate = certificate(
            &local.root,
            &sibling,
            operation.unsigned.governance_op_id.into_bytes(),
        );
        let mut operations = local.authority.operations().to_vec();
        operations.push(operation);
        local.authority = ValidatedMailboxAuthority::validate(local.account(), operations).unwrap();
        for authority in [&local.authority, &peer.authority] {
            let prepared = store
                .mailbox()
                .prepare_control_authority(local.account(), authority.clone())
                .unwrap();
            store.mailbox().install_control_authority(prepared).unwrap();
        }
        Self {
            directory,
            store,
            local,
            peer,
            sibling,
            sibling_certificate,
            acceptance,
        }
    }
    /// Captures the explicit acceptance action before moving the store into an application Arc.
    pub fn peer_acceptance(&self) -> PeerAcceptance {
        self.acceptance.clone()
    }
    /// Removes this fixture's accepted peer while preserving a valid local view.
    pub fn remove_peer_acceptance(&self) {
        identity::unaccept(
            &self.store,
            self.local.account(),
            &self.acceptance.manifest,
            self.peer.account(),
        );
    }
    /// Installs a valid view and authority for a different fixture peer.
    pub fn accept_peer_account(&self, peer: &TestAccount) {
        identity::accept(
            &self.store,
            self.local.account(),
            &self.acceptance.manifest,
            peer.account(),
        );
        let prepared = self
            .store
            .mailbox()
            .prepare_control_authority(self.local.account(), peer.authority.clone())
            .unwrap();
        self.store
            .mailbox()
            .install_control_authority(prepared)
            .unwrap();
    }
    /// Explicitly accepts the peer in this isolated fixture's existing relationship projection.
    pub fn accept_peer(&self) {
        self.acceptance.accept_peer(&self.store);
    }
    /// Supplies PENDING to a receive-boundary fixture without installing a received ticket.
    /// This bypasses no production admission API and claims no signed decision or consent.
    pub fn pending_peer(&self) {
        identity::pending(
            &self.store,
            self.local.account(),
            &self.acceptance.manifest,
            self.peer.account(),
        );
    }
    /// Two stable isolated service identities; no server is contacted.
    pub fn stores() -> [StoreId; 2] {
        [StoreId::from_bytes([1; 16]), StoreId::from_bytes([2; 16])]
    }
    /// Predictable owner-supplied identity keys for repository boundary tests.
    pub fn copy_keys(own: bool) -> Vec<CopyIdentityKey> {
        Self::stores()
            .into_iter()
            .enumerate()
            .map(|(index, store)| {
                CopyIdentityKey::new(
                    store,
                    if own {
                        GrantId::from_bytes([0; 16])
                    } else {
                        GrantId::from_bytes([3; 16])
                    },
                    Zeroizing::new([40 + index as u8; 32]),
                )
            })
            .collect()
    }
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

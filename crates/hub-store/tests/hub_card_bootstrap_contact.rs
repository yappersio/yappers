//! Focused coverage for `HubCardRepository::put_bootstrap_contact`, the
//! crate-public persistence primitive for proofless peer HubCards whose
//! authority was derived from a bounded governance bootstrap closure
//! (ADR 0032). Authority is verified before persistence; the closure is stored
//! as detached authority and no self-account card may be stored this way.

use hub_core::{
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned},
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, CryptographicallyVerifiedHubCard, DeviceKeyBundle, EntropyError,
    EntropySource, RootSigningKey, verify_hub_card,
};
use hub_store::{HubCardPutOutcome, HubCardStoreError, Store};
use hub_viewbase::{DeviceSelector, ManifestCatalog, ValidatedManifest, reduce_governance};

const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

struct PeerFixture {
    root: RootSigningKey,
    governance: Vec<RootGovernanceEnvelope>,
    validated: ValidatedManifest,
    verified_card: CryptographicallyVerifiedHubCard,
}

impl PeerFixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(PEER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = device(10);
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let authorize = root
            .authorize_device(
                &device,
                binding(root.account_id(), &device, 40, 1),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance = vec![authorize];
        let manifest = reduce_governance(root.account_id(), &governance)
            .unwrap()
            .manifest
            .unwrap();
        // Proofless HubCard: authority must arrive via bootstrap closure.
        let card = device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 0,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                transport_binding: binding(root.account_id(), &device, 41, 2),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([50; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: mailbox,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([60; 16]),
            })
            .unwrap();
        let verified_card = verify_hub_card(&card, &manifest).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &governance).unwrap();
        let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
        Self {
            root,
            governance,
            validated,
            verified_card,
        }
    }

    fn peer_account(&self) -> AccountId {
        self.root.account_id()
    }
}

#[test]
fn put_bootstrap_contact_persists_proofless_peer_card_idempotently() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = PeerFixture::new();
    let local_account = AccountId::from_bytes([9; 32]);

    let inserted = store
        .hub_cards()
        .put_bootstrap_contact(
            local_account,
            &fixture.validated,
            &fixture.verified_card,
            &fixture.governance,
        )
        .unwrap();
    assert_eq!(inserted, HubCardPutOutcome::Inserted);

    let snapshot = store
        .hub_cards()
        .current(fixture.peer_account())
        .unwrap()
        .expect("proofless peer card is retrievable after bootstrap import");
    let stored_card = snapshot
        .cards()
        .first()
        .expect("current snapshot exposes the stored route");
    assert_eq!(stored_card.unsigned.account_id, fixture.peer_account());
    assert!(stored_card.unsigned.inline_manifest_proof.is_none());

    let advertised = &fixture.verified_card.card().unsigned.transport_binding;
    let selector = DeviceSelector {
        device_id: advertised.unsigned.device_id,
        device_generation: advertised.unsigned.device_generation,
    };
    let (selected, token) = store
        .peer_transports()
        .selected_current_card_with_token(
            local_account,
            fixture.peer_account(),
            selector,
            advertised.unsigned.iroh_endpoint_id,
        )
        .expect("bootstrap import installs the verified current-card route");
    assert_eq!(&selected, advertised);
    assert_eq!(token.selected_binding(), advertised);

    let repeated = store
        .hub_cards()
        .put_bootstrap_contact(
            local_account,
            &fixture.validated,
            &fixture.verified_card,
            &fixture.governance,
        )
        .unwrap();
    assert_eq!(repeated, HubCardPutOutcome::AlreadyPresent);

    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    let (selected_after_restart, _) = reopened
        .peer_transports()
        .selected_current_card_with_token(
            local_account,
            fixture.peer_account(),
            selector,
            advertised.unsigned.iroh_endpoint_id,
        )
        .expect("bootstrap route survives restart");
    assert_eq!(&selected_after_restart, advertised);
}

#[test]
fn put_bootstrap_contact_rejects_self_account_card() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = PeerFixture::new();

    let error = store
        .hub_cards()
        .put_bootstrap_contact(
            fixture.peer_account(),
            &fixture.validated,
            &fixture.verified_card,
            &fixture.governance,
        )
        .unwrap_err();
    assert!(matches!(error, HubCardStoreError::AuthorityMismatch));
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[marker; 32], [marker + 1; 32], [marker + 2; 32]],
            index: 0,
        },
    )
    .unwrap()
}

fn binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_marker: u8,
    addressing_generation: u32,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
            addressing_generation,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

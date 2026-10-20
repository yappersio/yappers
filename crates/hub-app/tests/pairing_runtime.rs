use hub_app::{DefaultMailboxRoute, HubApp, InitialVaultProtector, PairingRuntimeError};
use hub_core::{
    bounded::BoundedString,
    ids::{IrohEndpointId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    pairing::{
        PairingDirectAddresses, PairingQrPayload, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, VaultPassword};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};

#[path = "support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture as _;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
        for byte in output {
            *byte = self.0;
            self.0 = self.0.wrapping_add(1);
        }
        Ok(())
    }
}

#[tokio::test]
async fn approver_preparation_binds_offer_to_current_local_authority() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("pairing-runtime-test");
    app.create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let qr = qr_payload(10_000);

    let prepared = app
        .prepare_pairing_transcript(&node, &qr, 1, &mut PatternEntropy(90))
        .unwrap();
    let transcript = prepared.transcript();
    assert_eq!(transcript.offer, qr.offer);
    assert_eq!(
        transcript.challenge.requested_account_id,
        node.identity().account_id()
    );
    assert_eq!(
        transcript.challenge.approver_endpoint_id,
        node.identity().iroh_endpoint_id()
    );
    assert_eq!(
        prepared.destination().id.as_bytes(),
        qr.offer.initiator_endpoint_id.as_bytes()
    );

    assert!(matches!(
        app.prepare_pairing_transcript(&node, &qr, 10_000, &mut PatternEntropy(91)),
        Err(PairingRuntimeError::ExpiredOffer)
    ));
    node.shutdown().await;
}

#[tokio::test]
async fn pairing_route_commit_includes_matching_local_hub_card_and_restart_reconciles() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("pairing-route-card-atomicity");
    app.create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox_endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[0x95; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mailbox = DefaultMailboxRoute::from_endpoint_addr(mailbox_endpoint.addr()).unwrap();
    node.prepare_local_hub_card(&app, &mailbox, 1).unwrap();

    let prepared = app
        .prepare_pairing_transcript(
            &node,
            &qr_payload(1_000_000),
            600_001,
            &mut PatternEntropy(92),
        )
        .unwrap();
    let paired_route = prepared
        .transcript()
        .challenge
        .approver_route
        .clone()
        .unwrap();
    let current = app
        .store()
        .hub_cards()
        .local_route_card(node.identity().account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.unsigned.route.as_ref(), Some(&paired_route));

    mailbox_endpoint.close().await;
    node.shutdown().await;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let retained = reopened
        .store()
        .hub_cards()
        .local_route_card(current.unsigned.account_id)
        .unwrap()
        .unwrap();
    assert_eq!(retained.unsigned.route.as_ref(), Some(&paired_route));
}

fn qr_payload(expires_at_ms: u64) -> PairingQrPayload {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let transport = iroh::SecretKey::from_bytes(&[44; 32]);
    PairingQrPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([50; 16]),
            expires_at_ms,
            initiator_endpoint_id: IrohEndpointId::from_bytes(*transport.public().as_bytes()),
            initiator_device_id: device.device_id(),
            proposed_device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".to_owned())
                    .unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([51; 32]),
        },
        session_secret: PairingSessionSecret::from_bytes([52; 32]),
    }
}

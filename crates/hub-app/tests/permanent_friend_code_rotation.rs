//! S7: once the owner replaces the permanent friend code, a former holder cannot keep the old
//! code resolvable by republishing the chunks it captured. All registry operations are in
//! memory; no sockets or external services are used.

use hub_app::{HubApp, InitialVaultProtector, ShortCodeUseError};
use hub_core::{
    friend_invite::FriendInvite,
    hub_card::HubCardUnsigned,
    ids::IrohEndpointId,
    manifest::{DirectAddresses, RelayUrls},
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{VaultPassword, VaultRecordKind, short_ticket_chunk_count};
use hub_net::short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry};
use hub_store::VaultKey;

#[tokio::test]
#[ignore = "open bug: a permanent code's published ticket never expires, so its chunks replay"]
async fn rotated_permanent_code_cannot_be_kept_resolvable_by_its_former_holder() {
    const NOW: u64 = 1_800_000_000_000;
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("permanent code rotation password");
    let created = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = created.account().identity();
    let device = app
        .store()
        .vault()
        .unlock_device_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Device),
            &password,
            NOW,
        )
        .unwrap();
    let authority = app
        .current_manifest_authority(identity.account_id())
        .unwrap();
    let manifest = authority.manifest();
    let card = device
        .device()
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: identity.account_id(),
            rotation_epoch: 1,
            signer_device_id: identity.device_id(),
            signer_device_generation: identity.device_generation(),
            signer_public_key: device.device().signing_key().public_key(),
            iroh_endpoint_id: identity.iroh_endpoint_id(),
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(app.current_manifest_proof(identity.account_id()).unwrap()),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                *hub_net::IrohSecretKey::from_bytes(&[71; 32])
                    .public()
                    .as_bytes(),
            ),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([72; 16]),
            ext: Default::default(),
        })
        .unwrap();
    let invite = FriendInvite::new(card).unwrap();
    let registry = MemoryShortCodeRegistry::default();
    let old = app
        .short_codes()
        .permanent_friend_code(&registry, &invite, NOW)
        .await
        .unwrap();

    // The holder needs only the shared code and its publicly retrievable ciphertext chunks.
    let first = registry
        .resolve(&old.record_seed(0))
        .await
        .unwrap()
        .unwrap();
    let count = short_ticket_chunk_count(&first).unwrap();
    let mut captured = vec![first];
    for index in 1..count {
        captured.push(
            registry
                .resolve(&old.record_seed(index as u8))
                .await
                .unwrap()
                .unwrap(),
        );
    }
    let replacement = app
        .short_codes()
        .rotate_permanent_friend_code(&registry, &invite, NOW + 1)
        .await
        .unwrap();
    assert_ne!(old, replacement);

    // Model relay expiry: only the owner's replacement is republished.
    registry.clear();
    app.short_codes()
        .republish(&registry, NOW + 2)
        .await
        .unwrap();
    assert!(
        app.short_codes()
            .resolve(&registry, &replacement.encode(), NOW + 2)
            .await
            .is_ok(),
        "the replacement code must remain resolvable after owner republishing"
    );
    assert!(matches!(
        app.short_codes()
            .resolve(&registry, &old.encode(), NOW + 2)
            .await,
        Err(ShortCodeUseError::NotFound)
    ));

    // No publisher key is used here. The former holder can re-sign the unchanged chunks.
    for (index, chunk) in captured.iter().enumerate() {
        registry
            .publish(&old.record_seed(index as u8), chunk)
            .await
            .unwrap();
    }
    let resolved = app
        .short_codes()
        .resolve(&registry, &old.encode(), NOW + 30 * 86_400_000)
        .await;
    assert!(
        resolved.is_err(),
        "the replaced code still resolves thirty days on after a former holder republished it"
    );
}

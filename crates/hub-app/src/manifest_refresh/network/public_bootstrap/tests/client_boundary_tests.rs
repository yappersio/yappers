//! Existing public transport resolves an exact known card; it is not latest-card discovery.
use super::*;

#[test]
fn public_client_request_pins_account_manifest_rotation_device_and_endpoint_before_any_network_exchange()
 {
    let fixture = Fixture::new();
    let request = fixture.request_for(&fixture.published);
    request.validate_for_card(&fixture.published).unwrap();
    let altered = [
        hub_core::hub_card::HubCardUnsigned {
            account_id: hub_core::ids::AccountId::from_bytes([31; 32]),
            ..fixture.published.unsigned.clone()
        },
        hub_core::hub_card::HubCardUnsigned {
            manifest_id: hub_core::ids::ManifestId::from_bytes([32; 32]),
            ..fixture.published.unsigned.clone()
        },
        hub_core::hub_card::HubCardUnsigned {
            manifest_generation: fixture.manifest.id_body.generation + 1,
            ..fixture.published.unsigned.clone()
        },
        hub_core::hub_card::HubCardUnsigned {
            rotation_epoch: 2,
            ..fixture.published.unsigned.clone()
        },
        hub_core::hub_card::HubCardUnsigned {
            signer_device_id: hub_core::ids::DeviceId::from_bytes([33; 32]),
            ..fixture.published.unsigned.clone()
        },
        hub_core::hub_card::HubCardUnsigned {
            signer_device_generation: 2,
            ..fixture.published.unsigned.clone()
        },
        hub_core::hub_card::HubCardUnsigned {
            iroh_endpoint_id: IrohEndpointId::from_bytes([34; 32]),
            ..fixture.published.unsigned.clone()
        },
    ];
    for unsigned in altered {
        // These are deliberately untrusted incoming candidates. This gate
        // rejects their binding before crypto verification or any dial.
        let card = hub_core::hub_card::HubCard {
            unsigned,
            ..fixture.published.clone()
        };
        assert!(request.validate_for_card(&card).is_err());
    }
    assert_eq!(
        fixture
            .app
            .store()
            .governance()
            .persisted_frontier_token(fixture.root.account_id())
            .unwrap(),
        fixture.manifest.id_body.governance_heads.as_slice()
    );
}

#[test]
fn an_unknown_new_current_card_cannot_be_substituted_for_the_public_clients_old_pinned_card() {
    let fixture = Fixture::new();
    let old_request = fixture.request_for(&fixture.published);
    let new_current = fixture
        .device
        .sign_hub_card(hub_core::hub_card::HubCardUnsigned {
            rotation_epoch: 2,
            ..fixture.published.unsigned.clone()
        })
        .unwrap();
    // The replacement is valid under complete current governance. Rejection is
    // exact request binding, not a forged-signature or missing-proof artefact.
    hub_crypto::verify_hub_card(&new_current, &fixture.manifest).unwrap();
    assert!(
        select_current_public_card(
            &old_request,
            &new_current,
            &fixture.manifest,
            &fixture.device
        )
        .is_err()
    );
    let known_current_request = fixture.request_for(&new_current);
    assert_eq!(
        select_current_public_card(
            &known_current_request,
            &new_current,
            &fixture.manifest,
            &fixture.device
        )
        .unwrap(),
        new_current
    );
    assert_eq!(
        fixture
            .app
            .store()
            .hub_cards()
            .mailbox_poll_routes(
                fixture.root.account_id(),
                super::super::super::system_now_ms().unwrap()
            )
            .unwrap()
            .unwrap()
            .current(),
        &fixture.published,
        "pure client/server binding checks never install an unknown replacement"
    );
}

use hub_crypto::{EntropyError, EntropySource, VaultPassword};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};

use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[tokio::test]
async fn preparation_is_durable_idempotent_and_preserves_code_across_route_change() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("local-hub-card-test");
    assert!(matches!(
        app.import_account(MNEMONIC, InitialVaultProtector::Password(&password))
            .unwrap(),
        AccountInitializationOutcome::Ready(_)
    ));
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox_a = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[71; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route_a = DefaultMailboxRoute::from_endpoint_addr(mailbox_a.addr()).unwrap();

    let first = node
        .prepare_local_hub_card_with_entropy(&app, &route_a, 10, &mut PatternEntropy(81))
        .unwrap();
    let retry = node
        .prepare_local_hub_card_with_entropy(&app, &route_a, 11, &mut PatternEntropy(91))
        .unwrap();
    assert_eq!(retry.card(), first.card());
    assert_eq!(retry.friend_code(), first.friend_code());
    assert_eq!(first.card().unsigned.rotation_epoch, 1);
    assert!(!format!("{first:?}").contains(&first.friend_code().encode()));

    let mailbox_b = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[72; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route_b = DefaultMailboxRoute::from_endpoint_addr(mailbox_b.addr()).unwrap();
    let migrated = node
        .prepare_local_hub_card_with_entropy(&app, &route_b, 12, &mut PatternEntropy(101))
        .unwrap();
    assert_eq!(migrated.card().unsigned.rotation_epoch, 2);
    assert_eq!(migrated.friend_code(), first.friend_code());

    mailbox_a.close().await;
    mailbox_b.close().await;
    node.shutdown().await;
}

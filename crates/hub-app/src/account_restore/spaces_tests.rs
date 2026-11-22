#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;

fn address() -> IrohEndpointAddr {
    hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[3; 32]).public())
        .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap())
        .with_ip_addr("192.0.2.7:4433".parse().unwrap())
}

/// A device in privacy mode shares where a member is by relay only; otherwise its direct
/// addresses go too. Either way the restored side gets a dialable address back.
#[test]
fn privacy_mode_hints_are_relay_only() {
    let account = AccountId::from_bytes([1; 32]);
    let endpoint = IrohEndpointId::from_bytes(*address().id.as_bytes());
    let private = hint(account, endpoint, Some(&address()), true);
    assert!(private.direct_addresses.as_slice().is_empty());
    assert_eq!(
        private
            .relay_url
            .as_ref()
            .map(|url| url.as_str().to_owned()),
        Some("https://eu-1.relay.yappers.io/".to_owned())
    );
    let open = hint(account, endpoint, Some(&address()), false);
    assert_eq!(open.direct_addresses.len(), 1);
    let back = super::address(&private).unwrap();
    assert_eq!(back.ip_addrs().count(), 0);
    assert_eq!(back.relay_urls().count(), 1);
    assert!(super::address(&hint(account, endpoint, None, false)).is_none());
}

/// However many directory changes come within the debounce window, the recovery record is
/// republished once.
#[tokio::test(start_paused = true)]
async fn many_directory_changes_ask_for_one_republish() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(crate::InitialVaultProtector::Password(
        &hub_crypto::VaultPassword::new("space-recovery-debounce"),
    ))
    .unwrap();
    let republishes = || {
        app.account_restore
            .spaces
            .republishes
            .load(Ordering::Relaxed)
    };
    for _ in 0..50 {
        directory_changed(&app);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(republishes(), 0, "still inside the window");
    tokio::time::sleep(REPUBLISH_DEBOUNCE).await;
    assert_eq!(republishes(), 1);
    // A later change opens a new window.
    directory_changed(&app);
    tokio::time::sleep(REPUBLISH_DEBOUNCE + Duration::from_secs(1)).await;
    assert_eq!(republishes(), 2);
}

#[test]
fn sync_authority_fails_closed_until_full_account_rebuild() {
    let temp = tempfile::tempdir().unwrap();
    let app = hub_app::HubApp::open(Some(temp.path())).unwrap();
    assert!(matches!(
        app.authorize_sync_peer(
            hub_core::ids::AccountId::from_bytes([1; 32]),
            hub_core::ids::DeviceId::from_bytes([2; 32]),
            1,
            hub_core::ids::IrohEndpointId::from_bytes([3; 32]),
        ),
        Err(hub_app::SyncAuthorityStateError::AccountNotInstalled)
    ));
}

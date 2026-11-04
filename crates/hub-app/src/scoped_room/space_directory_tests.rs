//! Actual source-slot contention between directory writes for two Spaces.
use super::*;
use crate::InitialVaultProtector;
use hub_crypto::VaultPassword;

#[test]
fn an_occupied_directory_source_slot_retries_with_the_current_head() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = VaultPassword::new("directory-source-race");
    let account = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .account()
        .identity()
        .account_id();
    let device = Arc::new(app.unlock_local_device_password(&password, 1).unwrap());
    let now = hub_core::time::unix_now_ms_saturating();
    let first = app
        .scoped_rooms()
        .create_space(device.signing_device(), "first", now)
        .unwrap()
        .room_id;
    let second = app
        .scoped_rooms()
        .create_space(device.signing_device(), "second", now + 1)
        .unwrap()
        .room_id;
    let (first, second) = if first < second {
        (first, second)
    } else {
        (second, first)
    };
    let incarnation = governance::state(&app, second)
        .unwrap()
        .membership(account)
        .unwrap();
    let other = Arc::clone(&app);
    let other_device = Arc::clone(&device);
    BEFORE_DIRECTORY_PUBLICATION.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            other
                .scoped_rooms()
                .record_space_left(
                    other_device.signing_device(),
                    second,
                    incarnation,
                    now + 100,
                )
                .unwrap();
        }));
    });
    let result = app.scoped_rooms().reconcile_space_directory_for_rooms(
        device.signing_device(),
        now + 100,
        |_| Vec::new(),
        &mut BTreeSet::new(),
        [first, second],
    );
    assert!(result.is_ok(), "directory retry: {result:?}");
    let directory = app.scoped_rooms().space_directory().unwrap();
    assert!(
        directory.has_left(second, incarnation),
        "the competing write committed"
    );
    assert!(
        directory
            .entries()
            .iter()
            .any(|entry| entry.room_id == first),
        "the other Space's JOINED must be published despite the occupied slot"
    );
}

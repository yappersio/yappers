#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;

fn address_at(key: u8, ip: &str) -> IrohEndpointAddr {
    hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[key; 32]).public())
        .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap())
        .with_ip_addr(ip.parse().unwrap())
}

fn endpoint_of(address: &IrohEndpointAddr) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*address.id.as_bytes())
}

fn app() -> (Arc<HubApp>, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(crate::InitialVaultProtector::Password(
        &hub_crypto::VaultPassword::new("space-recovery"),
    ))
    .unwrap();
    (app, directory)
}

/// A device in privacy mode shares where a member is by relay only; otherwise its direct
/// addresses go too. A friend-sourced hint is read relay-only either way.
#[test]
fn privacy_mode_hints_are_relay_only() {
    let account = AccountId::from_bytes([1; 32]);
    let remote = address_at(3, "192.0.2.7:4433");
    let endpoint = endpoint_of(&remote);
    let private = hint(account, endpoint, Some(&remote), true);
    assert!(private.direct_addresses.as_slice().is_empty());
    assert_eq!(
        private
            .relay_url
            .as_ref()
            .map(|url| url.as_str().to_owned()),
        Some("https://eu-1.relay.yappers.io/".to_owned())
    );
    let open = hint(account, endpoint, Some(&remote), false);
    assert_eq!(open.direct_addresses.len(), 1);
    assert_eq!(super::address(&open, false).unwrap().ip_addrs().count(), 1);
    let friendly = super::address(&open, true).unwrap();
    assert_eq!(friendly.ip_addrs().count(), 0);
    assert_eq!(friendly.relay_urls().count(), 1);
    assert!(super::address(&hint(account, endpoint, None, false), false).is_none());
}

/// At the dial a recovered address keeps only what any stranger-named address may use: no
/// private or LAN address, only trusted relays, and relays alone in privacy mode.
#[test]
fn recovered_addresses_are_filtered_at_the_dial() {
    let trusted = |relay: &hub_net::IrohRelayUrl| relay.as_str().contains("yappers.io");
    let public = address_at(4, "9.9.9.9:4433")
        .with_ip_addr("192.168.1.20:4433".parse().unwrap())
        .with_relay_url("https://evil.example/".parse().unwrap());
    let open = dialable(public.clone(), false, trusted);
    assert_eq!(
        open.ip_addrs().copied().collect::<Vec<_>>(),
        vec!["9.9.9.9:4433".parse().unwrap()],
        "the LAN address is dropped"
    );
    assert_eq!(
        open.relay_urls().count(),
        1,
        "the untrusted relay is dropped"
    );
    let private = dialable(public, true, trusted);
    assert_eq!(private.ip_addrs().count(), 0);
    assert_eq!(private.relay_urls().count(), 1);
}

/// Each source keeps to its share of the address map: a friend never replaces an address the
/// account's own sources gave, and one friend cannot fill the friends' share.
#[test]
fn every_source_keeps_to_its_share_of_addresses() {
    let state = SpaceRecoveryState::default();
    let own = address_at(5, "203.0.113.5:1");
    let endpoint = endpoint_of(&own);
    state.remember(endpoint, own.clone(), Owner::Account, Learned::Named);
    let friend = Owner::Friend(AccountId::from_bytes([6; 32]));
    state.remember(
        endpoint,
        address_at(5, "203.0.113.6:1"),
        friend,
        Learned::Replied,
    );
    assert_eq!(state.address(endpoint), Some(own));
    for index in 0..(FRIEND_ADDRESSES as u32 + 10) {
        let mut key = [7; 32];
        key[..4].copy_from_slice(&index.to_be_bytes());
        let address = hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&key).public())
            .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap());
        state.remember(endpoint_of(&address), address, friend, Learned::Named);
    }
    let held = state.addresses.lock().unwrap();
    assert_eq!(
        held.values()
            .filter(|(_, owner, _)| *owner == friend)
            .count(),
        FRIEND_ADDRESSES
    );
}

fn entry(room: u8, first: AccountId) -> SpaceRecoveryEntry {
    SpaceRecoveryEntry {
        room_id: RoomId::from_bytes([room; 32]),
        membership_operation_id: RoomOperationId::from_bytes([room; 32]),
        kind: hub_core::room_scoped_control::SpaceKind::SPACE,
        joined_at_ms: 0,
        hints: BoundedVec::new(vec![hint(
            first,
            IrohEndpointId::from_bytes([room; 32]),
            None,
            true,
        )])
        .unwrap(),
    }
}

/// Finding 4: a friend's answer may name only itself as a hint until the
/// candidate's governance verifies; later identities are not dialed.
#[test]
fn a_friend_cannot_volunteer_third_party_dial_targets() {
    let (app, _dir) = app();
    let friend = AccountId::from_bytes([8; 32]);
    let stranger = AccountId::from_bytes([9; 32]);
    let mut value = entry(7, friend);
    value.hints = BoundedVec::new(vec![
        hint(friend, IrohEndpointId::from_bytes([7; 32]), None, true),
        hint(stranger, IrohEndpointId::from_bytes([9; 32]), None, true),
    ])
    .unwrap();
    let directory = SpaceRecoveryDirectory::from_entries(vec![value]).unwrap();
    assert_eq!(
        merge(&app, &directory, SpacesSource::Friend(friend), None),
        1
    );
    let candidates = candidates_for(&app, RoomId::from_bytes([7; 32]));
    assert_eq!(candidates.len(), 1);
    assert_eq!(
        candidates[0].1,
        vec![(friend, IrohEndpointId::from_bytes([7; 32]))],
        "only the friend's own hint is kept"
    );
    assert!(
        app.account_restore
            .spaces
            .address(IrohEndpointId::from_bytes([9; 32]))
            .is_none(),
        "the third party's address is not remembered"
    );
}

/// A friend's answer becomes candidates only, never directory records: entries that do not
/// name the friend first are refused, one friend holds at most its share, and nothing reaches
/// the account's signed directory.
#[test]
fn a_friend_cannot_inject_more_than_its_share_or_touch_the_directory() {
    let (app, _dir) = app();
    let friend = AccountId::from_bytes([8; 32]);
    let other = AccountId::from_bytes([9; 32]);
    let flood = SpaceRecoveryDirectory::from_entries(
        (0..=255_u8)
            .map(|room| entry(room, friend))
            .chain([{
                // Names someone else first: refused.
                let mut foreign = entry(1, other);
                foreign.membership_operation_id = RoomOperationId::from_bytes([0xaa; 32]);
                foreign
            }])
            .collect(),
    )
    .unwrap();
    let added = merge(&app, &flood, SpacesSource::Friend(friend), None);
    assert_eq!(added, FRIEND_CANDIDATES);
    assert_eq!(candidates_for(&app, RoomId::from_bytes([1; 32])).len(), 1);
    let more = SpaceRecoveryDirectory::from_entries(
        (0..=255_u8)
            .map(|room| {
                let mut entry = entry(room, friend);
                entry.membership_operation_id = RoomOperationId::from_bytes([room ^ 0xff; 32]);
                entry
            })
            .collect(),
    )
    .unwrap();
    assert_eq!(
        merge(&app, &more, SpacesSource::Friend(friend), None),
        0,
        "the share is full"
    );
    assert!(
        crate::scoped_room::local_space_directory(&app)
            .unwrap()
            .entries()
            .is_empty(),
        "no candidate is signed into the directory"
    );
}

/// One friend's answer naming `endpoint` as its own hint for `room`.
fn naming(room: u8, friend: AccountId, endpoint: IrohEndpointId) -> SpaceRecoveryDirectory {
    let mut value = entry(room, friend);
    value.hints = BoundedVec::new(vec![hint(friend, endpoint, None, true)]).unwrap();
    SpaceRecoveryDirectory::from_entries(vec![value]).unwrap()
}

/// Claim 7 (external review): a friend's answer names a hint endpoint the restored device
/// cannot check. One friend naming another friend's endpoint as its own must not replace the
/// address that friend gave, and the address a reply came over is kept only for the endpoint
/// that replied: never filed under a different endpoint id.
#[test]
fn a_friend_cannot_poison_another_endpoints_address() {
    let (app, _dir) = app();
    let alice = AccountId::from_bytes([8; 32]);
    let bob = AccountId::from_bytes([9; 32]);
    let alice_at = address_at(10, "203.0.113.10:1");
    let alice_endpoint = endpoint_of(&alice_at);
    merge(
        &app,
        &naming(7, alice, alice_endpoint),
        SpacesSource::Friend(alice),
        Some(&alice_at),
    );
    let held = app.account_restore.spaces.address(alice_endpoint).unwrap();
    assert_eq!(held.id, alice_at.id);

    // Bob answers over his own endpoint and claims Alice's endpoint as his.
    let bob_at = address_at(11, "203.0.113.11:1");
    merge(
        &app,
        &naming(8, bob, alice_endpoint),
        SpacesSource::Friend(bob),
        Some(&bob_at),
    );
    let held = app.account_restore.spaces.address(alice_endpoint).unwrap();
    assert_eq!(
        held.id, alice_at.id,
        "another friend replaced the address of Alice's endpoint"
    );

    // An endpoint nobody holds yet never gets the replying endpoint's address either.
    let elsewhere = IrohEndpointId::from_bytes([0x5a; 32]);
    merge(
        &app,
        &naming(9, bob, elsewhere),
        SpacesSource::Friend(bob),
        Some(&bob_at),
    );
    assert!(
        app.account_restore
            .spaces
            .address(elsewhere)
            .is_none_or(|address| endpoint_of(&address) == elsewhere),
        "the replying endpoint's address was filed under another endpoint"
    );
}

/// A candidate that never verifies expires, on disk too; one the directory settles goes.
#[test]
fn a_stale_candidate_expires() {
    let (app, _dir) = app();
    let directory = SpaceRecoveryDirectory::from_entries(vec![
        entry(1, AccountId::from_bytes([2; 32])),
        entry(2, AccountId::from_bytes([2; 32])),
    ])
    .unwrap();
    merge(&app, &directory, SpacesSource::MailboxRecord, None);
    assert_eq!(candidate_rooms(&app).len(), 2);
    let data_dir = app.store().data_dir().to_path_buf();
    app.account_restore
        .spaces
        .with_candidates(&data_dir, |candidates| {
            candidates[0].added_at_ms = 0;
        });
    assert_eq!(
        candidate_rooms(&app).len(),
        1,
        "an expired candidate is not fetched"
    );
    settle(&app, |room, _| room == RoomId::from_bytes([2; 32]));
    assert!(candidate_rooms(&app).is_empty());
    assert!(load(&data_dir).is_empty(), "the file follows");
}

/// Candidates outlive a restart before they verify.
#[test]
fn candidates_survive_a_restart() {
    let (app, dir) = app();
    let directory =
        SpaceRecoveryDirectory::from_entries(vec![entry(3, AccountId::from_bytes([2; 32]))])
            .unwrap();
    merge(&app, &directory, SpacesSource::MailboxRecord, None);
    drop(app);
    let reopened = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert_eq!(
        candidate_rooms(&reopened),
        BTreeSet::from([RoomId::from_bytes([3; 32])])
    );
}

/// However many directory changes come within the debounce window, the recovery record is
/// republished once.
#[tokio::test(start_paused = true)]
async fn many_directory_changes_ask_for_one_republish() {
    let (app, _dir) = app();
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

/// Review (brick-start, claim 5): a words-only restore keeps its recovery record's Spaces
/// before its identity exists, so a retry that skips the install after the identity commit
/// still has them. The account it restores is the local one then and never a hint; an abandoned
/// restore drops them, since they belong to no account on this device.
#[tokio::test]
async fn a_pending_restore_keeps_its_spaces_before_its_identity_and_an_abandon_drops_them() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let mnemonic = hub_crypto::AccountMnemonic::generate(&mut hub_crypto::OsEntropy).unwrap();
    let password = hub_crypto::VaultPassword::new("pending restore spaces");
    let words = mnemonic.expose_words();
    app.import_account(
        words.as_str(),
        crate::InitialVaultProtector::Password(&password),
    )
    .unwrap();
    assert!(app.store().local_identity().unwrap().is_none());
    let restored = app
        .store()
        .pending_account_restore()
        .unwrap()
        .unwrap()
        .account_id;
    let other = AccountId::from_bytes([2; 32]);
    let mut own = entry(5, restored);
    own.hints = BoundedVec::new(vec![
        hint(restored, IrohEndpointId::from_bytes([5; 32]), None, true),
        hint(other, IrohEndpointId::from_bytes([6; 32]), None, true),
    ])
    .unwrap();
    let recovered = SpaceRecoveryDirectory::from_entries(vec![own]).unwrap();
    merge(&app, &recovered, SpacesSource::MailboxRecord, None);
    merge(&app, &recovered, SpacesSource::MailboxRecord, None);
    let room = RoomId::from_bytes([5; 32]);
    let held = candidates_for(&app, room);
    assert_eq!(held.len(), 1, "a repeated merge keeps the candidate once");
    assert_eq!(
        held[0].1,
        vec![(other, IrohEndpointId::from_bytes([6; 32]))],
        "the restored account is never its own hint"
    );
    drop(held);
    let data_dir = app.store().data_dir().to_path_buf();
    assert_eq!(load(&data_dir).len(), 1, "the candidate is on disk");

    app.abandon_account_restore().await.unwrap();
    assert!(candidate_rooms(&app).is_empty());
    assert!(load(&data_dir).is_empty(), "the file follows");
}

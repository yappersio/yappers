//! What a finished restore leaves behind: an account with several devices and a friend, a words
//! restore on a further device, the end of its search, and a second words restore the friend must
//! be able to help. Each device of the account is its own store ([`device`]); each start of one
//! runs what a network start runs: the grants due, then the discovery beside the network.
use super::*;
use hub_core::restore_locator::RESTORE_SEAL_GENERATIONS;
use hub_crypto::RestoreRecordKind;

const HOUR_MS: u64 = 60 * 60 * 1_000;
/// The first seal generation of the epoch after the first one.
const NEXT_EPOCH: u32 = RESTORE_SEAL_GENERATIONS;

/// One more device of Alice's account: the same words, its own store, Bob an accepted friend.
async fn device() -> LocalAccount {
    friends().await.alice
}

async fn bind(byte: u8) -> IrohEndpoint {
    hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[byte; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap()
}

fn id_of(endpoint: &IrohEndpoint) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*endpoint.id().as_bytes())
}

/// The grants a start of `device` signs and queues now.
fn grants_at_start(device: &LocalAccount) -> Vec<SignedRestoreRendezvousGrant> {
    let locator_key = secrets(ALICE_WORDS).locator_key();
    if !GrantIssuer::due(&device.app, device.account_id, locator_key) {
        return Vec::new();
    }
    let root = alice_root(device);
    let Some(mut issuer) = GrantIssuer::prepare(&device.app, device.account_id, &root) else {
        return Vec::new();
    };
    let signed = issuer.pending.clone();
    let queued = issuer.hand_out(
        &device.app,
        &device.device,
        device.account_id,
        unix_now_ms_saturating(),
    );
    assert_eq!(queued.len(), signed.len());
    signed
}

/// `signed` reaches `friend`: what its receipt does (`hub_store`'s `prepare_restore`, then
/// `keep_held_grant_in_write`). The fixture's devices share one device key, so their packets
/// would replay each other's sequence numbers; the packet lane itself is tested above.
fn receive(friend: &LocalAccount, signed: &SignedRestoreRendezvousGrant) {
    hub_crypto::verify_restore_rendezvous_grant(signed).unwrap();
    assert_eq!(signed.grant.holder, friend.account_id);
    let sealed =
        hub_crypto::seal_rendezvous_grant(&friend.device, &signed.grant, &mut OsEntropy).unwrap();
    friend
        .app
        .store()
        .keep_restore_rendezvous_grant(&sealed)
        .unwrap();
}

/// One network start of `device`: the grants due go to `friend`, then the discovery runs until
/// it has settled.
async fn start(device: &LocalAccount, registry: &Arc<CountingRegistry>, friend: &LocalAccount) {
    for grant in grants_at_start(device) {
        receive(friend, &grant);
    }
    run_discovery(device, registry).await;
}

async fn run_discovery(device: &LocalAccount, registry: &Arc<CountingRegistry>) {
    device
        .app
        .short_codes()
        .use_registry(Arc::clone(registry) as Arc<dyn ShortCodeRegistry>);
    let endpoint = bind(0x71).await;
    let discovery = FriendRecoveryDiscovery::spawn_with_lookup_delay(
        &device.app,
        endpoint.clone(),
        EndpointMode::LocalOnly,
        device.account_id,
        Arc::clone(&device.device),
        (None, Some(Arc::new(secrets(ALICE_WORDS)))),
        NO_PACING,
    );
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    discovery.shutdown().await;
    endpoint.close().await;
}

/// What the relays hold under the account's locator key.
async fn on_the_relays(registry: &CountingRegistry) -> Option<RestoreRecordKind> {
    let key = secrets(ALICE_WORDS).locator_key();
    let packet = registry.memory.resolve_packet(&key).await.unwrap()?;
    let record = restore_locator_record(&packet, &key).unwrap();
    hub_crypto::restore_record_kind(&record.sealed)
}

/// Puts a locator sealed at `generation` and issued `age_ms` ago on the relays, as the last one
/// a restore published; it lived for the two hours a search's locator does.
async fn leave_locator(registry: &CountingRegistry, generation: u32, age_ms: u64) {
    let words = secrets(ALICE_WORDS);
    let issued = unix_now_ms_saturating() - age_ms;
    let mut body = locator(words.account_id(), [0x31; 32], endpoint_id(0x32), issued);
    body.expires_at_ms = issued + hub_core::restore_locator::RESTORE_LOCATOR_MAX_LIFETIME_MS;
    let packet = words
        .sign_locator_packet(&body, generation, &mut OsEntropy)
        .unwrap();
    registry.memory.publish_packet(&packet).await.unwrap();
}

/// The first phase of a words restore on `device`, as `runtime::words` runs it: the generation
/// its locator was sealed at.
async fn words_restore(
    device: &LocalAccount,
    registry: &CountingRegistry,
    claimant: &IrohEndpoint,
) -> u32 {
    continue_after_words_restore(&device.app, None);
    let words = secrets(ALICE_WORDS);
    let (_, generation) = crate::account_restore::runtime::publish_locator(
        &registry.memory,
        &words,
        claimant,
        (words.account_id(), id_of(claimant)),
        [9; 32],
        RESTORE_LOCATOR_LIFETIME_MS,
        None,
        None,
    )
    .await
    .expect("the locator went out");
    continue_after_words_restore(&device.app, Some(generation));
    generation
}

async fn look_up(
    registry: &Arc<CountingRegistry>,
    grant: &RestoreRendezvousGrant,
) -> Result<Option<RestoreLocatorBody>, ShortCodeRegistryError> {
    live_locator(Arc::clone(registry) as Arc<dyn ShortCodeRegistry>, grant).await
}

/// Two devices of Alice's that granted Bob weeks ago, and what they parked then.
async fn two_devices_and_a_friend(
    registry: &Arc<CountingRegistry>,
) -> (LocalAccount, LocalAccount, LocalAccount) {
    let Friends { alice: first, bob } = friends().await;
    let second = device().await;
    let words = secrets(ALICE_WORDS);
    let parked = words
        .sign_generation_packet(0, unix_now_ms_saturating() - 20 * 24 * HOUR_MS)
        .unwrap();
    for device in [&first, &second] {
        for grant in grants_at_start(device) {
            receive(&bob, &grant);
        }
        assert!(
            device
                .app
                .store()
                .keep_restore_parked_packet(0, &parked)
                .unwrap()
        );
    }
    registry.memory.publish_packet(&parked).await.unwrap();
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, 0);
    (first, second, bob)
}

/// The whole story, with the restored device lost after its search: its last locator is what the
/// relays keep, and the friend already holds the restored device's grant of the next epoch. The
/// friend's lookups are quiet, the account's other devices put the record right, and a second
/// words restore seals where the friend can open it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_words_restore_is_helped_after_the_first_ones_device_is_gone() {
    let registry = Arc::new(CountingRegistry::default());
    let (first, second, bob) = two_devices_and_a_friend(&registry).await;

    let third = device().await;
    let claimant = bind(0x72).await;
    assert_eq!(words_restore(&third, &registry, &claimant).await, 0);
    assert!(
        look_up(&registry, &held_by_bob(&bob, &first).unwrap())
            .await
            .unwrap()
            .is_some(),
        "the friend finds the first restore"
    );
    // The restored device knows Bob again and grants him at its new epoch. Its search ends, and
    // it is gone before it parks.
    for grant in grants_at_start(&third) {
        receive(&bob, &grant);
    }
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, NEXT_EPOCH);
    registry.memory.clear();
    leave_locator(&registry, 0, 3 * HOUR_MS).await;

    assert_eq!(
        look_up(&registry, &held_by_bob(&bob, &first).unwrap()).await,
        Ok(None),
        "a dead locator is no restore, whatever it was sealed at"
    );

    start(&first, &registry, &bob).await;
    start(&second, &registry, &bob).await;
    assert_eq!(
        on_the_relays(&registry).await,
        Some(RestoreRecordKind::Parked(NEXT_EPOCH)),
        "the account's other devices park where the restored one went on"
    );

    let fourth = device().await;
    let claimant_again = bind(0x73).await;
    words_restore(&fourth, &registry, &claimant_again).await;
    assert!(
        look_up(&registry, &held_by_bob(&bob, &first).unwrap())
            .await
            .unwrap()
            .is_some(),
        "the friend finds the second restore"
    );
    claimant.close().await;
    claimant_again.close().await;
}

/// The restored device lives on and parks its new epoch, but the friend's last grant came from a
/// device that stayed behind. That device learns the new generation and grants the friend anew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sibling_left_behind_learns_the_generation_and_grants_again() {
    let registry = Arc::new(CountingRegistry::default());
    let (first, _second, bob) = two_devices_and_a_friend(&registry).await;
    let words = secrets(ALICE_WORDS);
    let packet = words
        .sign_generation_packet(NEXT_EPOCH, unix_now_ms_saturating() - 24 * HOUR_MS)
        .unwrap();
    registry.memory.publish_packet(&packet).await.unwrap();
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, 0);

    start(&first, &registry, &bob).await;
    assert_eq!(
        first.app.store().restore_seal_generation().unwrap(),
        NEXT_EPOCH,
        "the sibling moved to the account's generation"
    );
    start(&first, &registry, &bob).await;
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, NEXT_EPOCH);

    let restored = device().await;
    let claimant = bind(0x74).await;
    words_restore(&restored, &registry, &claimant).await;
    assert!(
        look_up(&registry, &held_by_bob(&bob, &first).unwrap())
            .await
            .unwrap()
            .is_some()
    );
    claimant.close().await;
}

/// A grant that was under way while a newer one arrived does not take its place.
#[tokio::test]
async fn an_older_grant_arriving_late_does_not_replace_a_newer_one() {
    let Friends { alice: first, bob } = friends().await;
    let late = grants_at_start(&first);
    assert_eq!(late.len(), 1);
    let restored = device().await;
    continue_after_words_restore(&restored.app, Some(0));
    for grant in grants_at_start(&restored) {
        receive(&bob, &grant);
    }
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, NEXT_EPOCH);
    receive(&bob, &late[0]);
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, NEXT_EPOCH);
}

/// A device that restored under an earlier build, already sent its grant, and whose friend was
/// then given a sibling's older one: the update alone makes it grant once more, and only once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_device_grants_once_more_after_the_update() {
    let registry = Arc::new(CountingRegistry::default());
    let Friends { alice: first, bob } = friends().await;
    let restored = device().await;
    continue_after_words_restore(&restored.app, Some(0));
    assert_eq!(grants_at_start(&restored).len(), 1);
    for grant in grants_at_start(&first) {
        receive(&bob, &grant);
    }
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, 0);

    assert!(grants_at_start(&restored).is_empty(), "nothing was due");
    run_discovery(&restored, &registry).await;
    start(&restored, &registry, &bob).await;
    assert_eq!(held_by_bob(&bob, &first).unwrap().generation, NEXT_EPOCH);
    assert!(
        grants_at_start(&restored).is_empty(),
        "the repair happens once, and a parked account opens no root at the start"
    );
}

/// The generation is learned from the relays: a friend a sibling granted there, and this device
/// never did, is still revoked when this device removes it. Its grant opens no later restore.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_friend_only_a_sibling_granted_is_revoked_by_this_device() {
    let registry = Arc::new(CountingRegistry::default());
    let Friends { alice: first, bob } = friends().await;
    let restored = device().await;
    continue_after_words_restore(&restored.app, Some(0));
    for grant in grants_at_start(&restored) {
        receive(&bob, &grant);
    }
    run_discovery(&restored, &registry).await;
    let kept = held_by_bob(&bob, &first).unwrap();
    assert_eq!(kept.generation, NEXT_EPOCH);

    // The first device follows, and grants nobody before Bob goes.
    run_discovery(&first, &registry).await;
    assert_eq!(
        first.app.store().restore_seal_generation().unwrap(),
        NEXT_EPOCH
    );
    first
        .app
        .friend_private_decisions()
        .remove_friend(&first.device, bob.account_id, unix_now_ms_saturating())
        .unwrap();
    run_discovery(&first, &registry).await;
    assert_eq!(
        on_the_relays(&registry).await,
        Some(RestoreRecordKind::Parked(NEXT_EPOCH + 1))
    );
    let lost = device().await;
    let claimant = bind(0x75).await;
    assert_eq!(
        words_restore(&lost, &registry, &claimant).await,
        NEXT_EPOCH + 1
    );
    assert!(look_up(&registry, &kept).await.is_err());
    claimant.close().await;
}

/// This device removed Bob while it was behind; a sibling that had not heard of it had moved on
/// and granted Bob there. Whichever comes first, the record ends past Bob's grant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_made_while_behind_goes_past_the_siblings_generation() {
    for sibling_at in [1, NEXT_EPOCH, NEXT_EPOCH + 3] {
        let registry = Arc::new(CountingRegistry::default());
        let Friends { alice: first, bob } = friends().await;
        assert_eq!(grants_at_start(&first).len(), 1);
        let words = secrets(ALICE_WORDS);
        let kept = words
            .grant_for_until(
                bob.account_id,
                unix_now_ms_saturating() + HOUR_MS,
                sibling_at,
            )
            .unwrap();
        first
            .app
            .friend_private_decisions()
            .remove_friend(&first.device, bob.account_id, unix_now_ms_saturating())
            .unwrap();
        assert_eq!(first.app.store().restore_seal_generation().unwrap(), 1);
        let parked = words
            .sign_generation_packet(sibling_at, unix_now_ms_saturating())
            .unwrap();
        registry.memory.publish_packet(&parked).await.unwrap();

        run_discovery(&first, &registry).await;
        assert_eq!(
            on_the_relays(&registry).await,
            Some(RestoreRecordKind::Parked(sibling_at + 1))
        );
        // Later starts settle there: the generation does not climb on its own.
        for _ in 0..2 {
            run_discovery(&first, &registry).await;
        }
        assert_eq!(
            on_the_relays(&registry).await,
            Some(RestoreRecordKind::Parked(sibling_at + 1))
        );
        let lost = device().await;
        let claimant = bind(0x76).await;
        words_restore(&lost, &registry, &claimant).await;
        assert!(look_up(&registry, &kept).await.is_err());
        claimant.close().await;
    }
}

/// A relay that serves an older record, or none, never lowers the generation; one that does not
/// answer decides nothing, and nothing is signed over what it may hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_record_never_lowers_the_generation_and_a_failed_read_signs_nothing() {
    let first = device().await;
    first
        .app
        .store()
        .raise_restore_seal_generation(NEXT_EPOCH + 2)
        .unwrap();
    let unreadable = Arc::new(CountingRegistry {
        unreadable: true,
        ..CountingRegistry::default()
    });
    run_discovery(&first, &unreadable).await;
    assert_eq!(unreadable.published.load(AtomicOrdering::SeqCst), 0);
    assert_eq!(first.app.store().restore_parked_packet().unwrap(), None);
    assert_eq!(
        unreadable.lookups.load(AtomicOrdering::SeqCst),
        1,
        "a failed look is not repeated at once"
    );

    for older in [None, Some(0), Some(NEXT_EPOCH)] {
        let registry = Arc::new(CountingRegistry::default());
        if let Some(older) = older {
            let packet = secrets(ALICE_WORDS)
                .sign_generation_packet(older, unix_now_ms_saturating())
                .unwrap();
            registry.memory.publish_packet(&packet).await.unwrap();
        }
        run_discovery(&first, &registry).await;
        assert_eq!(
            on_the_relays(&registry).await,
            Some(RestoreRecordKind::Parked(NEXT_EPOCH + 2)),
            "served {older:?}"
        );
        assert_eq!(
            first.app.store().restore_seal_generation().unwrap(),
            NEXT_EPOCH + 2
        );
    }
}

/// A restore that runs on another device keeps its locator while the account's other devices
/// start, and the friend's lookup still finds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_restore_is_left_alone_by_the_other_devices() {
    let registry = Arc::new(CountingRegistry::default());
    let (first, _second, bob) = two_devices_and_a_friend(&registry).await;
    let third = device().await;
    let claimant = bind(0x77).await;
    words_restore(&third, &registry, &claimant).await;
    start(&first, &registry, &bob).await;
    assert_eq!(
        on_the_relays(&registry).await,
        Some(RestoreRecordKind::Locator(0))
    );
    assert_eq!(registry.published.load(AtomicOrdering::SeqCst), 0);
    assert!(
        look_up(&registry, &held_by_bob(&bob, &first).unwrap())
            .await
            .unwrap()
            .is_some()
    );
    claimant.close().await;
}

/// The restored device parks as soon as its own search is over, without waiting for its last
/// locator to expire.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_restored_device_replaces_its_own_locator_once_its_search_is_over() {
    let registry = Arc::new(CountingRegistry::default());
    let third = device().await;
    // The endpoint `run_discovery` runs on.
    let claimant = bind(0x71).await;
    words_restore(&third, &registry, &claimant).await;
    claimant.close().await;
    run_discovery(&third, &registry).await;
    assert_eq!(
        on_the_relays(&registry).await,
        Some(RestoreRecordKind::Parked(NEXT_EPOCH))
    );
}

/// A start whose record stands reads it once and writes nothing; the hourly write is the one
/// there always was, of the same packet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_costs_one_read_while_the_record_stands() {
    let registry = Arc::new(CountingRegistry::default());
    let first = device().await;
    run_discovery(&first, &registry).await;
    let parked = first.app.store().restore_parked_packet().unwrap();
    assert!(parked.is_some());
    let counted = |registry: &CountingRegistry| {
        (
            registry.lookups.load(AtomicOrdering::SeqCst),
            registry.published.load(AtomicOrdering::SeqCst),
        )
    };
    assert_eq!(counted(&registry), (1, 1));
    run_discovery(&first, &registry).await;
    assert_eq!(counted(&registry), (2, 1));
    assert_eq!(first.app.store().restore_parked_packet().unwrap(), parked);
}

/// Grants signed before the device followed a newer generation are neither sent nor counted as
/// sent.
#[tokio::test]
async fn grants_signed_before_the_generation_moved_are_not_sent() {
    let Friends { alice, bob: _bob } = friends().await;
    let root = alice_root(&alice);
    let mut issuer = GrantIssuer::prepare(&alice.app, alice.account_id, &root).unwrap();
    alice
        .app
        .store()
        .raise_restore_seal_generation(NEXT_EPOCH)
        .unwrap();
    assert!(
        issuer
            .hand_out(&alice.app, &alice.device, alice.account_id, 2_000)
            .is_empty()
    );
    assert!(issuer.is_done());
    let signed = grants_at_start(&alice);
    assert_eq!(signed.len(), 1);
    assert_eq!(signed[0].grant.generation, NEXT_EPOCH);
}

/// A restore whose words phase ended before its read answered: the search's first read moves the
/// account past the epoch the relays name, and a friend removed since the restore stays out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_search_moves_the_account_on_when_the_words_phase_could_not() {
    use crate::account_restore::backup_search::publish_first_for_test;
    // The account's store, and the generation the search must seal at.
    for (store_at, sealed_at) in [(NEXT_EPOCH, NEXT_EPOCH), (NEXT_EPOCH + 1, NEXT_EPOCH + 1)] {
        let registry = Arc::new(CountingRegistry::default());
        let words = secrets(ALICE_WORDS);
        let parked = words
            .sign_generation_packet(NEXT_EPOCH, unix_now_ms_saturating() - HOUR_MS)
            .unwrap();
        registry.memory.publish_packet(&parked).await.unwrap();
        let restored = device().await;
        restored
            .app
            .store()
            .raise_restore_seal_generation(store_at)
            .unwrap();
        let endpoint = bind(0x78).await;
        let sealed = publish_first_for_test(
            &restored.app,
            Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>,
            endpoint.clone(),
            Arc::new(secrets(ALICE_WORDS)),
            Arc::clone(&restored.device),
        )
        .await;
        assert_eq!(sealed, Some(sealed_at));
        assert_eq!(
            restored.app.store().restore_seal_generation().unwrap(),
            2 * NEXT_EPOCH
        );
        endpoint.close().await;
    }
}

/// The rule by itself, for every record a device can see: it never goes below its own
/// generation, and after a revocation it ends above whatever the record shows.
#[test]
fn the_parked_generation_never_goes_down_and_a_revocation_goes_past_the_record() {
    use crate::account_restore::parked_record::{Seen, parked_generation};
    let last = NEXT_EPOCH - 1;
    let points = [0, 1, 5, last, NEXT_EPOCH, NEXT_EPOCH + 1, 3 * NEXT_EPOCH];
    for own in points {
        assert_eq!(parked_generation(own, false, Seen::Nothing), Some(own));
        for shown in points {
            let ended = |ours| Seen::Ended {
                generation: shown,
                ours,
            };
            for seen in [
                Seen::Parked(shown),
                Seen::Running(shown),
                ended(true),
                ended(false),
            ] {
                let quiet = parked_generation(own, false, seen);
                assert!(quiet.is_none_or(|parked| parked >= own));
                let revoked = parked_generation(own, true, seen).unwrap();
                assert!(revoked >= own && revoked > shown);
            }
            assert_eq!(
                parked_generation(own, false, Seen::Running(shown)),
                (own > shown).then_some(own),
                "a running restore stays unless a revocation is above it"
            );
            assert_eq!(
                parked_generation(own, false, ended(false)),
                Some(own.max(epoch_after(shown))),
                "the restored device went on in the next epoch"
            );
        }
    }
}

/// The watch says what it found once, and again when that changed; other lookups always do.
#[test]
fn the_watch_speaks_only_when_its_finding_changed() {
    let mut last = LastOutcomes::new();
    let quiet = Ok(ProbeOutcome::NoRestore);
    assert!(worth_saying(&mut last, peer(1), ProbeCause::Startup, quiet));
    assert!(!worth_saying(&mut last, peer(1), ProbeCause::Watch, quiet));
    assert!(worth_saying(&mut last, peer(2), ProbeCause::Watch, quiet));
    assert!(!worth_saying(&mut last, peer(1), ProbeCause::Watch, quiet));
    let failed = Err(ShortCodeRegistryError::Unreachable);
    assert!(worth_saying(&mut last, peer(1), ProbeCause::Watch, failed));
    assert!(!worth_saying(&mut last, peer(1), ProbeCause::Watch, failed));
    assert!(worth_saying(&mut last, peer(1), ProbeCause::Watch, quiet));
    assert!(worth_saying(
        &mut last,
        peer(1),
        ProbeCause::FailedDelivery,
        quiet
    ));
}

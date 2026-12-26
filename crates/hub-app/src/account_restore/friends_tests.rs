//! Friend-assisted restore: the lookup schedule, the restoring side's admission, privacy-mode
//! hints, and, over two accepted friends, the grant hand-out and the evidence-only lookups.
//! The two-friend fixture is a trimmed copy of `profile_publication::tests`' own, per the
//! convention of copying rather than sharing across sibling test modules.

use super::*;
use hub_core::{
    friend::{FriendDisplayName, FriendPacketBody},
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    manifest::{DirectAddresses, ManifestProofBytes, RelayUrls},
};
use hub_crypto::{
    AccountMnemonic, DeviceRecoveryMaterial, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, VaultRecord,
};
use hub_net::{FriendControlBody, short_code_registry::MemoryShortCodeRegistry};
use hub_store::{InitialIdentity, OutboxDelivery};
use hub_viewbase::validate_complete_governance;
use std::{
    sync::atomic::{AtomicUsize, Ordering as AtomicOrdering},
    time::Duration,
};
use tempfile::TempDir;

use crate::{
    AccountContactState, CurrentManifestAuthority, FriendPacketIngress, FriendRequestIngress,
    HubApp,
};

const ALICE_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const MALLORY_WORDS: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";

fn peer(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn endpoint_id(seed: u8) -> IrohEndpointId {
    IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&[seed; 32])
            .public()
            .as_bytes(),
    )
}

fn secrets(words: &str) -> RestoreRendezvousSecrets {
    AccountMnemonic::import(words)
        .unwrap()
        .derive_restore_rendezvous()
        .unwrap()
}

// -- The lookup schedule --

/// A probe happens only when admitted, and each empty lookup doubles the wait, across a
/// restart: the waits are kept on disk with the run of empty lookups.
#[test]
fn a_lookup_waits_and_backs_off_across_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let start = 1_000_000;
    let mut schedule = ProbeSchedule::load(directory.path(), start);
    assert!(schedule.admit(
        peer(1),
        start,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    assert!(
        !schedule.admit(
            peer(1),
            start + 1,
            ProbeCause::FailedDelivery,
            MIN_PROBES_PER_WINDOW
        ),
        "a second failed delivery does not look the friend up again"
    );
    schedule.record(peer(1), false);
    schedule.store(directory.path()).unwrap();

    let mut restarted = ProbeSchedule::load(directory.path(), start + 2);
    assert!(
        !restarted.admit(
            peer(1),
            start + PROBE_BASE_COOLDOWN_MS - 1,
            ProbeCause::FailedDelivery,
            MIN_PROBES_PER_WINDOW,
        ),
        "a restart keeps the wait"
    );
    assert!(restarted.admit(
        peer(2),
        start + 2,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    let second = start + PROBE_BASE_COOLDOWN_MS;
    assert!(restarted.admit(
        peer(1),
        second,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    restarted.record(peer(1), false);
    restarted.store(directory.path()).unwrap();

    let mut restarted = ProbeSchedule::load(directory.path(), second + 1);
    assert!(
        !restarted.admit(
            peer(1),
            second + 2 * PROBE_BASE_COOLDOWN_MS - 1,
            ProbeCause::FailedDelivery,
            MIN_PROBES_PER_WINDOW,
        ),
        "an empty lookup doubled the next wait, and the restart kept it"
    );
    let third = second + 2 * PROBE_BASE_COOLDOWN_MS;
    assert!(restarted.admit(
        peer(1),
        third,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    restarted.record(peer(1), true);
    assert!(!restarted.admit(
        peer(1),
        third + 4 * PROBE_BASE_COOLDOWN_MS - 1,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW,
    ));
    let fourth = third + 4 * PROBE_BASE_COOLDOWN_MS;
    assert!(restarted.admit(
        peer(1),
        fourth,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    assert!(
        restarted.admit(
            peer(1),
            fourth + PROBE_BASE_COOLDOWN_MS,
            ProbeCause::FailedDelivery,
            MIN_PROBES_PER_WINDOW,
        ),
        "a live locator found resets the wait to its base"
    );
}

#[test]
fn the_wait_starts_at_six_locator_lifetimes_and_stays_capped() {
    assert_eq!(PROBE_BASE_COOLDOWN_MS, 6 * RESTORE_LOCATOR_LIFETIME_MS);
    assert!(probe_cooldown(0) >= RESTORE_LOCATOR_LIFETIME_MS);
    assert_eq!(probe_cooldown(1), 2 * PROBE_BASE_COOLDOWN_MS);
    assert_eq!(probe_cooldown(u8::MAX), PROBE_MAX_COOLDOWN_MS);
    let mut schedule = ProbeSchedule::default();
    let mut now = 0;
    for _ in 0..10 {
        assert!(schedule.admit(
            peer(1),
            now,
            ProbeCause::FailedDelivery,
            MIN_PROBES_PER_WINDOW
        ));
        schedule.record(peer(1), false);
        now += PROBE_MAX_COOLDOWN_MS;
    }
}

#[test]
fn a_startup_lookup_keeps_the_wait_and_a_restoring_friend_skips_it() {
    let start = 10_000_000;
    let mut schedule = ProbeSchedule::default();
    assert!(schedule.admit(
        peer(1),
        start,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    schedule.record(peer(1), false);
    let before = schedule.entries[&peer(1)];
    assert!(schedule.admit(
        peer(1),
        start + 1,
        ProbeCause::Startup,
        MIN_PROBES_PER_WINDOW
    ));
    assert_eq!(
        schedule.entries[&peer(1)],
        before,
        "a startup lookup changes no wait"
    );
    assert!(!schedule.admit(
        peer(1),
        start + 2,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    assert!(schedule.admit(
        peer(1),
        start + 3,
        ProbeCause::Restoring,
        MIN_PROBES_PER_WINDOW
    ));
    assert!(schedule.admit(
        peer(2),
        start + 4,
        ProbeCause::Startup,
        MIN_PROBES_PER_WINDOW
    ));
    assert!(!schedule.entries.contains_key(&peer(2)));
}

#[test]
fn lookups_stay_within_the_window_budget() {
    let start = 5_000_000;
    let mut schedule = ProbeSchedule::default();
    let admitted = (0..=u8::MAX)
        .filter(|byte| {
            schedule.admit(
                peer(*byte),
                start,
                ProbeCause::FailedDelivery,
                MIN_PROBES_PER_WINDOW,
            )
        })
        .count();
    assert_eq!(admitted, MIN_PROBES_PER_WINDOW as usize);
    assert!(schedule.admit(
        peer(200),
        start + PROBE_WINDOW_MS,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW,
    ));
}

/// A running device that holds the backups of five friends looks at each every
/// [`WATCH_EVERY`]. That background look must never use up the budget a friend that really
/// restores needs, nor stop looking for the rest of the hour.
#[test]
fn the_watch_leaves_room_for_a_friend_that_restores() {
    let start = 5_000_000;
    let every = u64::try_from(super::WATCH_EVERY.as_millis()).unwrap();
    let mut schedule = ProbeSchedule::default();
    let mut refused = 0;
    for tick in 0..12 {
        for owner in 1..=5 {
            refused += usize::from(!schedule.admit(
                peer(owner),
                start + tick * every,
                ProbeCause::Watch,
                MIN_PROBES_PER_WINDOW,
            ));
        }
    }
    let restoring = schedule.admit(
        peer(9),
        start + 11 * every + 1,
        ProbeCause::Restoring,
        MIN_PROBES_PER_WINDOW,
    );
    assert!(
        restoring && refused == 0,
        "a restoring friend is looked up: {restoring}; watch looks refused: {refused} of 60"
    );
}

/// Decision 2026-11-22: a device with thousands of friends gets a lookup budget that grows with
/// them, so a restoring friend among 3,000 is found within the hour, while a small circle keeps
/// the old floor; the relays' spacing per lookup is unchanged.
#[test]
fn the_lookup_budget_scales_with_the_friend_count() {
    assert_eq!(MAX_PROBES_PER_WINDOW, 720);
    assert_eq!(probes_per_window(0), MIN_PROBES_PER_WINDOW);
    assert_eq!(probes_per_window(100), MIN_PROBES_PER_WINDOW);
    assert_eq!(probes_per_window(2_000), 500);
    // The spacing caps the effective rate: the budget never promises more.
    assert_eq!(probes_per_window(3_000), MAX_PROBES_PER_WINDOW);
    assert_eq!(probes_per_window(16_384), MAX_PROBES_PER_WINDOW);
    let start = 5_000_000;
    let mut schedule = ProbeSchedule::default();
    let budget = probes_per_window(3_000);
    let admitted = (0..3_000_u32)
        .filter(|index| {
            let mut id = [9; 32];
            id[..4].copy_from_slice(&index.to_be_bytes());
            schedule.admit(
                AccountId::from_bytes(id),
                start,
                ProbeCause::FailedDelivery,
                budget,
            )
        })
        .count();
    assert_eq!(admitted, 720);
    // Spaced by LOOKUP_SPACING, an hour's budget takes exactly the hour: the whole circle is
    // looked up in about four hours instead of 94 (3,000 / 32).
    assert_eq!(u64::from(budget) * LOOKUP_SPACING.as_secs(), 3_600);
}

#[test]
fn remembered_waits_stay_bounded() {
    let now_ms = 10_000_000;
    let remembered = |index: usize| {
        let mut id = [7; 32];
        id[..2].copy_from_slice(&u16::try_from(index).unwrap().to_be_bytes());
        AccountId::from_bytes(id)
    };
    let mut full = PROBES_MAGIC.to_vec();
    for index in 0..MAX_REMEMBERED_PROBES {
        full.extend_from_slice(remembered(index).as_bytes());
        full.extend_from_slice(&(now_ms + 1 + index as u64).to_be_bytes());
        full.push(1);
    }
    let mut schedule = ProbeSchedule::decode(&full, now_ms);
    assert_eq!(schedule.entries.len(), MAX_REMEMBERED_PROBES);
    assert!(schedule.admit(
        peer(1),
        now_ms,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW
    ));
    assert_eq!(schedule.entries.len(), MAX_REMEMBERED_PROBES);
    assert!(
        !schedule.entries.contains_key(&remembered(0)),
        "the wait ending first is forgotten first"
    );
    assert!(schedule.encode().len() <= MAX_PROBES_FILE_BYTES);
}

#[test]
fn an_unreadable_torn_or_stretched_wait_file_is_tolerated() {
    let now_ms = 50_000_000;
    assert_eq!(
        ProbeSchedule::decode(b"not a schedule", now_ms),
        ProbeSchedule::default()
    );
    let mut stretched = PROBES_MAGIC.to_vec();
    stretched.extend_from_slice(peer(3).as_bytes());
    stretched.extend_from_slice(&u64::MAX.to_be_bytes());
    stretched.push(0);
    let mut torn = stretched.clone();
    torn.pop();
    assert_eq!(
        ProbeSchedule::decode(&torn, now_ms),
        ProbeSchedule::default()
    );
    let mut schedule = ProbeSchedule::decode(&stretched, now_ms);
    assert!(!schedule.admit(
        peer(3),
        now_ms + PROBE_BASE_COOLDOWN_MS - 1,
        ProbeCause::FailedDelivery,
        MIN_PROBES_PER_WINDOW,
    ));
    assert!(
        schedule.admit(
            peer(3),
            now_ms + PROBE_BASE_COOLDOWN_MS,
            ProbeCause::FailedDelivery,
            MIN_PROBES_PER_WINDOW,
        ),
        "a clock set back cannot stretch a wait"
    );
}

// -- Routes --

/// A hint names at most one IP address and one relay of the address it is made from.
#[test]
fn hints_name_one_ip_address_and_one_relay() {
    let addr = hub_net::endpoint_addr_from_hints(
        endpoint_id(3),
        &DirectAddresses::new(vec![
            hub_core::bounded::BoundedString::new("192.0.2.7:4433".to_owned()).unwrap(),
        ])
        .unwrap(),
        &RelayUrls::new(vec![
            hub_core::bounded::BoundedString::new("https://relay.example.org/".to_owned()).unwrap(),
        ])
        .unwrap(),
    )
    .unwrap();
    let (direct, relays) = hints_from_addr(&addr);
    assert_eq!(direct.as_slice()[0].as_str(), "192.0.2.7:4433");
    assert_eq!(relays.as_slice().len(), 1);
}

/// A privacy-mode device's restore locator and holder hints, which the short-code registry
/// and friends carry, name no IP address, though its full address names its LAN address.
#[tokio::test]
async fn a_privacy_devices_restore_hints_name_no_ip_address() {
    let endpoint = crate::privacy_test_endpoint::privacy_lan_endpoint(0x7f).await;
    let (full, _) = hints_from_addr(&endpoint.addr());
    assert!(!full.as_slice().is_empty());
    let (direct, _) = route_hints(&endpoint);
    assert!(direct.as_slice().is_empty());
    endpoint.close().await;
}

// -- The restoring side --

fn locator(
    account: AccountId,
    nonce: [u8; 32],
    claimant: IrohEndpointId,
    issued_at_ms: u64,
) -> RestoreLocatorBody {
    RestoreLocatorBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        claimant_endpoint_id: claimant,
        nonce,
        issued_at_ms,
        expires_at_ms: issued_at_ms + RESTORE_LOCATOR_LIFETIME_MS,
        direct_addresses: DirectAddresses::new(vec![]).unwrap(),
        relay_urls: RelayUrls::new(vec![]).unwrap(),
    }
}

fn routes() -> (DirectAddresses, RelayUrls) {
    routes_at("127.0.0.1:4000")
}

fn routes_at(address: &str) -> (DirectAddresses, RelayUrls) {
    (
        DirectAddresses::new(vec![
            hub_core::bounded::BoundedString::new(address.to_owned()).unwrap(),
        ])
        .unwrap(),
        RelayUrls::new(vec![]).unwrap(),
    )
}

/// HUNT-sync-backup-8: a restore/backup hint is filtered exactly like a stranger-named address:
/// in privacy mode no public direct address is dialed and an untrusted relay is dropped.
#[test]
fn a_privacy_restore_hint_never_dials_a_public_direct_address() {
    let local = iroh::EndpointId::from_bytes(endpoint_id(1).as_bytes()).unwrap();
    let remote = hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[9; 32]).public())
        .with_ip_addr("9.9.9.9:4433".parse().unwrap())
        .with_ip_addr("192.168.1.20:4433".parse().unwrap())
        .with_relay_url("https://evil.example/".parse().unwrap());
    let open = dialable_remote(remote.clone(), local, false).unwrap();
    assert_eq!(
        open.ip_addrs().copied().collect::<Vec<_>>(),
        vec![
            "9.9.9.9:4433".parse().unwrap(),
            "192.168.1.20:4433".parse().unwrap()
        ],
        "normal mode keeps the friend's hint as given"
    );
    let private = dialable_remote(remote, local, true).unwrap();
    assert_eq!(
        private.ip_addrs().copied().collect::<Vec<_>>(),
        vec!["192.168.1.20:4433".parse().unwrap()],
        "privacy mode never dials the public direct address"
    );
    assert_eq!(
        private.relay_urls().count(),
        0,
        "an untrusted relay is dropped"
    );
    let id_only = hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[8; 32]).public());
    assert_eq!(
        dialable_remote(id_only.clone(), local, false),
        Some(id_only.clone()),
        "normal mode keeps an id-only dial for pkarr"
    );
    assert_eq!(
        dialable_remote(id_only.clone(), local, true),
        Some(id_only),
        "privacy mode also allows an id-only dial"
    );
}

/// Candidates from non-friends are refused before they take a read slot, and each friend
/// account gets one candidate however many endpoints it answers from.
#[test]
fn only_a_granted_friend_takes_a_slot_and_each_friend_takes_one() {
    let owner = Arc::new(secrets(ALICE_WORDS));
    let account = owner.account_id();
    let claimant = endpoint_id(1);
    let nonce = [0x42; 32];
    let (handler, mut candidates) = RendezvousHandler::new(nonce, claimant, Arc::clone(&owner));
    let now = unix_now_ms_saturating();
    let restore = locator(account, nonce, claimant, now);
    let friend = owner.grant_for(peer(9)).unwrap();

    // Anyone without a grant -- a stranger's own words, a friend posing as another -- takes
    // nothing.
    let mut forged = secrets(BOB_WORDS).grant_for(peer(9)).unwrap();
    forged.owner = account;
    let hint = holder_hint(&forged, &restore, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&hint, endpoint_id(10), now),
        Err("restore hint proof")
    );
    let mut posing = holder_hint(&friend, &restore, endpoint_id(10), routes());
    posing.holder_account_id = peer(8);
    assert_eq!(
        handler.admit(&posing, endpoint_id(10), now),
        Err("restore hint proof")
    );
    // The hint binds the restore, its nonce and endpoint, and the endpoint that sends it.
    let hint = holder_hint(&friend, &restore, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&hint, endpoint_id(11), now),
        Err("restore hint binding")
    );
    let other_restore = locator(account, [0x43; 32], claimant, now);
    let moved = holder_hint(&friend, &other_restore, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&moved, endpoint_id(10), now),
        Err("restore hint binding")
    );
    let elsewhere = locator(account, nonce, endpoint_id(2), now);
    let elsewhere = holder_hint(&friend, &elsewhere, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&elsewhere, endpoint_id(10), now),
        Err("restore hint proof")
    );
    assert!(
        candidates.try_recv().is_err(),
        "no refused hint queued a candidate"
    );

    // The friend takes one slot; a newer device of the same friend replaces the stored address
    // without adding a second candidate.
    let admitted = handler.admit(&hint, endpoint_id(10), now).unwrap();
    assert_eq!(admitted.id.as_bytes(), endpoint_id(10).as_bytes());
    assert_eq!(candidates.try_recv().unwrap().0, admitted);
    let sibling = holder_hint(&friend, &restore, endpoint_id(12), routes());
    let sibling = handler.admit(&sibling, endpoint_id(12), now).unwrap();
    assert_eq!(sibling.id.as_bytes(), endpoint_id(12).as_bytes());
    assert!(candidates.try_recv().is_err(), "still one candidate");
    assert_eq!(
        handler
            .current(peer(9))
            .map(|address| *address.id.as_bytes()),
        Some(*endpoint_id(12).as_bytes())
    );
    let same = holder_hint(&friend, &restore, endpoint_id(12), routes());
    assert_eq!(
        handler.admit(&same, endpoint_id(12), now),
        Err("restore hint holder already queued")
    );
    // The same device at a new address replaces its stored one; only the identical address is
    // refused.
    let moved = holder_hint(
        &friend,
        &restore,
        endpoint_id(12),
        routes_at("127.0.0.1:4001"),
    );
    handler.admit(&moved, endpoint_id(12), now).unwrap();
    assert_eq!(
        handler
            .current(peer(9))
            .and_then(|address| address.ip_addrs().next().map(|socket| socket.to_string())),
        Some("127.0.0.1:4001".to_owned())
    );
    assert!(candidates.try_recv().is_err(), "still one candidate");

    // Friends past the limit are refused, and every admitted friend was queued.
    for index in 1..MAX_RENDEZVOUS_HOLDERS {
        let index = u16::try_from(index).unwrap().to_be_bytes();
        let mut holder = [0xa0; 32];
        holder[..2].copy_from_slice(&index);
        let grant = owner.grant_for(AccountId::from_bytes(holder)).unwrap();
        let mut seed = [0x5c; 32];
        seed[..2].copy_from_slice(&index);
        let source = IrohEndpointId::from_bytes(
            *hub_net::IrohSecretKey::from_bytes(&seed)
                .public()
                .as_bytes(),
        );
        handler
            .admit(
                &holder_hint(&grant, &restore, source, routes()),
                source,
                now,
            )
            .unwrap();
    }
    let late = owner.grant_for(peer(99)).unwrap();
    assert_eq!(
        handler.admit(
            &holder_hint(&late, &restore, endpoint_id(5), routes()),
            endpoint_id(5),
            now
        ),
        Err("restore hint holder limit")
    );
    assert!(handler.holders_full());
    let mut queued = 0;
    while candidates.try_recv().is_ok() {
        queued += 1;
    }
    assert_eq!(queued, MAX_RENDEZVOUS_HOLDERS - 1);
}

/// LOW-2: a hint newer than the address a failing dial took is queued again once, so a
/// sibling's fresh route is not lost when `release` clears the holder.
#[test]
fn a_newer_hint_survives_a_failed_dial_release() {
    let owner = Arc::new(secrets(ALICE_WORDS));
    let (claimant, nonce) = (endpoint_id(1), [0x44; 32]);
    let (handler, mut candidates) = RendezvousHandler::new(nonce, claimant, Arc::clone(&owner));
    let now = unix_now_ms_saturating();
    let restore = locator(owner.account_id(), nonce, claimant, now);
    let friend = owner.grant_for(peer(9)).unwrap();
    let hint = holder_hint(&friend, &restore, endpoint_id(10), routes());
    handler.admit(&hint, endpoint_id(10), now).unwrap();
    let (first, holder) = candidates.try_recv().unwrap();
    assert_eq!(handler.current(holder).unwrap(), first);
    // The same device answers from a new address while the first dial is in flight.
    let moved = holder_hint(
        &friend,
        &restore,
        endpoint_id(10),
        routes_at("127.0.0.1:4001"),
    );
    handler.admit(&moved, endpoint_id(10), now).unwrap();
    assert!(
        candidates.try_recv().is_err(),
        "a hint updates, it does not add"
    );
    handler.release(holder);
    let (requeued, requeued_holder) = candidates.try_recv().unwrap();
    assert_eq!(requeued_holder, holder);
    assert_eq!(
        requeued.ip_addrs().next().map(|socket| socket.to_string()),
        Some("127.0.0.1:4001".to_owned()),
        "the newer address is dialed instead of the failed one"
    );
    // After the retry is taken, a second failure with no newer hint is not queued again.
    assert_eq!(handler.current(holder).unwrap(), requeued);
    handler.release(holder);
    assert!(candidates.try_recv().is_err(), "requeued only once");
}

/// #2: a friend whose retrieve kept nothing is released, so its next hint is admitted again
/// instead of being refused for the rest of the search.
#[test]
fn a_released_holder_is_admitted_again() {
    let owner = Arc::new(secrets(ALICE_WORDS));
    let (claimant, nonce) = (endpoint_id(1), [0x44; 32]);
    let (handler, mut candidates) = RendezvousHandler::new(nonce, claimant, Arc::clone(&owner));
    let now = unix_now_ms_saturating();
    let restore = locator(owner.account_id(), nonce, claimant, now);
    let friend = owner.grant_for(peer(9)).unwrap();
    let hint = holder_hint(&friend, &restore, endpoint_id(10), routes());
    handler.admit(&hint, endpoint_id(10), now).unwrap();
    assert_eq!(
        handler.admit(&hint, endpoint_id(10), now),
        Err("restore hint holder already queued")
    );
    handler.release(peer(9));
    handler.admit(&hint, endpoint_id(10), now).unwrap();
    assert!(candidates.try_recv().is_ok() && candidates.try_recv().is_ok());
}

// -- Two accepted friends --

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct LocalAccount {
    _directory: TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    card: hub_core::hub_card::HubCard,
}

struct Friends {
    alice: LocalAccount,
    bob: LocalAccount,
}

/// Alice asks Bob, Bob accepts, and Alice takes Bob's acceptance.
async fn friends() -> Friends {
    friends_with(Some("restore-alice")).await
}

/// [`friends`] with Alice's vaults sealed by `alice_password`, or by the OS keystore without one.
async fn friends_with(alice_password: Option<&str>) -> Friends {
    let alice = local_account(ALICE_WORDS, alice_password, 11).await;
    let bob = local_account(BOB_WORDS, Some("restore-bob"), 41).await;
    crate::friend_test_support::know_peer(&alice.app, &bob.app);
    let requested = alice
        .app
        .friend_authoring()
        .request(
            &*alice.device,
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            1_200,
            &mut PatternEntropy(90),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        alice
            .app
            .current_manifest_authority(requested.request.request.decode().unwrap().sender)
            .unwrap()
            .operations(),
        requested
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
    )
    .unwrap();
    trust_peer_authority(&bob.app, bob.account_id, &alice.authority);
    let accepted = bob
        .app
        .friend_authoring()
        .accept(
            &*bob.device,
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            requested.request_id,
            1_500,
            &mut PatternEntropy(110),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let decision = FriendControlBody::decision(accepted.decision);
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    FriendRequestIngress::new_with_authority(
        Arc::clone(&alice.app),
        Arc::clone(&alice.device),
        alice.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(decision, &decision_authority)
    .unwrap();
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    for (local, peer) in [(&alice, &bob), (&bob, &alice)] {
        let state = local
            .app
            .project_account(local.account_id, 9_000)
            .unwrap()
            .contacts
            .into_iter()
            .find(|contact| contact.account_id == peer.account_id)
            .map(|contact| contact.state);
        assert_eq!(state, Some(AccountContactState::Accepted));
    }
    Friends { alice, bob }
}

/// Hands `delivery`, one of `from`'s, to `to`'s packet ingress as its mailbox copy arrives.
fn try_deliver(
    from: &LocalAccount,
    to: &LocalAccount,
    delivery: &OutboxDelivery,
) -> Result<(), crate::FriendPacketIngressError> {
    let authority = from
        .app
        .prepare_packet_authority(&delivery.envelope, &from.device)
        .unwrap();
    let body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority.carrier,
        packet: delivery.envelope.clone(),
    };
    let finalized = finalized_authority(&body.authority, &authority.page_plan);
    FriendPacketIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(body, &finalized)
    .map(|_| ())
}

fn finalized_authority(
    carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    plan: &hub_core::sender_authority::ArtifactAuthorityPagePlan,
) -> hub_core::sender_authority::FinalizedArtifactAuthorityEvidence {
    let mut sequence =
        hub_core::sender_authority::ArtifactAuthorityPageSequence::new(carrier).unwrap();
    plan.for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}

fn trust_peer_authority(
    app: &HubApp,
    local_account: AccountId,
    peer_authority: &CurrentManifestAuthority,
) {
    app.store()
        .peer_governance()
        .merge_verified_closure(
            local_account,
            peer_authority.manifest().id_body.account_id,
            peer_authority.operations(),
        )
        .unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(peer_authority.manifest(), peer_authority.operations())
        .unwrap();
    app.persist_validated_manifest(&catalog, peer_authority.manifest().manifest_id)
        .unwrap();
}

async fn local_account(words: &str, password_text: Option<&str>, marker: u8) -> LocalAccount {
    let root = AccountMnemonic::import(words)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(9); 32]);
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_initial_account(
        &app,
        &root,
        &device,
        &endpoint_secret,
        words,
        password_text,
        marker,
    )
    .await;
    let account_id = root.account_id();
    let device = Arc::new(device);
    let authority = app.current_manifest_authority(account_id).unwrap();
    let mnemonic = AccountMnemonic::import(words).unwrap();
    crate::friend_test_support::install_local(&app, &mnemonic, &device, authority.operations());
    let card = hub_card(account_id, &device, &authority);
    app.install_local_hub_card(&card, 1_000).unwrap();
    LocalAccount {
        _directory: temp,
        app,
        account_id,
        device,
        authority,
        card,
    }
}

fn hub_card(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    authority: &CurrentManifestAuthority,
) -> hub_core::hub_card::HubCard {
    let proof = ManifestProofBytes::new(
        encode_canonical_body(&hub_core::manifest::ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(authority.manifest().clone()))
                .expect("canonical manifest fixture"),
            governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                authority.operations().to_vec(),
            )
            .unwrap(),
            checkpoint: None,
        })
        .unwrap(),
    )
    .unwrap();
    device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: authority.manifest().id_body.active_devices.as_slice()[0]
                .iroh_endpoint_id,
            route: None,
            manifest_id: authority.manifest().manifest_id,
            manifest_generation: authority.manifest().id_body.generation,
            inline_manifest_proof: Some(proof),
        })
        .unwrap()
}

/// Installs the account with both vaults sealed by `password_text`, or by the OS keystore
/// (the device vault then also keeps the recovery material, as a passwordless creation does).
async fn install_initial_account(
    app: &HubApp,
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint_secret: &IrohEndpointSecret,
    words: &str,
    password_text: Option<&str>,
    marker: u8,
) {
    let endpoint_id = IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
            .public()
            .as_bytes(),
    );
    let authorization = root
        .authorize_device(
            device,
            endpoint_id,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let (root_vault, device_vault) = match password_text {
        Some(password_text) => {
            let password = VaultPassword::new(password_text);
            let root_vault = VaultRecord::seal_root_password(
                &mnemonic,
                &password,
                &mut PatternEntropy(marker + 1),
            )
            .unwrap();
            let device_vault = VaultRecord::seal_device_password(
                root.account_id(),
                device,
                endpoint_secret,
                &password,
                &mut PatternEntropy(marker + 2),
            )
            .unwrap();
            (root_vault, device_vault)
        }
        None => {
            // Platform vaults allocate locators in the user's shared
            // collection. Each fixture and each rerun needs fresh ones.
            let root_vault =
                VaultRecord::seal_root_platform_user(&mnemonic, &mut hub_crypto::OsEntropy)
                    .await
                    .unwrap()
                    .commit();
            let device_vault = VaultRecord::seal_device_platform_user_with_recovery(
                root.account_id(),
                device,
                endpoint_secret,
                &DeviceRecoveryMaterial::derive_from_mnemonic(&mnemonic).unwrap(),
                &mut hub_crypto::OsEntropy,
            )
            .await
            .unwrap()
            .commit();
            (root_vault, device_vault)
        }
    };
    app.store()
        .install_initial_identity(
            &InitialIdentity::new(root_vault, device_vault, authorization.clone()).unwrap(),
        )
        .unwrap();
    let governance =
        validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
            .unwrap();
    let manifest = governance.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, std::slice::from_ref(&authorization))
        .unwrap();
    app.persist_validated_manifest(&catalog, manifest.manifest_id)
        .unwrap();
    app.rebuild_account_view(root.account_id()).unwrap();
}

/// Alice's account root, opened with her vault password as the network's start opens it.
fn alice_root(alice: &LocalAccount) -> hub_crypto::RootVaultSession {
    alice
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(alice.account_id, VaultRecordKind::Root),
            &VaultPassword::new("restore-alice"),
            1_000,
        )
        .unwrap()
}

/// The grant Bob holds from Alice, opened on Bob's device.
fn held_by_bob(bob: &LocalAccount, alice: &LocalAccount) -> Option<RestoreRendezvousGrant> {
    bob.app
        .store()
        .restore_rendezvous_grant(bob.account_id, alice.account_id)
        .unwrap()
        .map(|sealed| hub_crypto::open_rendezvous_grant(&bob.device, &sealed).unwrap())
}

/// A root-holding device hands each accepted friend one root-signed grant through the friend
/// packet lane; the friend keeps exactly the grant the owner's words derive for it, sealed to
/// its own device, and nothing more is due afterwards.
#[tokio::test]
async fn a_root_device_hands_each_friend_one_grant_that_the_friend_keeps() {
    let Friends { alice, bob } = friends().await;
    let root = alice_root(&alice);
    let mut issuer = GrantIssuer::prepare(&alice.app, alice.account_id, &root).unwrap();
    let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 2_000);
    assert!(issuer.is_done());
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].envelope.to_account, bob.account_id);
    assert_eq!(
        queued[0].envelope.content_type.as_str(),
        RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE
    );
    assert_eq!(held_by_bob(&bob, &alice), None);
    try_deliver(&alice, &bob, &queued[0]).unwrap();
    let kept = held_by_bob(&bob, &alice).unwrap();
    assert_eq!(
        kept,
        secrets(ALICE_WORDS)
            .grant_for_until(bob.account_id, kept.expires_at_ms, 0)
            .unwrap()
    );
    assert_ne!(&kept.locator_key, alice.account_id.as_bytes());
    // A repeated packet changes nothing, and nothing more is due at the next start.
    try_deliver(&alice, &bob, &queued[0]).unwrap();
    assert!(GrantIssuer::prepare(&alice.app, alice.account_id, &root).is_none());
}

/// RT-12: every grant the owner's root signs names the newest backup version the owner's
/// device knows, and the friend keeps it with the grant.
#[tokio::test]
async fn a_grant_names_the_owner_s_newest_backup_and_the_friend_keeps_it() {
    let Friends { alice, bob } = friends().await;
    let newest = hub_core::account_backup::AccountBackupVersion {
        counter: 17,
        author_device_id: alice.device.device_id(),
    };
    alice
        .app
        .store()
        .own_account_backup_versions()
        .observe_adopted(alice.account_id, newest)
        .unwrap();
    let root = alice_root(&alice);
    let mut issuer = GrantIssuer::prepare(&alice.app, alice.account_id, &root).unwrap();
    assert!(
        issuer
            .pending
            .iter()
            .all(|signed| signed.grant.newest_backup == Some(newest)),
        "the signed grant names the newest backup"
    );
    let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 2_000);
    try_deliver(&alice, &bob, &queued[0]).unwrap();
    assert_eq!(
        held_by_bob(&bob, &alice).unwrap().newest_backup,
        Some(newest),
        "the friend's held grant keeps it"
    );
}

/// RT-12: a holder's hint carries its grant's newest backup version, under its proof, and the
/// restore that admits it learns the version.
#[test]
fn a_holder_hint_carries_its_grants_newest_backup_anchor() {
    let owner = Arc::new(secrets(ALICE_WORDS));
    let claimant = endpoint_id(1);
    let mut grant = owner.grant_for(peer(9)).unwrap();
    grant.newest_backup = Some(hub_core::account_backup::AccountBackupVersion {
        counter: 23,
        author_device_id: hub_core::ids::DeviceId::from_bytes([5; 32]),
    });
    let now = unix_now_ms_saturating();
    let restore = locator(owner.account_id(), [0x42; 32], claimant, now);
    let hint = holder_hint(&grant, &restore, endpoint_id(10), routes());
    assert_eq!(hint.newest_backup, grant.newest_backup);
    let mut stripped = hint.clone();
    stripped.newest_backup = None;
    assert_ne!(
        stripped.proof_transcript(claimant),
        hint.proof_transcript(claimant),
        "a holder cannot strip the anchor under the same proof"
    );
    let (handler, _candidates) = RendezvousHandler::new([0x42; 32], claimant, Arc::clone(&owner));
    assert_eq!(handler.newest_backup(), None);
    assert!(handler.admit(&hint, endpoint_id(10), now).is_ok());
    assert_eq!(handler.newest_backup(), grant.newest_backup);
}

/// A passwordless device, whose root the OS keystore seals, signs at its network's start the
/// grant of a friend accepted since its last root operation (the restore probe's real-network
/// finding: the grant never went). Once it went, a start opens no root at all.
#[tokio::test]
async fn a_keystore_root_signs_the_due_grants_at_the_start_and_only_while_one_is_due() {
    let Friends { alice, bob } = friends_with(None).await;
    let recovery = DeviceRecoveryMaterial::derive_from_mnemonic(
        &AccountMnemonic::import(ALICE_WORDS).unwrap(),
    )
    .unwrap();
    alice.app.store().vault().reset_vault_open_counts_for_test();
    let mut issuer =
        crate::AccountProtocolServer::keystore_root_grants(&alice.app, alice.account_id, &recovery)
            .await
            .expect("the accepted friend's grant is due");
    assert_eq!(
        alice.app.store().vault().vault_open_counts_for_test().0,
        1,
        "the start opens the keystore root once for the due grant"
    );
    let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 2_000);
    assert_eq!(queued.len(), 1);
    try_deliver(&alice, &bob, &queued[0]).unwrap();
    let kept = held_by_bob(&bob, &alice).unwrap();
    assert_eq!(
        held_by_bob(&bob, &alice),
        Some(
            secrets(ALICE_WORDS)
                .grant_for_until(bob.account_id, kept.expires_at_ms, 0)
                .unwrap()
        )
    );

    alice.app.store().vault().reset_vault_open_counts_for_test();
    assert!(
        crate::AccountProtocolServer::keystore_root_grants(&alice.app, alice.account_id, &recovery)
            .await
            .is_none()
    );
    assert_eq!(
        alice.app.store().vault().vault_open_counts_for_test(),
        (0, 0),
        "with nothing due the start opens no vault"
    );
}

/// The start never opens a password-sealed root (the password entry signs its grants), nor the
/// root of an inactive account's serving-only runtime, even with a grant due.
#[tokio::test]
async fn the_start_opens_no_password_sealed_or_serving_only_root_for_grants() {
    let recovery = DeviceRecoveryMaterial::derive_from_mnemonic(
        &AccountMnemonic::import(ALICE_WORDS).unwrap(),
    )
    .unwrap();
    for keystore in [false, true] {
        let Friends { alice, bob: _bob } =
            friends_with((!keystore).then_some("restore-alice")).await;
        if keystore {
            alice.app.set_serving_only();
        }
        let locator_key = recovery.restore_rendezvous().locator_key();
        assert!(GrantIssuer::due(&alice.app, alice.account_id, locator_key));
        alice.app.store().vault().reset_vault_open_counts_for_test();
        assert!(
            crate::AccountProtocolServer::keystore_root_grants(
                &alice.app,
                alice.account_id,
                &recovery
            )
            .await
            .is_none()
        );
        assert_eq!(
            alice.app.store().vault().vault_open_counts_for_test(),
            (0, 0),
            "keystore={keystore}"
        );
    }
}

/// Finding 1: only the owner's account root hands a friend a grant. A grant a device key -- a
/// stolen sibling's -- or any other root signed is refused at ingress and never kept, so it
/// cannot point the friend's later lookups at an attacker's key.
#[tokio::test]
async fn a_grant_not_signed_by_the_owner_root_is_refused() {
    let Friends { alice, bob } = friends().await;
    let attacker = secrets(MALLORY_WORDS);
    let mut forged = attacker.grant_for(bob.account_id).unwrap();
    forged.owner = alice.account_id;
    let other_root = AccountMnemonic::import(MALLORY_WORDS)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let mut by_other_root = forged.clone();
    by_other_root.owner = other_root.account_id();
    let mut signed = other_root
        .sign_restore_rendezvous_grant(by_other_root)
        .unwrap();
    signed.grant = forged;
    let payload = encode_canonical_body(&signed).unwrap();
    let delivery = alice
        .app
        .friend_packet_authoring()
        .enqueue_with_payload_class(
            &alice.device,
            alice.authority.clone(),
            bob.account_id,
            ContentType::new(RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE.to_owned()).unwrap(),
            PayloadClass::INLINE,
            &payload,
            2_000,
            &mut PatternEntropy(150),
        )
        .unwrap();
    assert!(try_deliver(&alice, &bob, &delivery).is_err());
    assert_eq!(held_by_bob(&bob, &alice), None);
}

/// Finding 3: a grant from a contact the holder blocks is not kept, and a grant already held
/// goes once its owner is blocked (or no longer accepted).
#[tokio::test]
async fn a_blocked_friend_s_grant_is_not_kept_and_a_held_one_goes() {
    let Friends { alice, bob } = friends().await;
    let root = alice_root(&alice);
    let mut issuer = GrantIssuer::prepare(&alice.app, alice.account_id, &root).unwrap();
    let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 2_000);
    try_deliver(&alice, &bob, &queued[0]).unwrap();
    assert!(held_by_bob(&bob, &alice).is_some());
    prune_held_grants(&bob.app, bob.account_id);
    assert!(
        held_by_bob(&bob, &alice).is_some(),
        "an accepted friend's grant stays"
    );

    bob.app
        .friend_private_decisions()
        .block(&bob.device, alice.account_id, 3_000)
        .unwrap();
    prune_held_grants(&bob.app, bob.account_id);
    assert_eq!(
        held_by_bob(&bob, &alice),
        None,
        "a blocked owner's grant goes"
    );
    assert_eq!(
        bob.app
            .store()
            .restore_rendezvous_grants_held_count()
            .unwrap(),
        0
    );
    // While the block stands, a new grant is refused like any packet of the blocked contact,
    // and nothing is kept (the receipt's commit checks the block again).
    let signed = root
        .root()
        .sign_restore_rendezvous_grant(secrets(ALICE_WORDS).grant_for(bob.account_id).unwrap())
        .unwrap();
    let again = alice
        .app
        .friend_packet_authoring()
        .enqueue_with_payload_class(
            &alice.device,
            alice.authority.clone(),
            bob.account_id,
            ContentType::new(RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE.to_owned()).unwrap(),
            PayloadClass::INLINE,
            &encode_canonical_body(&signed).unwrap(),
            3_100,
            &mut PatternEntropy(160),
        )
        .unwrap();
    assert!(try_deliver(&alice, &bob, &again).is_err());
    assert_eq!(held_by_bob(&bob, &alice), None);
    assert!(probe_grant(&bob.app, &bob.device, bob.account_id, alice.account_id).is_none());
}

/// An owner who removes a friend stops renewing that friend's restore grant.
#[tokio::test]
async fn an_owner_who_removes_a_friend_does_not_renew_the_restore_grant() {
    let Friends { alice, bob } = friends().await;
    let root = alice_root(&alice);
    assert!(GrantIssuer::prepare(&alice.app, alice.account_id, &root).is_some());
    alice
        .app
        .friend_private_decisions()
        .remove_friend(&alice.device, bob.account_id, 3_300)
        .unwrap();
    assert!(
        GrantIssuer::prepare(&alice.app, alice.account_id, &root).is_none(),
        "a removed friend's grant is not renewed"
    );
}

/// Round 3: an unfriend or a block revokes the former friend's grant at the owner's next grant
/// pass. The account moves to the next seal generation and parks its locator key at it, so a
/// restore from the words alone -- after every device is gone -- seals its locator for the
/// current friends only: the former friend's kept grant never opens it, even long before the
/// grant expires, while a current friend whose grant was renewed 120 days earlier finds the
/// restore and its hint is admitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_former_friend_cannot_open_a_later_restore_locator_but_a_current_one_can() {
    for block in [false, true] {
        let Friends { alice, bob } = friends().await;
        let root = alice_root(&alice);
        let mut issuer = GrantIssuer::prepare(&alice.app, alice.account_id, &root).unwrap();
        let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 2_000);
        try_deliver(&alice, &bob, &queued[0]).unwrap();
        // Bob keeps the grant whatever happens next: he never runs his own prune.
        let kept = held_by_bob(&bob, &alice).unwrap();
        assert_eq!(kept.generation, 0);
        if block {
            alice
                .app
                .friend_private_decisions()
                .block(&alice.device, bob.account_id, 3_300)
                .unwrap();
        } else {
            alice
                .app
                .friend_private_decisions()
                .remove_friend(&alice.device, bob.account_id, 3_300)
                .unwrap();
        }
        assert!(GrantIssuer::prepare(&alice.app, alice.account_id, &root).is_none());
        assert_eq!(
            alice.app.store().restore_seal_generation().unwrap(),
            1,
            "block={block}: the next grant pass moves to a new generation"
        );
        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        let look = crate::account_restore::parked_record::look(
            &Arc::downgrade(&alice.app),
            registry.as_ref(),
            &secrets(ALICE_WORDS),
            alice.account_id,
            endpoint_id(0x65),
        )
        .await;
        assert!(
            matches!(
                look,
                crate::account_restore::parked_record::Look::Settled(_)
            ),
            "the new generation is parked"
        );

        // Every device of Alice is gone; a new one restores from her words alone.
        let claimant = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x66; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let words = secrets(ALICE_WORDS);
        let (_, generation) = crate::account_restore::runtime::publish_locator(
            registry.as_ref(),
            &words,
            &claimant,
            (
                words.account_id(),
                IrohEndpointId::from_bytes(*claimant.id().as_bytes()),
            ),
            [7; 32],
            RESTORE_LOCATOR_LIFETIME_MS,
            None,
            None,
        )
        .await
        .expect("the locator was published");
        assert_eq!(generation, 1, "the restore seals at the parked generation");
        assert!(kept.expires_at_ms > unix_now_ms_saturating());
        assert!(
            live_locator(Arc::clone(&registry), &kept).await.is_err(),
            "block={block}: the former friend learns nothing of the restore"
        );

        // A current friend, its grant last renewed 120 days ago, finds the restore.
        let now = unix_now_ms_saturating();
        let renewed_at = now - 120 * 24 * 60 * 60 * 1_000;
        let current = words
            .grant_for_until(
                peer(9),
                renewed_at + hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_LIFETIME_MS,
                1,
            )
            .unwrap();
        let locator = live_locator(Arc::clone(&registry), &current)
            .await
            .unwrap()
            .expect("a current friend opens the locator");
        assert_eq!(locator.account_id, alice.account_id);
        let hint = holder_hint(
            &current,
            &locator,
            endpoint_id(0x67),
            (
                DirectAddresses::new(vec![]).unwrap(),
                RelayUrls::new(vec![]).unwrap(),
            ),
        );
        assert!(words.verify_holder_hint(&hint, locator.claimant_endpoint_id, now, 0));
        claimant.close().await;
    }
}

/// RT-2 (way A): a restore that cannot read the parked record -- a relay error or timeout --
/// publishes no locator. It never seals at generation 0, which every grant ever issued in the
/// first epoch opens, a removed friend's included; it tries again later.
#[tokio::test]
async fn a_restore_that_cannot_read_the_parked_generation_publishes_no_locator() {
    let registry = CountingRegistry {
        unreadable: true,
        ..CountingRegistry::default()
    };
    let claimant = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[0x68; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let words = secrets(ALICE_WORDS);
    let published = crate::account_restore::runtime::publish_locator(
        &registry,
        &words,
        &claimant,
        (
            words.account_id(),
            IrohEndpointId::from_bytes(*claimant.id().as_bytes()),
        ),
        [7; 32],
        RESTORE_LOCATOR_LIFETIME_MS,
        None,
        None,
    )
    .await;
    assert_eq!(published, None, "no locator goes out on a failed read");
    assert_eq!(registry.published.load(AtomicOrdering::SeqCst), 0);
    claimant.close().await;
}

/// RT-2 (way D): removing or blocking a friend that holds a restore grant revokes it at once:
/// the account moves to the next seal generation in the same step, not at the next root
/// operation, so a device lost right after the block restores for the remaining friends only.
#[tokio::test]
async fn removing_or_blocking_a_granted_friend_moves_to_a_new_seal_generation_at_once() {
    for block in [false, true] {
        let Friends { alice, bob } = friends().await;
        let root = alice_root(&alice);
        let mut issuer = GrantIssuer::prepare(&alice.app, alice.account_id, &root).unwrap();
        let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 2_000);
        try_deliver(&alice, &bob, &queued[0]).unwrap();
        assert_eq!(alice.app.store().restore_seal_generation().unwrap(), 0);
        if block {
            alice
                .app
                .friend_private_decisions()
                .block(&alice.device, bob.account_id, 3_300)
                .unwrap();
        } else {
            alice
                .app
                .friend_private_decisions()
                .remove_friend(&alice.device, bob.account_id, 3_300)
                .unwrap();
        }
        assert_eq!(
            alice.app.store().restore_seal_generation().unwrap(),
            1,
            "block={block}: the removal itself revokes the grant"
        );
    }
}

/// RT-2 (fix 5): a device restored from the words continues in a new seal epoch, never at the
/// generation it read from the network, so no grant issued before the restore -- a removed
/// friend's included -- opens a later restore's locator, and every current friend is owed a
/// grant of the new epoch.
#[tokio::test]
async fn a_words_restore_continues_in_a_new_seal_epoch() {
    let Friends { alice, .. } = friends().await;
    let read = 3;
    crate::account_restore::friends::continue_after_words_restore(&alice.app, Some(read));
    let generation = alice.app.store().restore_seal_generation().unwrap();
    assert!(
        hub_core::restore_locator::restore_seal_epoch(generation)
            > hub_core::restore_locator::restore_seal_epoch(read),
        "generation {generation} is in a later epoch than {read}"
    );
    assert!(
        alice
            .app
            .store()
            .restore_rendezvous_grants_sent()
            .unwrap()
            .is_empty()
    );
}

/// A friend that looks the locator key up while no restore runs republishes the owner's
/// parked record, so it stays on the relays after the owner's last device went silent.
#[tokio::test]
async fn a_friend_republishes_the_parked_record_it_finds() {
    let words = secrets(ALICE_WORDS);
    let grant = words.grant_for(peer(9)).unwrap();
    let parked = words
        .sign_generation_packet(0, unix_now_ms_saturating())
        .unwrap();
    let registry = Arc::new(CountingRegistry::default());
    registry.memory.publish_packet(&parked).await.unwrap();
    let published = registry.published.load(AtomicOrdering::SeqCst);
    assert_eq!(
        live_locator(Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>, &grant)
            .await
            .unwrap(),
        None,
        "a parked record is no restore"
    );
    assert_eq!(
        registry.published.load(AtomicOrdering::SeqCst),
        published + 1,
        "the friend republished it"
    );
}

/// An expired grant is renewed while the friendship lasts.
#[tokio::test]
async fn an_expired_grant_is_renewed_for_a_current_friend() {
    let Friends { alice, bob } = friends().await;
    let root = alice_root(&alice);
    assert!(GrantIssuer::prepare(&alice.app, alice.account_id, &root).is_some());
    alice
        .app
        .store()
        .record_restore_rendezvous_grant_sent(bob.account_id, 0)
        .unwrap();
    let mut issuer = GrantIssuer::prepare(&alice.app, alice.account_id, &root)
        .expect("an expired grant is due again");
    let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 5_000);
    assert_eq!(queued.len(), 1);
    assert!(issuer.is_done());
}

/// A registry that counts lookups and holds nothing but what is published to it; a hanging one
/// never answers a lookup.
#[derive(Default)]
struct CountingRegistry {
    memory: MemoryShortCodeRegistry,
    lookups: AtomicUsize,
    published: AtomicUsize,
    hangs: bool,
    /// RT-2: every packet lookup fails, as a relay error or timeout does.
    unreadable: bool,
}

impl ShortCodeRegistry for CountingRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> hub_net::short_code_registry::ShortCodeRegistryFuture<
        'a,
        Result<hub_net::short_code_registry::ShortCodePublishReport, ShortCodeRegistryError>,
    > {
        self.memory.publish(seed, payload)
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> hub_net::short_code_registry::ShortCodeRegistryFuture<
        'a,
        Result<Option<Vec<u8>>, ShortCodeRegistryError>,
    > {
        self.lookups.fetch_add(1, AtomicOrdering::SeqCst);
        self.memory.resolve(seed)
    }

    fn resolve_packet<'a>(
        &'a self,
        key: &'a [u8; 32],
    ) -> hub_net::short_code_registry::ShortCodeRegistryFuture<
        'a,
        Result<Option<Vec<u8>>, ShortCodeRegistryError>,
    > {
        self.lookups.fetch_add(1, AtomicOrdering::SeqCst);
        if self.hangs {
            return Box::pin(std::future::pending());
        }
        if self.unreadable {
            return Box::pin(async { Err(ShortCodeRegistryError::Unreachable) });
        }
        self.memory.resolve_packet(key)
    }

    fn publish_packet<'a>(
        &'a self,
        packet: &'a [u8],
    ) -> hub_net::short_code_registry::ShortCodeRegistryFuture<
        'a,
        Result<hub_net::short_code_registry::ShortCodePublishReport, ShortCodeRegistryError>,
    > {
        self.published.fetch_add(1, AtomicOrdering::SeqCst);
        self.memory.publish_packet(packet)
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

async fn lookups_reach(registry: &CountingRegistry, count: usize) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while registry.lookups.load(AtomicOrdering::SeqCst) < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the lookup ran");
}

/// Lookups without waits or spacing, for tests.
const NO_PACING: LookupPacing = LookupPacing {
    signal: (Duration::ZERO, Duration::ZERO),
    startup: (Duration::ZERO, Duration::ZERO),
    spacing: Duration::ZERO,
    undelivered_retry: Duration::ZERO,
};

/// A start without a held grant looks nothing up. A failed delivery to a friend looks it up
/// once, only with the grant it gave, and the wait that follows holds across a restart; the
/// restart itself looks the held grant up once (#32) without lengthening that wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn friend_lookups_follow_failed_deliveries_only_and_their_wait_survives_a_restart() {
    let Friends { alice, bob } = friends().await;
    let registry = Arc::new(CountingRegistry::default());
    bob.app
        .short_codes()
        .use_registry(Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>);
    let endpoint = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[0x61; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let start = || {
        FriendRecoveryDiscovery::spawn_with_lookup_delay(
            &bob.app,
            endpoint.clone(),
            EndpointMode::LocalOnly,
            bob.account_id,
            Arc::clone(&bob.device),
            (None, None),
            NO_PACING,
        )
    };
    let discovery = start();
    settle().await;
    assert_eq!(
        registry.lookups.load(AtomicOrdering::SeqCst),
        0,
        "no lookup at startup"
    );

    // A failed delivery to a friend that gave no grant, or to a stranger, looks nothing up.
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    bob.app
        .signal_friend_recovery_probe(bob.account_id, peer(77));
    settle().await;
    assert_eq!(registry.lookups.load(AtomicOrdering::SeqCst), 0);

    let grant = secrets(ALICE_WORDS).grant_for(bob.account_id).unwrap();
    let sealed =
        hub_crypto::seal_rendezvous_grant(&bob.device, &grant, &mut PatternEntropy(170)).unwrap();
    assert!(
        bob.app
            .store()
            .keep_restore_rendezvous_grant(&sealed)
            .unwrap()
    );
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    lookups_reach(&registry, 1).await;
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    settle().await;
    assert_eq!(
        registry.lookups.load(AtomicOrdering::SeqCst),
        1,
        "another failed delivery waits out the friend's wait"
    );
    discovery.shutdown().await;

    let restarted = start();
    lookups_reach(&registry, 2).await;
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    settle().await;
    assert_eq!(
        registry.lookups.load(AtomicOrdering::SeqCst),
        2,
        "a restart looks the held grant up once and keeps the failed deliveries' wait"
    );
    // #32: a request from a friend that is already accepted skips the wait.
    bob.app
        .signal_friend_recovery_probe_now(bob.account_id, alice.account_id);
    lookups_reach(&registry, 3).await;
    restarted.shutdown().await;
    endpoint.close().await;
}

/// Finding 2, then #32: a lookup waits a random five to sixty seconds after the evidence that
/// prompted it; a startup lookup, tied to no delivery, waits five to thirty seconds, five
/// seconds apart at least, so a friend restoring as this device starts gets its copy in seconds.
#[test]
fn a_lookup_waits_a_random_five_to_sixty_seconds_first() {
    assert_eq!(
        PROBE_DELAY,
        (Duration::from_secs(5), Duration::from_secs(60))
    );
    assert_eq!(
        STARTUP_PROBE_DELAY,
        (Duration::from_secs(5), Duration::from_secs(30))
    );
    assert!(STARTUP_PROBE_DELAY.1 <= WATCH_PROBE_DELAY.1 && STARTUP_PROBE_DELAY.0 > Duration::ZERO);
    assert!(LOOKUP_SPACING >= Duration::from_secs(5));
    let mut entropy = hub_crypto::OsEntropy;
    let delays = (0..64)
        .map(|_| lookup_delay(PROBE_DELAY, &mut entropy))
        .collect::<Vec<_>>();
    assert!(
        delays
            .iter()
            .all(|delay| (PROBE_DELAY.0..=PROBE_DELAY.1).contains(delay))
    );
    assert!(
        delays.iter().any(|delay| *delay != delays[0]),
        "the wait is random"
    );
    assert_eq!(
        lookup_delay((Duration::ZERO, Duration::ZERO), &mut entropy),
        Duration::ZERO
    );
}

/// Finding 6a: a lookup whose relay never answers is given up on after its timeout.
#[tokio::test]
async fn a_lookup_that_hangs_is_given_up_after_its_timeout() {
    assert!(PROBE_TIMEOUT <= Duration::from_secs(30));
    let registry = Arc::new(CountingRegistry {
        hangs: true,
        ..CountingRegistry::default()
    });
    let endpoint = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[0x62; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let grant = secrets(ALICE_WORDS).grant_for(peer(9)).unwrap();
    let started = std::time::Instant::now();
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        probe_within(
            Duration::from_millis(300),
            Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>,
            endpoint.clone(),
            grant,
        ),
    )
    .await
    .expect("the bounded lookup returned");
    assert_eq!(outcome, Err(ShortCodeRegistryError::Unreachable));
    assert_eq!(registry.lookups.load(AtomicOrdering::SeqCst), 1);
    assert!(started.elapsed() < Duration::from_secs(5));
    endpoint.close().await;
}

/// Leaves `account_id`'s stored view stale: its account core is written again, unchanged, which
/// drops the checkpoint as any account-core write does.
fn invalidate_account_view(app: &HubApp, account_id: AccountId) {
    let entry = app
        .store()
        .documents()
        .catalog_entries(account_id)
        .unwrap()
        .into_iter()
        .find(|entry| {
            entry.descriptor.account.as_ref().is_some_and(|body| {
                body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
            })
        })
        .unwrap();
    let descriptor =
        hub_store::DocumentDescriptor::new(account_id, entry.descriptor.account.unwrap()).unwrap();
    let snapshot = app
        .store()
        .documents()
        .get(account_id, descriptor.document_id)
        .unwrap()
        .unwrap();
    app.store()
        .documents()
        .compare_and_replace(
            &descriptor,
            Some(snapshot.revision),
            &snapshot.heads,
            &snapshot.bytes,
        )
        .unwrap();
    assert!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(account_id)
            .unwrap()
            .is_none()
    );
}

/// Finding 5: a device that cannot issue grants this session, holding none either, does no
/// per-contact work on an account projection change: it never even reads the account view.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_without_the_root_does_no_contact_work_per_change() {
    let Friends { alice: _alice, bob } = friends().await;
    let endpoint = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[0x63; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let discovery = FriendRecoveryDiscovery::spawn(
        &bob.app,
        endpoint.clone(),
        EndpointMode::LocalOnly,
        bob.account_id,
        Arc::clone(&bob.device),
        (None, None),
    );
    settle().await;
    bob.app
        .profile_authoring()
        .set(
            &bob.device,
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Bob".to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            2_000,
        )
        .unwrap();
    settle().await;
    invalidate_account_view(&bob.app, bob.account_id);
    let before = bob.app.account_view_refreshes_for_test();
    for _ in 0..5 {
        bob.app.notify_account_projection_changed(bob.account_id);
    }
    settle().await;
    assert_eq!(bob.app.account_view_refreshes_for_test(), before);
    discovery.shutdown().await;
    endpoint.close().await;
}

/// A live locator for `claimant`, published to `registry` under Alice's words.
async fn publish_live_locator(registry: &dyn ShortCodeRegistry, claimant: &IrohEndpoint) {
    let secrets = secrets(ALICE_WORDS);
    crate::account_restore::runtime::publish_locator(
        registry,
        &secrets,
        claimant,
        (
            secrets.account_id(),
            IrohEndpointId::from_bytes(*claimant.id().as_bytes()),
        ),
        [7; 32],
        RESTORE_LOCATOR_LIFETIME_MS,
        None,
        None,
    )
    .await
    .expect("the locator was published");
}

/// Rank 35 (real network): a live locator whose restoring device does not take the hint (it
/// restarts) is told apart from no restore at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_locator_whose_device_takes_no_hint_is_undelivered() {
    let registry = Arc::new(CountingRegistry::default());
    let bind = |byte: u8| {
        hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[byte; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
    };
    let claimant = bind(0x63).await.unwrap();
    let holder = bind(0x64).await.unwrap();
    let grant = secrets(ALICE_WORDS).grant_for(peer(9)).unwrap();
    assert_eq!(
        probe(
            Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>,
            holder.clone(),
            grant.clone(),
        )
        .await,
        Ok(ProbeOutcome::NoRestore)
    );
    publish_live_locator(&registry.memory, &claimant).await;
    // The claimant serves no restore rendezvous: its hints go nowhere.
    claimant.close().await;
    assert_eq!(
        probe(
            Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>,
            holder.clone(),
            grant,
        )
        .await,
        Ok(ProbeOutcome::Undelivered)
    );
    holder.close().await;
}

/// Rank 35 (real network): a friend whose failed delivery found a live locator but a restoring
/// device that took no hint is looked up again past its wait, a bounded number of times, and
/// then waits as after any empty lookup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undelivered_hint_is_looked_up_again_a_few_times_past_the_wait() {
    let Friends { alice, bob } = friends().await;
    let registry = Arc::new(CountingRegistry::default());
    bob.app
        .short_codes()
        .use_registry(Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>);
    let bind = |byte: u8| {
        hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[byte; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
    };
    let claimant = bind(0x65).await.unwrap();
    let endpoint = bind(0x66).await.unwrap();
    publish_live_locator(&registry.memory, &claimant).await;
    claimant.close().await;
    let grant = secrets(ALICE_WORDS).grant_for(bob.account_id).unwrap();
    let sealed =
        hub_crypto::seal_rendezvous_grant(&bob.device, &grant, &mut PatternEntropy(171)).unwrap();
    assert!(
        bob.app
            .store()
            .keep_restore_rendezvous_grant(&sealed)
            .unwrap()
    );
    let discovery = FriendRecoveryDiscovery::spawn_with_lookup_delay(
        &bob.app,
        endpoint.clone(),
        EndpointMode::LocalOnly,
        bob.account_id,
        Arc::clone(&bob.device),
        (None, None),
        NO_PACING,
    );
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    let all = 1 + usize::from(MAX_UNDELIVERED_RETRIES);
    tokio::time::timeout(Duration::from_secs(150), async {
        while registry.lookups.load(AtomicOrdering::SeqCst) < all {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the undelivered lookup was tried again");
    // The start's lookup of the held grant and the failed delivery's run side by side, and with
    // no retry delay one more lookup may still be in flight when the retries end: at most one.
    tokio::time::sleep(Duration::from_secs(15)).await;
    let tried = registry.lookups.load(AtomicOrdering::SeqCst);
    assert!(tried <= all + 1, "{tried} lookups for {all} allowed");
    // Past the retries the lookup counted as empty: another failed delivery waits.
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    settle().await;
    assert_eq!(registry.lookups.load(AtomicOrdering::SeqCst), tried);
    discovery.shutdown().await;
    endpoint.close().await;
}

/// Rank 35 (real network round 7): a restore that restarted serves its rendezvous under a new
/// nonce while a friend still reads the old locator. The refused hint must read as undelivered,
/// so the friend looks again, not as taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hint_for_an_older_locator_is_refused_as_undelivered() {
    let registry = Arc::new(CountingRegistry::default());
    let bind = |byte: u8| {
        hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[byte; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
    };
    let claimant = bind(0x67).await.unwrap();
    let holder = bind(0x68).await.unwrap();
    // The stale locator, published under [7; 32] by the restore's earlier process.
    publish_live_locator(&registry.memory, &claimant).await;
    let owner = Arc::new(secrets(ALICE_WORDS));
    let (handler, mut candidates) = RendezvousHandler::new(
        [8; 32],
        IrohEndpointId::from_bytes(*claimant.id().as_bytes()),
        Arc::clone(&owner),
    );
    let router = hub_net::HubRouterBuilder::new(claimant.clone())
        .accept_handler(HubProtocol::RestoreRendezvous, handler)
        .unwrap()
        .spawn()
        .unwrap();
    let grant = owner.grant_for(peer(9)).unwrap();
    assert_eq!(
        probe(
            Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>,
            holder.clone(),
            grant,
        )
        .await,
        Ok(ProbeOutcome::Undelivered)
    );
    assert!(candidates.try_recv().is_err(), "no candidate was queued");
    router.shutdown().await.unwrap();
    holder.close().await;
    claimant.close().await;
}

/// A device whose account recovery context fails to load still hands its friends their restore
/// grants: the grant scope does not depend on the recovery service. Only missing recovery
/// material turns every scope off.
#[tokio::test]
async fn a_failed_recovery_context_still_issues_restore_grants() {
    let Friends { alice, bob } = friends().await;
    // The app password holds Alice's root open, as after her password entry.
    assert!(
        alice
            .app
            .hold_app_password_root(alice_root(&alice))
            .is_none()
    );
    let recovery = hub_crypto::DeviceRecoveryMaterial::derive_from_mnemonic(
        &AccountMnemonic::import(ALICE_WORDS).unwrap(),
    )
    .unwrap();
    let (context, grants, _search) = crate::AccountProtocolServer::load_recovery_context(
        &alice.app,
        alice.account_id,
        Some(&recovery),
        hub_net::EndpointMode::LocalOnly,
        |_, _| Err(crate::account_recovery::AccountRecoveryError::LocalAuthorizationUnavailable),
    )
    .await
    .expect("a failed recovery context is not a failure of the other services");
    assert!(context.is_none(), "the recovery service is off");
    let mut issuer = grants.expect("the restore grants are still due and signed");
    let queued = issuer.hand_out(&alice.app, &alice.device, alice.account_id, 2_000);
    assert_eq!(queued.len(), 1);
    try_deliver(&alice, &bob, &queued[0]).unwrap();
    assert!(held_by_bob(&bob, &alice).is_some(), "Bob holds the grant");
    // Without the vault's recovery material none of the three can run.
    assert!(
        crate::AccountProtocolServer::load_recovery_context(
            &alice.app,
            alice.account_id,
            None,
            hub_net::EndpointMode::LocalOnly,
            crate::account_recovery::AccountRecoveryContext::load,
        )
        .await
        .is_err()
    );
    alice.app.close_root_action();
}

/// Cross-machine rank 20/38: a friend that read the words phase's locator but answers after
/// Ready (its lookup took longer than the ~23 s words phase) reaches the search's handler. The
/// search continues that locator under the same nonce, so the honest friend's hint is taken;
/// a grant below the generation the locator was sealed at (a removed friend's) still is not.
#[tokio::test]
async fn the_search_after_ready_takes_a_hint_for_the_words_phase_locator() {
    use crate::account_restore::backup_search::{PreparedRestoreBackupSearch, RestoreLocatorSeal};
    let Friends { alice, .. } = friends().await;
    let identity = alice.app.store().local_identity().unwrap().unwrap();
    let owner = Arc::new(secrets(ALICE_WORDS));
    let claimant = identity.iroh_endpoint_id();
    let words_nonce = [0x51; 32];
    let now = unix_now_ms_saturating();
    let words_locator = locator(alice.account_id, words_nonce, claimant, now);
    let friend = owner.grant_for_until(peer(9), now + 60_000, 1).unwrap();
    let hint = holder_hint(&friend, &words_locator, endpoint_id(10), routes());

    let fresh = PreparedRestoreBackupSearch::new(identity, Arc::clone(&owner)).unwrap();
    assert_eq!(
        fresh.handler().admit(&hint, endpoint_id(10), now),
        Err("restore hint binding"),
        "a search under a new nonce refuses the words phase's hint"
    );

    let sealed = RestoreLocatorSeal {
        account: alice.account_id,
        nonce: words_nonce,
        generation: 1,
    };
    let continuing =
        PreparedRestoreBackupSearch::continuing(identity, Arc::clone(&owner), Some(sealed))
            .unwrap();
    assert!(
        continuing
            .handler()
            .admit(&hint, endpoint_id(10), now)
            .is_ok(),
        "the search continuing the words phase's locator takes its hint"
    );
    let removed = owner.grant_for_until(peer(8), now + 60_000, 0).unwrap();
    let removed = holder_hint(&removed, &words_locator, endpoint_id(12), routes());
    assert_eq!(
        continuing.handler().admit(&removed, endpoint_id(12), now),
        Err("restore hint proof"),
        "a grant below the locator's seal is refused from the start"
    );
    // Another account's remembered locator is not continued.
    let other = RestoreLocatorSeal {
        account: peer(7),
        ..sealed
    };
    let unrelated =
        PreparedRestoreBackupSearch::continuing(identity, Arc::clone(&owner), Some(other)).unwrap();
    assert_eq!(
        unrelated.handler().admit(&hint, endpoint_id(10), now),
        Err("restore hint binding")
    );
}

/// Cross-machine rank 20/38: the search after Ready seals its locator where the friends'
/// grants open it while the account sits where the words restore moved it (a words-only
/// restore learns its friends only from the backup they hold, so no newer grant has reached
/// them), and moves past it once a revocation moved the account on.
#[tokio::test]
async fn the_search_seals_for_the_friends_grants_until_a_revocation() {
    use crate::account_restore::backup_search::search_seal_generation;
    let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
    let claimant = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[0x6a; 32]),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let words = secrets(ALICE_WORDS);
    let claimant_id = IrohEndpointId::from_bytes(*claimant.id().as_bytes());
    let publish = |store: u32| {
        let choose = move |read: u32| search_seal_generation(read, store);
        let (registry, words, claimant) = (registry.as_ref(), &words, &claimant);
        async move {
            crate::account_restore::runtime::publish_locator(
                registry,
                words,
                claimant,
                (words.account_id(), claimant_id),
                [7; 32],
                RESTORE_LOCATOR_LIFETIME_MS,
                Some(&choose),
                None,
            )
            .await
            .unwrap()
            .1
        }
    };
    // The words phase sealed at the friends' generation 2 and moved the account on.
    let held = 2;
    registry
        .publish_packet(&words.sign_generation_packet(held, 1_000).unwrap())
        .await
        .unwrap();
    let restored = epoch_after(held);
    assert_eq!(publish(restored).await, held);
    let friend = words
        .grant_for_until(peer(9), unix_now_ms_saturating() + 60_000, held)
        .unwrap();
    assert!(
        live_locator(Arc::clone(&registry), &friend)
            .await
            .unwrap()
            .is_some(),
        "the friend's grant opens the search's locator"
    );
    // A friend was removed after the restore: the account moved on, and so does the seal.
    assert_eq!(publish(restored + 1).await, restored + 1);
    assert!(
        live_locator(Arc::clone(&registry), &friend).await.is_err(),
        "a grant from before the revocation opens nothing"
    );
    claimant.close().await;
}

#[path = "friends_restore_again_tests.rs"]
mod restore_again;

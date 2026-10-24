//! Plan slice FF1 over two apps sharing one in-memory short-code registry
//! (`hub_net::short_code_registry::MemoryShortCodeRegistry`, which keeps the
//! same signed pkarr packets our pkarr relay would): one shares a code, the other
//! resolves it and acts on it. The account fixture is a trimmed copy of
//! `friend_private_decision::block_tests`' own, per the convention of
//! copying rather than sharing across sibling test modules.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    friend_invite::FriendInvite,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId, MailboxInboxId, RoomId},
    limits::QR_HUB_CARD_PAYLOAD_BYTES,
    manifest::{DirectAddresses, ManifestProofBytes, RelayUrls},
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PermanentCode, RootSigningKey, SHORT_CODE_CHUNK_BYTES, SHORT_CODE_MAX_CHUNKS, ShortCode,
    ShortCodePublisher, ShortTicket, ShortTicketKind, VaultPassword, VaultRecord,
    generate_code_secret, seal_short_ticket, verify_hub_card,
};
use hub_net::{
    FriendControlBody, IrohEndpointAddr,
    short_code_registry::{
        MemoryShortCodeRegistry, ShortCodePublishReport, ShortCodeRegistry, ShortCodeRegistryError,
        ShortCodeRegistryFuture,
    },
};
use hub_store::InitialIdentity;
use hub_viewbase::validate_complete_governance;
use tempfile::TempDir;

use super::{ResolvedShortCode, ShortCodeUseError, ticket_binary};
use crate::{
    AccountContactState, CurrentManifestAuthority, FriendRequestIngress, HubApp,
    ScopedEndpointHint, ScopedJoinLink,
};

const ALICE_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

const NOW_MS: u64 = 1_800_000_000_000;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

struct RetryRegistry {
    inner: MemoryShortCodeRegistry,
    failures_left: AtomicUsize,
    stall: bool,
    attempts: Mutex<Vec<tokio::time::Instant>>,
    seeds: Mutex<Vec<[u8; 32]>>,
    unreachable_seeds: Mutex<Vec<[u8; 32]>>,
    partial_relays: AtomicBool,
    changed: tokio::sync::Notify,
}

impl ShortCodeRegistry for RetryRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.attempts
                .lock()
                .unwrap()
                .push(tokio::time::Instant::now());
            self.seeds.lock().unwrap().push(*seed);
            self.changed.notify_one();
            if self.stall {
                return std::future::pending().await;
            }
            if self.unreachable_seeds.lock().unwrap().contains(seed) {
                return Err(ShortCodeRegistryError::Unreachable);
            }
            if self
                .failures_left
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
            {
                return Err(ShortCodeRegistryError::Unreachable);
            }
            let mut report = self.inner.publish(seed, payload).await?;
            if self.partial_relays.load(Ordering::Acquire) {
                report
                    .failed_relays
                    .push("one unreachable relay".to_owned());
            }
            Ok(report)
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        self.inner.resolve(seed)
    }
}

impl RetryRegistry {
    async fn wait_for_attempts(&self, count: usize) {
        while self.attempts.lock().unwrap().len() < count {
            self.changed.notified().await;
        }
    }

    async fn wait_for_seed(&self, seed: [u8; 32], count: usize) {
        while self
            .seeds
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| **seen == seed)
            .count()
            < count
        {
            self.changed.notified().await;
        }
    }

    fn seed_times(&self, seed: [u8; 32]) -> Vec<tokio::time::Instant> {
        let seeds = self.seeds.lock().unwrap();
        let attempts = self.attempts.lock().unwrap();
        seeds
            .iter()
            .zip(attempts.iter())
            .filter_map(|(seen, time)| (*seen == seed).then_some(*time))
            .collect()
    }
}

fn retry_registry(failures: usize, stall: bool) -> Arc<RetryRegistry> {
    Arc::new(RetryRegistry {
        inner: MemoryShortCodeRegistry::default(),
        failures_left: AtomicUsize::new(failures),
        stall,
        attempts: Mutex::new(Vec::new()),
        seeds: Mutex::new(Vec::new()),
        unreachable_seeds: Mutex::new(Vec::new()),
        partial_relays: AtomicBool::new(false),
        changed: tokio::sync::Notify::new(),
    })
}

async fn retry_fixture(
    failures: usize,
    stall: bool,
) -> (
    TempDir,
    Arc<HubApp>,
    Arc<DeviceKeyBundle>,
    Arc<RetryRegistry>,
    ShortCode,
    String,
) {
    let dir = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(81)).unwrap());
    let registry = retry_registry(failures, stall);
    let link = join_link_text(0x33);
    let now = super::republish_now_ms().unwrap();
    let code = app
        .short_codes()
        .create_space_code(&registry.inner, &link, now + DAY_MS, now)
        .await
        .unwrap()
        .code;
    registry.inner.clear();
    (dir, app, device, registry, code, link)
}

#[tokio::test(start_paused = true)]
async fn a_failed_initial_republish_retries_soon_despite_device_notifications() {
    let (_dir, app, device, registry, code, link) = retry_fixture(1, false).await;
    let (sender, receiver) = tokio::sync::watch::channel(Arc::clone(&device));
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = super::spawn_short_code_republisher(
        Arc::clone(&app),
        registry.clone(),
        receiver,
        cancel.child_token(),
    );
    registry.wait_for_attempts(1).await;
    sender.send(device).unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_millis(999)).await;
    assert_eq!(registry.attempts.lock().unwrap().len(), 1);
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    registry.wait_for_attempts(2).await;
    assert_eq!(
        app.short_codes()
            .resolve(
                registry.as_ref(),
                &code.display(),
                super::republish_now_ms().unwrap()
            )
            .await
            .unwrap(),
        ResolvedShortCode::SpaceJoin { link_text: link }
    );
    {
        let attempts = registry.attempts.lock().unwrap();
        assert_eq!(attempts[1] - attempts[0], super::SHORT_CODE_RETRY_INITIAL);
    }
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn failed_republish_backoff_is_bounded_and_success_restores_periodic_refresh() {
    let (_dir, app, device, registry, _code, _link) = retry_fixture(usize::MAX, false).await;
    let (sender, receiver) = tokio::sync::watch::channel(device);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task =
        super::spawn_short_code_republisher(app, registry.clone(), receiver, cancel.child_token());
    registry.wait_for_attempts(1).await;
    drop(sender);
    tokio::task::yield_now().await;
    for (index, seconds) in [1, 2, 4, 8, 16, 32, 60, 60].into_iter().enumerate() {
        tokio::time::advance(std::time::Duration::from_secs(seconds)).await;
        registry.wait_for_attempts(index + 2).await;
        let attempts = registry.attempts.lock().unwrap();
        assert_eq!(
            attempts[index + 1] - attempts[index],
            std::time::Duration::from_secs(seconds)
        );
    }
    registry.failures_left.store(0, Ordering::Release);
    tokio::time::advance(super::SHORT_CODE_RETRY_MAX).await;
    registry.wait_for_attempts(10).await;
    let periodic_due = registry.attempts.lock().unwrap()[0] + super::SHORT_CODE_REPUBLISH_EVERY;
    tokio::time::advance(
        periodic_due - tokio::time::Instant::now() - std::time::Duration::from_secs(1),
    )
    .await;
    assert_eq!(registry.attempts.lock().unwrap().len(), 10);
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    registry.wait_for_attempts(11).await;
    cancel.cancel();
    task.await.unwrap();
}

/// #10: fast retries end after [`super::SHORT_CODE_RETRIES`]; the codes then wait for the next
/// periodic pass, which retries them again.
#[tokio::test(start_paused = true)]
async fn fast_republish_retries_end_until_the_periodic_pass() {
    let (_dir, app, device, registry, _code, _link) = retry_fixture(usize::MAX, false).await;
    let (sender, receiver) = tokio::sync::watch::channel(device);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task =
        super::spawn_short_code_republisher(app, registry.clone(), receiver, cancel.child_token());
    registry.wait_for_attempts(1).await;
    drop(sender);
    tokio::task::yield_now().await;
    let retries = super::SHORT_CODE_RETRIES as usize;
    for index in 0..retries {
        tokio::time::advance(super::SHORT_CODE_RETRY_MAX).await;
        registry.wait_for_attempts(index + 2).await;
    }
    tokio::time::advance(std::time::Duration::from_secs(10 * 60)).await;
    tokio::task::yield_now().await;
    assert_eq!(registry.attempts.lock().unwrap().len(), retries + 1);
    let periodic_due = registry.attempts.lock().unwrap()[0] + super::SHORT_CODE_REPUBLISH_EVERY;
    tokio::time::advance(periodic_due - tokio::time::Instant::now()).await;
    registry.wait_for_attempts(retries + 2).await;
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_failed_republish_retries_only_the_failed_code() {
    let (_dir, app, device, registry, failed_code, _link) = retry_fixture(1, false).await;
    let now = super::republish_now_ms().unwrap();
    let healthy = app
        .short_codes()
        .create_space_code(&registry.inner, &join_link_text(0x34), now + DAY_MS, now)
        .await
        .unwrap()
        .code;
    registry.inner.clear();
    let (_sender, receiver) = tokio::sync::watch::channel(device);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task =
        super::spawn_short_code_republisher(app, registry.clone(), receiver, cancel.child_token());
    registry.wait_for_attempts(2).await;
    tokio::time::advance(super::SHORT_CODE_RETRY_INITIAL).await;
    registry.wait_for_attempts(3).await;
    assert_eq!(
        *registry.seeds.lock().unwrap(),
        vec![
            *failed_code.record_seed(0),
            *healthy.record_seed(0),
            *failed_code.record_seed(0)
        ]
    );
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn failed_friend_card_updates_do_not_age_or_starve_a_space_retry() {
    let alice = local_account(ALICE_WORDS, "retry-friend-card", 83).await;
    let registry = retry_registry(0, false);
    let now = super::republish_now_ms().unwrap();
    let friend = alice
        .app
        .short_codes()
        .friend_code(&registry.inner, &alice.invite(), now)
        .await
        .unwrap();
    let space = alice
        .app
        .short_codes()
        .create_space_code(&registry.inner, &join_link_text(0x35), now + DAY_MS, now)
        .await
        .unwrap()
        .code;
    let friend_seed = *friend.record_seed(0);
    let space_seed = *space.record_seed(0);
    registry.unreachable_seeds.lock().unwrap().push(space_seed);
    let (sender, receiver) = tokio::sync::watch::channel(Arc::clone(&alice.device));
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = super::spawn_short_code_republisher(
        Arc::clone(&alice.app),
        registry.clone(),
        receiver,
        cancel.child_token(),
    );
    registry.wait_for_seed(space_seed, 1).await;
    let started = registry.seed_times(space_seed)[0];
    registry.unreachable_seeds.lock().unwrap().push(friend_seed);
    for index in 0..6 {
        let card = relay_refreshed_card(&alice, index + 2);
        alice
            .app
            .install_local_hub_card(&card, 2_000 + u64::from(index))
            .unwrap();
        sender.send(Arc::clone(&alice.device)).unwrap();
        registry
            .wait_for_seed(friend_seed, index as usize + 2)
            .await;
        tokio::time::advance(std::time::Duration::from_millis(100)).await;
    }
    tokio::time::advance(std::time::Duration::from_millis(400)).await;
    registry.wait_for_seed(space_seed, 2).await;
    assert_eq!(
        registry.seed_times(space_seed)[1] - started,
        std::time::Duration::from_secs(1)
    );
    for index in 0..6 {
        let card = relay_refreshed_card(&alice, index + 8);
        alice
            .app
            .install_local_hub_card(&card, 3_000 + u64::from(index))
            .unwrap();
        sender.send(Arc::clone(&alice.device)).unwrap();
        registry
            .wait_for_seed(friend_seed, index as usize + 9)
            .await;
        tokio::time::advance(std::time::Duration::from_millis(100)).await;
    }
    tokio::time::advance(std::time::Duration::from_millis(1_400)).await;
    registry.wait_for_seed(space_seed, 3).await;
    let attempts = registry.seed_times(space_seed);
    assert_eq!(attempts[2] - attempts[1], std::time::Duration::from_secs(2));
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn partial_relay_acceptance_keeps_a_code_resolvable_without_early_retries() {
    let (_dir, app, device, registry, code, link) = retry_fixture(0, false).await;
    registry.partial_relays.store(true, Ordering::Release);
    let (_sender, receiver) = tokio::sync::watch::channel(device);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = super::spawn_short_code_republisher(
        Arc::clone(&app),
        registry.clone(),
        receiver,
        cancel.child_token(),
    );
    registry.wait_for_attempts(1).await;
    assert_eq!(
        app.short_codes()
            .resolve(
                registry.as_ref(),
                &code.display(),
                super::republish_now_ms().unwrap()
            )
            .await
            .unwrap(),
        ResolvedShortCode::SpaceJoin { link_text: link }
    );
    tokio::time::advance(super::SHORT_CODE_RETRY_MAX).await;
    assert_eq!(registry.attempts.lock().unwrap().len(), 1);
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn cancelling_the_republisher_interrupts_an_in_flight_publish() {
    let (_dir, app, device, registry, _code, _link) = retry_fixture(0, true).await;
    let (_sender, receiver) = tokio::sync::watch::channel(device);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task =
        super::spawn_short_code_republisher(app, registry.clone(), receiver, cancel.child_token());
    registry.wait_for_attempts(1).await;
    cancel.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
}

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct LocalAccount {
    directory: TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    card: hub_core::hub_card::HubCard,
}

impl LocalAccount {
    fn invite(&self) -> FriendInvite {
        FriendInvite::new(self.card.clone()).expect("the card fits a friend invite")
    }

    /// The invite the friend codes stand for, as the account network makes
    /// it: the card without its device route.
    fn code_invite(&self) -> FriendInvite {
        crate::account_friendship::code_invite_of_card(&self.card, &self.device).unwrap()
    }
}

/// A `yapjoin1:` link text for a Space of room id `room`.
fn join_link_text(room: u8) -> String {
    let address = IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[0x22; 32]).public())
        .with_ip_addr("192.168.1.20:4433".parse().unwrap())
        .with_relay_url("https://relay.example".parse().unwrap());
    ScopedJoinLink::new(
        RoomId::from_bytes([room; 32]),
        hub_core::ids::RoomOperationId::from_bytes([0x6e; 32]),
        hub_crypto::RoomJoinLinkKey::from_seed(zeroize::Zeroizing::new([room; 32])),
        ScopedEndpointHint::from_endpoint_addr(&address).expect("a dialable hint"),
    )
    .into_text()
    .expect("the join link encodes")
}

/// Plan slice FF1: the short friend code stands for the account's friend
/// invite and the owner's display name. Another account resolves it --
/// through the pkarr packets, the seal, the publisher binding and the
/// chunking -- to the very invite, and sends an ordinary friend request with
/// it, which the code's owner receives as pending. A friend invite fits in
/// at most four records.
#[tokio::test]
async fn a_friend_code_stands_for_the_invite_and_a_request_goes_out() {
    let alice = local_account(ALICE_WORDS, "ff1-alice", 11).await;
    let bob = local_account(BOB_WORDS, "ff1-bob", 41).await;
    let registry = MemoryShortCodeRegistry::default();
    name_profile(&alice, "Alice");

    let invite = alice.invite();
    let text = invite.encode().unwrap();
    let binary = ticket_binary(ShortTicketKind::FriendInvite, &text).unwrap();
    let code = alice
        .app
        .short_codes()
        .friend_code(&registry, &invite, NOW_MS)
        .await
        .unwrap();
    let records = registry.record_count();
    println!(
        "FF1 friend invite: {} text characters, {} binary bytes, {records} records of at most \
         {SHORT_CODE_CHUNK_BYTES} bytes",
        text.len(),
        binary.len()
    );
    assert!((1..=4).contains(&records), "{records} records");
    assert_eq!(
        alice
            .app
            .short_codes()
            .friend_code(&registry, &invite, NOW_MS + 1_000)
            .await,
        Ok(code),
        "the kept code is the one handed out again"
    );

    let resolved = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display().to_lowercase(), NOW_MS)
        .await
        .unwrap();
    let ResolvedShortCode::FriendInvite {
        invite: resolved,
        display_name,
        request_work_bits,
    } = resolved
    else {
        panic!("a friend code stands for a friend invite");
    };
    assert_eq!(resolved, invite);
    assert_eq!(display_name.as_deref(), Some("Alice"));
    assert_eq!(request_work_bits, 0, "a calm account asks no work");

    request_through_mailbox(&bob, &alice, resolved.card(), 90);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// R-FRIEND-1: whoever knows a short code can write records under it, but
/// a ticket signed by any key but its owner's publisher key is refused --
/// before the owner published (a squatter), and after (an overwrite) -- and
/// the owner's next republish puts the code back.
#[tokio::test]
async fn another_account_cannot_publish_for_someone_elses_code() {
    let alice = local_account(ALICE_WORDS, "rf1-alice", 47).await;
    let bob = local_account(BOB_WORDS, "rf1-bob", 71).await;
    let registry = MemoryShortCodeRegistry::default();
    let invite = alice.invite();
    let code = alice
        .app
        .short_codes()
        .friend_code(&registry, &invite, NOW_MS)
        .await
        .unwrap();

    // Bob's own invite, sealed under Alice's code with Bob's own key, as
    // anyone holding the code can.
    let attacker = ShortCodePublisher::generate(&mut PatternEntropy(0x61)).unwrap();
    let bob_text = bob.invite().encode().unwrap();
    let bob_ticket = ticket_binary(ShortTicketKind::FriendInvite, &bob_text).unwrap();
    let forge = |secret| {
        seal_short_ticket(
            &code,
            &secret,
            &attacker,
            &ShortTicket {
                kind: ShortTicketKind::FriendInvite,
                ticket: &bob_ticket,
                label: Some("Alice"),
                expires_at_ms: Some(NOW_MS + DAY_MS / 2),
                friend_request_work_bits: 0,
            },
            &mut PatternEntropy(0x62),
        )
        .unwrap()
    };
    let guessed = generate_code_secret(&mut PatternEntropy(0x64)).unwrap();
    for secret in [[0x63; 16], guessed] {
        let squatter = MemoryShortCodeRegistry::default();
        for (index, chunk) in forge(secret).iter().enumerate() {
            let seed = code.record_seed(u8::try_from(index).unwrap());
            squatter.publish(&seed, chunk).await.unwrap();
            registry.publish(&seed, chunk).await.unwrap();
        }
        assert_eq!(
            bob.app
                .short_codes()
                .resolve(&squatter, &code.display(), NOW_MS)
                .await,
            Err(ShortCodeUseError::Unbound),
            "a squatted code"
        );
        assert_eq!(
            bob.app
                .short_codes()
                .resolve(&registry, &code.display(), NOW_MS)
                .await,
            Err(ShortCodeUseError::Unbound),
            "an overwritten code"
        );
    }

    alice
        .app
        .short_codes()
        .republish(&registry, NOW_MS)
        .await
        .unwrap();
    let Ok(ResolvedShortCode::FriendInvite {
        invite: resolved, ..
    }) = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await
    else {
        panic!("the owner's republish puts the code back");
    };
    assert_eq!(resolved, invite);
}

/// R-FRIEND-1: a short friend code lives a day. Resolved after that, it is
/// refused `Expired`; republishing makes it anew once less than an hour of
/// it is left.
#[tokio::test]
async fn a_short_friend_code_expires_after_a_day_and_is_made_anew() {
    let alice = local_account(ALICE_WORDS, "rf1-expire-alice", 53).await;
    let bob = local_account(BOB_WORDS, "rf1-expire-bob", 73).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let code = codes
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    let ends = NOW_MS + crate::FRIEND_CODE_LIFETIME_MS;
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.display(), ends)
            .await,
        Err(ShortCodeUseError::Expired)
    );
    assert!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.display(), ends - 1)
            .await
            .is_ok()
    );
    assert_eq!(codes.current_friend_code(ends - 1), Ok(Some(code)));
    assert_eq!(codes.current_friend_code(ends), Ok(None));

    let due = ends - crate::FRIEND_CODE_RENEW_BEFORE_MS;
    let report = codes.republish(&registry, due - 1).await.unwrap();
    assert!(!report.renewed_friend_code);
    assert_eq!(codes.current_friend_code(due - 1), Ok(Some(code)));
    let report = codes.republish(&registry, due).await.unwrap();
    assert!(report.renewed_friend_code);
    let renewed = codes.current_friend_code(due).unwrap().unwrap();
    assert_ne!(renewed, code);
    assert!(
        bob.app
            .short_codes()
            .resolve(&registry, &renewed.display(), ends + DAY_MS / 2)
            .await
            .is_ok()
    );
}

/// R-FRIEND-1: the permanent friend code -- the publisher key and a secret,
/// never typed -- round trips through its text, resolves to the account's
/// invite, survives a restart, and is not the short code; rotating it
/// leaves the old one to lapse.
#[tokio::test]
async fn the_permanent_friend_code_round_trips_and_rotates() {
    let alice = local_account(ALICE_WORDS, "rf1-permanent-alice", 57).await;
    let bob = local_account(BOB_WORDS, "rf1-permanent-bob", 77).await;
    let registry = MemoryShortCodeRegistry::default();
    let invite = alice.invite();
    let permanent = alice
        .app
        .short_codes()
        .permanent_friend_code(&registry, &invite, NOW_MS)
        .await
        .unwrap();
    assert_eq!(
        alice.app.short_codes().current_friend_code(NOW_MS),
        Ok(None),
        "a permanent code makes no short code"
    );
    let text = permanent.encode();
    assert_eq!(PermanentCode::parse(&text), Ok(permanent));
    let ResolvedShortCode::FriendInvite {
        invite: resolved, ..
    } = bob
        .app
        .short_codes()
        .resolve(&registry, &format!(" {text} "), u64::MAX)
        .await
        .unwrap()
    else {
        panic!("a permanent friend code stands for a friend invite");
    };
    assert_eq!(resolved, invite);

    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    assert_eq!(codes.current_permanent_friend_code(), Ok(Some(permanent)));
    assert_eq!(
        codes
            .permanent_friend_code(&registry, &invite, NOW_MS)
            .await,
        Ok(permanent),
        "the kept code is the one handed out again"
    );
    let rotated = codes
        .rotate_permanent_friend_code(&registry, &invite, NOW_MS)
        .await
        .unwrap();
    assert_ne!(rotated, permanent);
    assert_eq!(rotated.publisher(), permanent.publisher());
    registry.clear();
    codes.republish(&registry, NOW_MS).await.unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &text, NOW_MS)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
    assert!(
        bob.app
            .short_codes()
            .resolve(&registry, &rotated.encode(), NOW_MS)
            .await
            .is_ok()
    );
}

/// Plan slice FF1: a Space code stands for its join link until it expires:
/// another app resolves it to the very link text, and after the expiry to
/// `Expired`. Revoking it stops its republishing, so once the relay lets the
/// records lapse, it is gone. A Space code lives a week at most.
#[tokio::test]
async fn a_space_code_stands_for_its_link_until_it_expires_or_is_revoked() {
    let alice = local_account(ALICE_WORDS, "ff1-space-alice", 13).await;
    let bob = local_account(BOB_WORDS, "ff1-space-bob", 43).await;
    let registry = MemoryShortCodeRegistry::default();
    let link = join_link_text(0x11);

    let shared = alice
        .app
        .short_codes()
        .create_space_code(&registry, &link, NOW_MS + DAY_MS, NOW_MS)
        .await
        .unwrap();
    assert_eq!(shared.room_id, RoomId::from_bytes([0x11; 32]));
    assert_eq!(shared.invite_operation_id, None);
    assert_eq!(shared.expires_at_ms, NOW_MS + DAY_MS);
    assert_eq!(
        alice
            .app
            .short_codes()
            .space_codes(shared.room_id, NOW_MS)
            .unwrap(),
        vec![shared]
    );

    let display = shared.code.display();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &display, NOW_MS)
            .await,
        Ok(ResolvedShortCode::SpaceJoin { link_text: link })
    );
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &display, NOW_MS + DAY_MS)
            .await,
        Err(ShortCodeUseError::Expired)
    );

    assert!(
        alice
            .app
            .short_codes()
            .revoke_space_code(&shared.code)
            .unwrap()
    );
    registry.clear();
    let report = alice
        .app
        .short_codes()
        .republish(&registry, NOW_MS)
        .await
        .unwrap();
    assert_eq!(report.published, 0);
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &display, NOW_MS)
            .await,
        Err(ShortCodeUseError::NotFound)
    );

    let longest = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &join_link_text(0x15),
            NOW_MS + 30 * DAY_MS,
            NOW_MS,
        )
        .await
        .unwrap();
    assert_eq!(longest.expires_at_ms, NOW_MS + 7 * DAY_MS);
}

/// Plan slice FF1: the kept codes outlive the app, and republishing brings
/// them back after the relay let them lapse; an expired Space code is
/// forgotten instead, and a short friend code past its day is made anew.
#[tokio::test]
async fn kept_codes_survive_a_restart_and_come_back_when_republished() {
    let alice = local_account(ALICE_WORDS, "ff1-restart-alice", 17).await;
    let registry = MemoryShortCodeRegistry::default();
    let friend = alice
        .app
        .short_codes()
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    let lasting = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &join_link_text(0x12),
            NOW_MS + 7 * DAY_MS,
            NOW_MS,
        )
        .await
        .unwrap();
    let brief = alice
        .app
        .short_codes()
        .create_space_code(&registry, &join_link_text(0x13), NOW_MS + DAY_MS, NOW_MS)
        .await
        .unwrap();

    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    assert_eq!(codes.current_friend_code(NOW_MS), Ok(Some(friend)));
    assert_eq!(
        codes.space_codes(lasting.room_id, NOW_MS).unwrap(),
        vec![lasting]
    );
    assert!(codes.has_codes().unwrap());

    registry.clear();
    let later = NOW_MS + 2 * DAY_MS;
    let report = codes.republish(&registry, later).await.unwrap();
    assert_eq!(report.expired, 1);
    assert_eq!(report.published, 2);
    assert_eq!(report.failed, 0);
    assert!(report.renewed_friend_code);
    assert_eq!(
        codes.space_codes(lasting.room_id, later).unwrap(),
        vec![lasting]
    );
    assert!(codes.space_codes(brief.room_id, later).unwrap().is_empty());
    let renewed = codes.current_friend_code(later).unwrap().unwrap();
    assert_ne!(renewed, friend);
    assert!(matches!(
        codes.resolve(&registry, &renewed.display(), later).await,
        Ok(ResolvedShortCode::FriendInvite { .. })
    ));
    assert!(matches!(
        codes
            .resolve(&registry, &lasting.code.display(), later)
            .await,
        Ok(ResolvedShortCode::SpaceJoin { .. })
    ));
}

/// Plan slice FF1: rotating the friend code keeps only the new one: once the
/// relay lets the old records lapse, only the new code resolves.
#[tokio::test]
async fn a_rotated_friend_code_replaces_the_old_one() {
    let alice = local_account(ALICE_WORDS, "ff1-rotate-alice", 19).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let old = codes
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    let new = codes
        .rotate_friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    assert_ne!(old, new);
    assert_eq!(codes.current_friend_code(NOW_MS), Ok(Some(new)));

    registry.clear();
    codes.republish(&registry, NOW_MS).await.unwrap();
    assert_eq!(
        codes.resolve(&registry, &old.display(), NOW_MS).await,
        Err(ShortCodeUseError::NotFound)
    );
    assert!(
        codes
            .resolve(&registry, &new.display(), NOW_MS)
            .await
            .is_ok()
    );
}

/// Test round 1, T33: an invite resolved before its owner rotated the code
/// still names the owner's card, which a rotation leaves as it was, so the
/// request sent with it arrives; only the old code itself stops resolving
/// once its records lapse.
#[tokio::test]
async fn a_request_by_an_invite_resolved_before_a_rotation_still_arrives() {
    let alice = local_account(ALICE_WORDS, "t33-rotate-alice", 37).await;
    let bob = local_account(BOB_WORDS, "t33-rotate-bob", 67).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let old = codes
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    let ResolvedShortCode::FriendInvite {
        invite: resolved, ..
    } = bob
        .app
        .short_codes()
        .resolve(&registry, &old.display(), NOW_MS)
        .await
        .unwrap()
    else {
        panic!("a friend code stands for a friend invite");
    };

    codes
        .rotate_friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    registry.clear();
    codes.republish(&registry, NOW_MS).await.unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &old.display(), NOW_MS)
            .await,
        Err(ShortCodeUseError::NotFound)
    );

    request_through_mailbox(&bob, &alice, resolved.card(), 91);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// Test round 1, T33: the friend code follows the account's HubCard. Once
/// the card moves to another mailbox, a republishing pass has the kept code
/// stand for the new card's invite, so a sender resolving the code reaches
/// the new mailbox without the owner opening the code again. A pass over an
/// unchanged card, or with a device that signed no card, changes nothing.
#[tokio::test]
async fn the_friend_code_follows_the_card_to_a_new_mailbox() {
    let alice = local_account(ALICE_WORDS, "t33-follow-alice", 29).await;
    let bob = local_account(BOB_WORDS, "t33-follow-bob", 59).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let code = codes
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    assert!(
        !codes.follow_current_card(&alice.device, NOW_MS).unwrap(),
        "the kept code already stands for the current card"
    );

    let moved = rotated_card(&alice, 2, 0x5c, Vec::new());
    alice.app.install_local_hub_card(&moved, 2_000).unwrap();
    let stranger = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x71)).unwrap();
    assert!(
        !codes.follow_current_card(&stranger, NOW_MS).unwrap(),
        "only the card's signer makes its invite"
    );
    assert!(codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    assert!(
        !codes.follow_current_card(&alice.device, NOW_MS).unwrap(),
        "an unchanged card changes nothing"
    );
    codes.republish(&registry, NOW_MS).await.unwrap();

    let resolved = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await
        .unwrap();
    let ResolvedShortCode::FriendInvite {
        invite: resolved, ..
    } = resolved
    else {
        panic!("a friend code stands for a friend invite");
    };
    assert_eq!(resolved.card(), &moved);
    assert_ne!(
        resolved.card().unsigned.mailbox_service_endpoint_id,
        alice.card.unsigned.mailbox_service_endpoint_id
    );
}

/// Test round 1, T33: a card past the 2 KB an invite holds is shared without
/// its inline proof and its route -- the very card its device answers a
/// governance bootstrap for -- and a sender holding the governance such a
/// bootstrap fetched sends its request to that card. Before, the request
/// insisted on the proof the invite had dropped and always failed
/// `ManifestResolutionRequired`, whether the owner was online or not.
#[tokio::test]
async fn a_card_past_two_kilobytes_is_shared_without_its_proof_and_still_befriended() {
    let alice = local_account(ALICE_WORDS, "t33-large-alice", 31).await;
    let bob = local_account(BOB_WORDS, "t33-large-bob", 61).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let code = codes
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();

    let large = rotated_card(&alice, 2, 0x5d, padding_relay_urls(&alice));
    assert!(encode_canonical_body(&large).unwrap().len() > QR_HUB_CARD_PAYLOAD_BYTES);
    alice.app.install_local_hub_card(&large, 2_000).unwrap();
    assert!(codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    codes.republish(&registry, NOW_MS).await.unwrap();

    let resolved = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await
        .unwrap();
    let ResolvedShortCode::FriendInvite {
        invite: resolved, ..
    } = resolved
    else {
        panic!("a friend code stands for a friend invite");
    };
    let shared = resolved.card();
    assert!(shared.unsigned.inline_manifest_proof.is_none());
    assert!(shared.unsigned.route.is_none());
    assert_eq!(
        shared.unsigned.mailbox_service_relay_urls,
        large.unsigned.mailbox_service_relay_urls
    );
    assert_eq!(shared.unsigned.rotation_epoch, 2);

    // What `HubApp::import_hub_card_via_bootstrap` stores once alice's
    // device answered with her governance.
    let manifest = alice.authority.manifest();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(manifest, alice.authority.operations())
        .unwrap();
    let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
    let verified = verify_hub_card(shared, manifest).unwrap();
    bob.app
        .store()
        .hub_cards()
        .put_bootstrap_contact(
            bob.account_id,
            &validated,
            &verified,
            alice.authority.operations(),
        )
        .unwrap();

    request_through_mailbox(&bob, &alice, shared, 92);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// Plan slice FF1: a code that is no code, one nobody published, a relay
/// that is down, and records that do not open with the code are told apart.
#[tokio::test]
async fn codes_fail_as_they_should() {
    let alice = local_account(ALICE_WORDS, "ff1-fail-alice", 23).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    for malformed in [
        "",
        "7K2P-9QXM",
        "4XH2K-9MQ7",
        "4XH2K-9MQ7U",
        "yapjoin1:AAAA",
        "yapcode1:AAAA",
    ] {
        assert_eq!(
            codes.resolve(&registry, malformed, NOW_MS).await,
            Err(ShortCodeUseError::Malformed),
            "{malformed}"
        );
    }
    assert_eq!(
        codes.resolve(&registry, "4XH2K-9MQ7R", NOW_MS).await,
        Err(ShortCodeUseError::NotFound)
    );

    // Records sealed under one code, published under another's keys.
    let publisher = ShortCodePublisher::generate(&mut PatternEntropy(1)).unwrap();
    let sealed_under = ShortCode::parse("4XH2K-9MQ7R").unwrap();
    let published_under = ShortCode::parse("4XH2K-9MQ7S").unwrap();
    let chunks = seal_short_ticket(
        &sealed_under,
        &[0x11; 16],
        &publisher,
        &ShortTicket {
            kind: ShortTicketKind::SpaceJoin,
            ticket: b"ticket",
            label: None,
            expires_at_ms: Some(NOW_MS + DAY_MS),
            friend_request_work_bits: 0,
        },
        &mut PatternEntropy(1),
    )
    .unwrap();
    assert!(chunks.len() <= SHORT_CODE_MAX_CHUNKS);
    registry
        .publish(&published_under.record_seed(0), &chunks[0])
        .await
        .unwrap();
    assert_eq!(
        codes.resolve(&registry, "4XH2K-9MQ7S", NOW_MS).await,
        Err(ShortCodeUseError::Unreadable)
    );

    registry.set_unreachable(true);
    assert_eq!(
        codes.resolve(&registry, "4XH2K-9MQ7R", NOW_MS).await,
        Err(ShortCodeUseError::Unreachable)
    );
    assert_eq!(
        codes
            .create_space_code(&registry, &join_link_text(0x14), NOW_MS + DAY_MS, NOW_MS)
            .await,
        Err(ShortCodeUseError::Unreachable)
    );
    assert!(
        !codes.has_codes().unwrap(),
        "a code that never reached the relay is not kept"
    );
    registry.set_unreachable(false);
    assert_eq!(
        codes
            .create_space_code(&registry, "yapinvite1:AAAA", NOW_MS + DAY_MS, NOW_MS)
            .await,
        Err(ShortCodeUseError::TicketMalformed)
    );
    assert_eq!(
        codes
            .create_space_code(&registry, &join_link_text(0x14), NOW_MS, NOW_MS)
            .await,
        Err(ShortCodeUseError::Expired)
    );
}

/// Names `local`'s profile `name`, as the account view a friend code's
/// label comes from shows it.
fn name_profile(local: &LocalAccount, name: &str) {
    local
        .app
        .profile_authoring()
        .set(
            &local.device,
            crate::ProfileUpdate {
                display_name: BoundedString::new(name.to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
            },
            NOW_MS - 1_000,
        )
        .unwrap();
}

/// `from` sends `to` a friend request by `card`, `to`'s card as `from` holds
/// it, and `to` takes it in from its mailbox.
fn request_through_mailbox(from: &LocalAccount, to: &LocalAccount, card: &HubCard, marker: u8) {
    let requested = from
        .app
        .friend_authoring()
        .request(
            &*from.device,
            from.authority.clone(),
            &from.card,
            card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            None,
            NOW_MS,
            &mut PatternEntropy(marker),
        )
        .unwrap();
    let authority = finalized_authority(&requested.request.authority, &requested.authority_plan);
    FriendRequestIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(
        FriendControlBody::Request(requested.request),
        &authority,
    )
    .unwrap();
}

/// `local`'s card at `rotation_epoch`, naming the mailbox the key
/// `[mailbox; 32]` stands for, reached through `relay_urls`.
fn rotated_card(
    local: &LocalAccount,
    rotation_epoch: u32,
    mailbox: u8,
    relay_urls: Vec<String>,
) -> HubCard {
    let mailbox_service_endpoint_id = IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&[mailbox; 32])
            .public()
            .as_bytes(),
    );
    let relay_urls = relay_urls
        .into_iter()
        .map(|url| BoundedString::new(url).unwrap())
        .collect();
    local
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch,
            mailbox_service_endpoint_id,
            mailbox_service_relay_urls: RelayUrls::new(relay_urls).unwrap(),
            ..local.card.unsigned.clone()
        })
        .unwrap()
}

/// Changes the current card without moving mailbox service during its grace.
fn relay_refreshed_card(local: &LocalAccount, rotation_epoch: u32) -> HubCard {
    local
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch,
            mailbox_service_relay_urls: RelayUrls::new(vec![
                BoundedString::new(format!("https://relay-{rotation_epoch}.example")).unwrap(),
            ])
            .unwrap(),
            ..local.card.unsigned.clone()
        })
        .unwrap()
}

/// Four relay URLs that take `local`'s card past the 2 KB an invite holds
/// while its inline proof rides along, and leave it well within them without
/// the proof and the route.
fn padding_relay_urls(local: &LocalAccount) -> Vec<String> {
    let bare = local
        .device
        .sign_hub_card(HubCardUnsigned {
            route: None,
            inline_manifest_proof: None,
            ..local.card.unsigned.clone()
        })
        .unwrap();
    let room = QR_HUB_CARD_PAYLOAD_BYTES - encode_canonical_body(&bare).unwrap().len() - 128;
    (0..4)
        .map(|index| {
            let url = format!("https://relay{index}.example.invalid/");
            let padding = "a".repeat(room / 4 - url.len());
            format!("{url}{padding}")
        })
        .collect()
}

fn contact_state(local: &LocalAccount, peer: AccountId) -> Option<AccountContactState> {
    local
        .app
        .project_account(local.account_id, 9_000)
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == peer)
        .map(|contact| contact.state)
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

async fn local_account(words: &str, password_text: &str, marker: u8) -> LocalAccount {
    let fixture = AccountFixture::new(words, marker);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &fixture, words, password_text, marker);
    let account_id = fixture.root.account_id();
    let device = Arc::new(fixture.device);
    let authority = app.current_manifest_authority(account_id).unwrap();
    let card = hub_card(account_id, &device, &authority, marker);
    app.install_local_hub_card(&card, 1_000).unwrap();
    LocalAccount {
        directory,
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
    marker: u8,
) -> hub_core::hub_card::HubCard {
    let proof = ManifestProofBytes::new(
        encode_canonical_body(&hub_core::manifest::ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: authority.manifest().clone(),
            governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                authority.operations().to_vec(),
            )
            .unwrap(),
            checkpoint: None,
        })
        .unwrap(),
    )
    .unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(7); 32]);
    let endpoint_id = IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
            .public()
            .as_bytes(),
    );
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
            mailbox_service_endpoint_id: endpoint_id,
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([marker; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
        })
        .unwrap()
}

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    authorization: hub_core::governance::GovernanceEnvelope,
    endpoint_secret: IrohEndpointSecret,
}

impl AccountFixture {
    fn new(words: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(words)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(9); 32]);
        let endpoint_id = IrohEndpointId::from_bytes(
            *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
                .public()
                .as_bytes(),
        );
        let authorization = root
            .authorize_device(
                &device,
                endpoint_id,
                MailboxInboxId::from_bytes([marker; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        Self {
            root,
            device,
            authorization,
            endpoint_secret,
        }
    }
}

fn install_initial_account(
    app: &HubApp,
    account: &AccountFixture,
    words: &str,
    password_text: &str,
    marker: u8,
) {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let password = VaultPassword::new(password_text);
    let root_vault =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(marker + 1))
            .unwrap();
    let device_vault = VaultRecord::seal_device_password(
        account.root.account_id(),
        &account.device,
        &account.endpoint_secret,
        &password,
        &mut PatternEntropy(marker + 2),
    )
    .unwrap();
    app.store()
        .install_initial_identity(
            &InitialIdentity::new(root_vault, device_vault, account.authorization.clone()).unwrap(),
        )
        .unwrap();
    let governance = validate_complete_governance(
        account.root.account_id(),
        std::slice::from_ref(&account.authorization),
    )
    .unwrap();
    let manifest = governance.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, std::slice::from_ref(&account.authorization))
        .unwrap();
    app.persist_validated_manifest(&catalog, manifest.manifest_id)
        .unwrap();
    app.rebuild_account_view(account.root.account_id()).unwrap();
}

/// The republish cadences: a pass comes inside every renewal window, so a
/// short friend code is made anew before it expires, and 24 devices behind
/// one IP address (the bot swarm on one machine, a household, mobile CGNAT),
/// each sharing both friend codes at their largest and its address record,
/// stay under our pkarr relay's limit on writes from that address in steady
/// state.
#[test]
fn the_republish_cadences_fit_the_pkarr_relays_write_limit() {
    use hub_net::{ADDRESS_RECORD_REPUBLISH_EVERY, short_code_registry::RELAY_WRITE_REFILL};

    assert_eq!(
        super::SHORT_CODE_REPUBLISH_EVERY,
        std::time::Duration::from_secs(45 * 60)
    );
    assert_eq!(
        ADDRESS_RECORD_REPUBLISH_EVERY,
        std::time::Duration::from_secs(15 * 60)
    );
    assert!(
        super::SHORT_CODE_REPUBLISH_EVERY.as_millis()
            < u128::from(super::FRIEND_CODE_RENEW_BEFORE_MS)
    );

    let devices = 24.0;
    // The short and the permanent friend code, each at its most records.
    let code_records = 2.0 * SHORT_CODE_MAX_CHUNKS as f64;
    let code_writes = devices * code_records / super::SHORT_CODE_REPUBLISH_EVERY.as_secs_f64();
    let address_writes = devices / ADDRESS_RECORD_REPUBLISH_EVERY.as_secs_f64();
    let limit = 1.0 / RELAY_WRITE_REFILL.as_secs_f64();
    assert!(
        code_writes + address_writes < limit,
        "{code_writes} + {address_writes} writes/s against {limit}"
    );
}

/// `local_account`'s card as a running device makes it: with its device
/// route (two IPv4 and two IPv6 addresses, sorted, and our relay, issued at
/// `route_issued_at_ms`) and the mailbox's addresses and relay.
fn running_card(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    authority: &CurrentManifestAuthority,
    marker: u8,
    route_issued_at_ms: u64,
) -> HubCard {
    use hub_core::manifest::{
        DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, DirectRouteAddress,
    };
    let relays = || {
        RelayUrls::new(vec![
            BoundedString::new("https://eu-1.relay.yappers.io/".to_owned()).unwrap(),
        ])
        .unwrap()
    };
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation: route_issued_at_ms,
            issued_at_ms: route_issued_at_ms,
            expires_at_ms: route_issued_at_ms + 600_000,
            hint_mode: DeviceRouteHintMode::DIRECT_AND_RELAY,
            direct_addresses: DeviceRouteDirectAddresses::new(vec![
                DirectRouteAddress::Ipv4 {
                    octets: [88, 230, 14, 7],
                    port: 52_413,
                },
                DirectRouteAddress::Ipv4 {
                    octets: [192, 168, 1, 23],
                    port: 52_413,
                },
                DirectRouteAddress::Ipv6 {
                    octets: [
                        0x2a, 0x02, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x12, 0x34,
                    ],
                    port: 52_414,
                },
                DirectRouteAddress::Ipv6 {
                    octets: [
                        0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0x1a, 0x2b, 0, 0, 0, 0, 0x3c, 0x4d,
                    ],
                    port: 52_414,
                },
            ])
            .unwrap(),
            relay_urls: relays(),
        })
        .unwrap();
    let card = hub_card(account_id, device, authority, marker);
    device
        .sign_hub_card(HubCardUnsigned {
            route: Some(route),
            mailbox_service_direct_addresses: DirectAddresses::new(vec![
                BoundedString::new("203.0.113.10:7843".to_owned()).unwrap(),
                BoundedString::new("[2a0a:4cc0:1:1c7::1]:7843".to_owned()).unwrap(),
            ])
            .unwrap(),
            mailbox_service_relay_urls: relays(),
            ..card.unsigned
        })
        .unwrap()
}

/// `local_account` with [`running_card`] in place of its plain card.
async fn running_account(words: &str, password_text: &str, marker: u8) -> LocalAccount {
    let fixture = AccountFixture::new(words, marker);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &fixture, words, password_text, marker);
    let account_id = fixture.root.account_id();
    let device = Arc::new(fixture.device);
    let authority = app.current_manifest_authority(account_id).unwrap();
    let card = running_card(account_id, &device, &authority, marker, NOW_MS - 1_000);
    app.install_local_hub_card(&card, NOW_MS).unwrap();
    LocalAccount {
        directory,
        app,
        account_id,
        device,
        authority,
        card,
    }
}

/// How long after the network comes up a fresh account's short friend code
/// shows when asked for, against our pkarr relay as iroh-dns-server limits
/// it (two writes from one address at once, then one per four seconds), the
/// address record having taken one write as the network came up; with the
/// republisher readying the code for `readied_for` first, when given. Also
/// how many records the code took.
async fn time_a_fresh_friend_code(
    marker: u8,
    readied_for: Option<std::time::Duration>,
) -> (std::time::Duration, usize) {
    use hub_net::short_code_registry::{PkarrShortCodeRegistry, test_support::SimulatedRelay};

    let alice = running_account(ALICE_WORDS, "timed-friend-code", marker).await;
    let relay = SimulatedRelay::limited();
    let registry = Arc::new(PkarrShortCodeRegistry::over_simulated(&[&relay]));
    let up = tokio::time::Instant::now();
    assert!(relay.other_write(), "the address record went out");
    if let Some(readied_for) = readied_for {
        let app = Arc::clone(&alice.app);
        let device = Arc::clone(&alice.device);
        let registry = Arc::clone(&registry);
        // The republisher's first pass, as the network comes up.
        tokio::spawn(async move {
            super::republish_pass(&app, registry.as_ref(), &device, true, None, NOW_MS).await;
        });
        tokio::time::sleep(readied_for).await;
    }
    let code = alice
        .app
        .short_codes()
        .friend_code(registry.as_ref(), &alice.code_invite(), NOW_MS)
        .await
        .unwrap();
    let shown = up.elapsed();
    assert_eq!(
        alice.app.short_codes().current_friend_code(NOW_MS),
        Ok(Some(code))
    );
    (shown, relay.taken().len())
}

/// Measured on the simulated relay: a fresh account's code (two records,
/// one fewer than with its device route) shows one refill after the network
/// came up when asked for at once, the address record having taken one of
/// the two writes at once, and at once when the republisher readied it for
/// five seconds first; a returning account's code, which the relay still
/// holds from an earlier run, shows at once and costs no write.
#[tokio::test(start_paused = true)]
async fn a_friend_code_shows_within_seconds_of_the_network_coming_up() {
    use hub_net::short_code_registry::{PkarrShortCodeRegistry, test_support::SimulatedRelay};

    let (asked_at_once, records) = time_a_fresh_friend_code(101, None).await;
    let (asked_after_five, _) =
        time_a_fresh_friend_code(102, Some(std::time::Duration::from_secs(5))).await;
    println!(
        "friend code: {records} records; shown {asked_at_once:?} after the network came up when \
         asked at once, {asked_after_five:?} when asked 5 s later with the code readied"
    );
    assert_eq!(records, 2);
    assert!(
        asked_at_once <= std::time::Duration::from_secs(5),
        "{asked_at_once:?}"
    );
    assert_eq!(asked_after_five, std::time::Duration::from_secs(5));

    // A returning account: the code went out in an earlier run.
    let alice = running_account(ALICE_WORDS, "returning-friend-code", 103).await;
    let first = SimulatedRelay::limited();
    let code = alice
        .app
        .short_codes()
        .friend_code(
            &PkarrShortCodeRegistry::over_simulated(&[&first]),
            &alice.code_invite(),
            NOW_MS,
        )
        .await
        .unwrap();
    let invite = alice.code_invite();
    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let relay = SimulatedRelay::limited();
    let registry = PkarrShortCodeRegistry::over_simulated(&[&relay]);
    let up = tokio::time::Instant::now();
    let later = NOW_MS + 3 * 60 * 60 * 1_000;
    assert_eq!(
        reopened
            .short_codes()
            .friend_code(&registry, &invite, later)
            .await,
        Ok(code)
    );
    assert_eq!(up.elapsed(), std::time::Duration::ZERO);
    assert!(relay.taken().is_empty(), "the relay still held it");
}

/// The code asked for goes out first and alone; the other one follows
/// through `publish_friend_code`, and a second ask, or an invite whose card
/// differs in its device route alone, publishes nothing again.
#[tokio::test(start_paused = true)]
async fn the_asked_for_friend_code_goes_out_first_and_alone() {
    use hub_net::short_code_registry::{
        PkarrShortCodeRegistry,
        test_support::{Health, SimulatedRelay},
    };

    let alice = running_account(ALICE_WORDS, "friend-code-first", 104).await;
    let relay = SimulatedRelay::new(Health::Up);
    let registry = PkarrShortCodeRegistry::over_simulated(&[&relay]);
    let codes = alice.app.short_codes();
    let permanent = codes
        .permanent_friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    let permanent_records = relay.taken().len();
    let short = codes
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    let short_records = relay.taken().len() - permanent_records;
    assert!(short_records > 0);
    for index in 0..short_records {
        assert!(
            relay
                .holds(&short.record_seed(u8::try_from(index).unwrap()))
                .is_some()
        );
    }

    // Asked again, and with a renewed device route: nothing to publish.
    let renewed = running_card(
        alice.account_id,
        &alice.device,
        &alice.authority,
        104,
        NOW_MS + 240_000,
    );
    assert_ne!(renewed, alice.card);
    assert_eq!(
        codes
            .friend_code(
                &registry,
                &FriendInvite::new(renewed).unwrap(),
                NOW_MS + 240_000
            )
            .await,
        Ok(short)
    );
    assert_eq!(
        codes
            .permanent_friend_code(&registry, &alice.invite(), NOW_MS)
            .await,
        Ok(permanent)
    );
    assert_eq!(relay.taken().len(), permanent_records + short_records);

    // A changed display name changes what both codes stand for: asking for
    // the short one publishes it alone, and the permanent one follows.
    name_profile(&alice, "Alice");
    codes
        .friend_code(&registry, &alice.invite(), NOW_MS)
        .await
        .unwrap();
    assert_eq!(relay.taken().len(), permanent_records + 2 * short_records);
    assert_eq!(
        codes
            .publish_friend_code(&registry, super::FriendCodeForm::Permanent, NOW_MS)
            .await,
        Ok(true)
    );
    assert_eq!(relay.taken().len(), 2 * (permanent_records + short_records));
}

/// A registry whose every publish takes one slow relay's ten seconds.
struct SlowRegistry {
    inner: MemoryShortCodeRegistry,
}

impl ShortCodeRegistry for SlowRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            self.inner.publish(seed, payload).await
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        self.inner.resolve(seed)
    }
}

/// R3-A-01: a code's chunks publish side by side, so a slow relay's
/// wait is paid once, not once per chunk.
#[tokio::test(start_paused = true)]
async fn a_codes_chunks_publish_side_by_side() {
    let registry = SlowRegistry {
        inner: MemoryShortCodeRegistry::default(),
    };
    let chunks: Vec<Vec<u8>> = (0..SHORT_CODE_MAX_CHUNKS)
        .map(|index| vec![u8::try_from(index).unwrap(); 8])
        .collect();
    let seed_of = |index: u8| zeroize::Zeroizing::new([index.wrapping_add(1); 32]);
    let started = tokio::time::Instant::now();
    super::publish_chunks(&registry, seed_of, &chunks)
        .await
        .unwrap();
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(10));
    for index in 0..SHORT_CODE_MAX_CHUNKS {
        let index = u8::try_from(index).unwrap();
        assert!(
            registry
                .inner
                .resolve(&seed_of(index))
                .await
                .unwrap()
                .is_some()
        );
    }
    let too_many = vec![vec![0_u8; 8]; SHORT_CODE_MAX_CHUNKS + 1];
    assert!(matches!(
        super::publish_chunks(&registry, seed_of, &too_many).await,
        Err(ShortCodeUseError::TooLarge)
    ));
}

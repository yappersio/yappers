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
    bot_add::BotAddPolicy,
    bounded::BoundedString,
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    friend_invite::FriendInvite,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId, RoomId},
    limits::QR_HUB_CARD_PAYLOAD_BYTES,
    manifest::{ManifestProofBytes, RelayUrls},
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, CodeSubject, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PermanentCode, RootSigningKey, SHORT_CODE_CHUNK_BYTES, SHORT_CODE_MAX_CHUNKS, ShortCode,
    ShortCodePublisher, ShortTicket, ShortTicketKind, VaultPassword, VaultRecord,
    generate_code_secret, seal_short_ticket,
};
use hub_net::{
    IrohEndpointAddr,
    short_code_registry::{
        MemoryShortCodeRegistry, ShortCodePublishReport, ShortCodeRegistry, ShortCodeRegistryError,
        ShortCodeRegistryFuture,
    },
};
use hub_store::InitialIdentity;
use hub_viewbase::validate_complete_governance;
use tempfile::TempDir;

use super::{ResolvedShortCode, ShortCodeUseError, publish_chunks, ticket_binary};
use crate::{
    AccountContactState, CurrentManifestAuthority, HubApp, ScopedEndpointHint, ScopedJoinLink,
};
#[path = "short_codes_tests/lifecycle.rs"]
mod lifecycle;
#[path = "short_codes_tests/replicas.rs"]
mod replicas;
#[path = "short_codes_tests/space_short.rs"]
mod space_short;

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
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let notified = self.changed.notified();
                if self
                    .seeds
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|seen| **seen == seed)
                    .count()
                    >= count
                {
                    return;
                }
                notified.await;
            }
        })
        .await
        .expect("the expected publication attempt must be finite");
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
    PermanentCode,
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
        .create_space_code(&registry.inner, &link, Some(now + DAY_MS), None, now)
        .await
        .unwrap()
        .code;
    // Nothing stays owed for the republisher under test (REL-19).
    assert!(app.short_code_state().owed.publish(&registry.inner).await);
    registry.inner.clear();
    (dir, app, device, registry, code, link)
}

/// `code`'s record keys for the record day of [`NOW_MS`]: where a resolver on that day looks.
fn today_keys(code: &ShortCode) -> hub_crypto::ShortCodeRecords {
    code.records(hub_crypto::short_code_record_day(NOW_MS))
        .unwrap()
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
                &code.encode(),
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
    // The pass that succeeds writes the lookup code and its short code, today's record day
    // first and then the days it owes (REL-19).
    let days = hub_crypto::short_code_publish_days(
        super::republish_now_ms().unwrap(),
        super::republish_now_ms().unwrap() + DAY_MS,
    )
    .count();
    let settled = 10 + days;
    registry.wait_for_attempts(settled).await;
    // The relay loses the record: the periodic pass reads it back and
    // publishes it again (a fresh ticket that reads back is left alone).
    registry.inner.clear();
    let periodic_due = registry.attempts.lock().unwrap()[0] + super::SHORT_CODE_REPUBLISH_EVERY;
    tokio::time::advance(
        periodic_due - tokio::time::Instant::now() - std::time::Duration::from_secs(1),
    )
    .await;
    assert_eq!(registry.attempts.lock().unwrap().len(), settled);
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    registry.wait_for_attempts(settled + 2).await;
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
        .create_space_code(
            &registry.inner,
            &join_link_text(0x34),
            Some(now + DAY_MS),
            None,
            now,
        )
        .await
        .unwrap();
    let failed_short = app
        .short_codes()
        .space_code(&failed_code, now)
        .unwrap()
        .unwrap()
        .short
        .map(|short| ShortCode::parse(&short.code).unwrap())
        .unwrap();
    registry.inner.clear();
    let (_sender, receiver) = tokio::sync::watch::channel(device);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task =
        super::spawn_short_code_republisher(app, registry.clone(), receiver, cancel.child_token());
    // The failed lookup code's short code waits with it; the healthy code writes both forms,
    // its short code once per record day; the retry writes only the failed code and its short
    // code.
    let today = |code: &ShortCode| {
        *code
            .records(hub_crypto::short_code_record_day(now))
            .unwrap()
            .record_seed(0)
    };
    let healthy_short = ShortCode::parse(&healthy.short.unwrap().code).unwrap();
    registry.wait_for_seed(today(&healthy_short), 1).await;
    tokio::time::advance(super::SHORT_CODE_RETRY_INITIAL).await;
    registry.wait_for_seed(*failed_code.record_seed(0), 2).await;
    registry.wait_for_seed(today(&failed_short), 1).await;
    let seeds = registry.seeds.lock().unwrap().clone();
    let count = |seed: [u8; 32]| seeds.iter().filter(|seen| **seen == seed).count();
    assert_eq!(seeds[0], *failed_code.record_seed(0));
    assert_eq!(count(*failed_code.record_seed(0)), 2);
    assert_eq!(
        count(*healthy.code.record_seed(0)),
        1,
        "the healthy code is not retried"
    );
    assert_eq!(count(today(&healthy_short)), 1);
    assert_eq!(count(today(&failed_short)), 1);
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn failed_discovery_updates_do_not_age_or_starve_a_space_retry() {
    let alice = local_account(ALICE_WORDS, "retry-friend-card", 83).await;
    let registry = retry_registry(0, false);
    let now = super::republish_now_ms().unwrap();
    let friend = alice
        .app
        .short_codes()
        .friend_code(&registry.inner, &alice.published_invite(), now)
        .await
        .unwrap();
    let space = alice
        .app
        .short_codes()
        .create_space_code(
            &registry.inner,
            &join_link_text(0x35),
            Some(now + DAY_MS),
            None,
            now,
        )
        .await
        .unwrap()
        .code;
    // The short friend code's record day of today is written first.
    let friend_seed = *friend
        .records(hub_crypto::short_code_record_day(now))
        .unwrap()
        .record_seed(0);
    let space_seed = *space.record_seed(0);
    // The relay lost the Space code's record: the first pass publishes it.
    registry.inner.clear();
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
        crate::friend_test_support::advance_epoch(
            &alice.app,
            &alice.mnemonic,
            &alice.device,
            alice.authority.operations(),
            index + 2,
        );
        let _ = alice.published_invite();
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
        crate::friend_test_support::advance_epoch(
            &alice.app,
            &alice.mnemonic,
            &alice.device,
            alice.authority.operations(),
            index + 8,
        );
        let _ = alice.published_invite();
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
    // The lookup code and its short code.
    registry.wait_for_attempts(2).await;
    assert_eq!(
        app.short_codes()
            .resolve(
                registry.as_ref(),
                &code.encode(),
                super::republish_now_ms().unwrap()
            )
            .await
            .unwrap(),
        ResolvedShortCode::SpaceJoin { link_text: link }
    );
    tokio::time::advance(super::SHORT_CODE_RETRY_MAX).await;
    assert_eq!(registry.attempts.lock().unwrap().len(), 2);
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
    mnemonic: AccountMnemonic,
    directory: TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    card: hub_core::hub_card::HubCard,
}

impl LocalAccount {
    /// Confirms mailbox publications before returning a shareable fixture invite.
    fn published_invite(&self) -> FriendInvite {
        crate::friend_test_support::publish_own_discovery(
            self.app.store(),
            &self.device,
            &self.card,
            NOW_MS,
        );
        let label = self.app.short_codes().local_label(self.account_id);
        self.app
            .current_friend_invite(&self.device, label.as_deref().unwrap_or(""))
            .unwrap()
    }

    /// Exact current discovery shared by permanent and temporary friend codes.
    fn code_invite(&self) -> FriendInvite {
        self.published_invite()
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

    let invite = alice.published_invite();
    let text = invite.encode();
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
        Ok(code.clone()),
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

    request_from_discovery(&bob, &alice, &resolved, 90);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// A bot add code is its own record kind and subject: it resolves to the
/// bot's invite and policy, never as a friend code, and both forms live.
#[tokio::test]
async fn a_bot_add_code_resolves_only_as_a_bot_add_code() {
    let alice = local_account(ALICE_WORDS, "bot-add-alice", 101).await;
    let bob = local_account(BOB_WORDS, "bot-add-bob", 103).await;
    let registry = MemoryShortCodeRegistry::default();
    name_profile(&alice, "Helper");
    let invite = alice.published_invite();
    let codes = alice.app.short_codes();
    let code = codes
        .bot_add_code(&registry, &invite, BotAddPolicy::Public, NOW_MS)
        .await
        .unwrap();
    assert!(
        codes
            .bot_add_code_lives(&code.short.display(), NOW_MS)
            .unwrap()
    );
    assert!(
        codes
            .bot_add_code_lives(&code.permanent.encode(), NOW_MS)
            .unwrap()
    );
    let friend = codes.friend_code(&registry, &invite, NOW_MS).await.unwrap();
    assert!(!codes.bot_add_code_lives(&friend.display(), NOW_MS).unwrap());
    // The kept book reopens from disk with the add codes and the friend code.
    *alice
        .app
        .short_code_state()
        .book
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    assert!(
        codes
            .bot_add_code_lives(&code.short.display(), NOW_MS)
            .unwrap()
    );
    assert_eq!(
        codes.current_friend_code(NOW_MS).unwrap(),
        Some(friend.clone())
    );

    for text in [code.short.display(), code.permanent.encode()] {
        let resolved = bob
            .app
            .short_codes()
            .resolve(&registry, &text, NOW_MS)
            .await
            .unwrap();
        let ResolvedShortCode::BotAdd {
            invite: resolved,
            policy,
        } = resolved
        else {
            panic!("a bot add code stands for a bot add ticket");
        };
        assert_eq!(resolved, invite);
        assert_eq!(policy, BotAddPolicy::Public);
    }

    // The record days owed after today's, as the republisher writes them (REL-19).
    assert!(alice.app.short_code_state().owed.publish(&registry).await);
    let ends = NOW_MS + crate::BOT_ADD_CODE_LIFETIME_MS;
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.short.display(), ends)
            .await,
        Err(ShortCodeUseError::Expired)
    );
    assert!(matches!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.permanent.encode(), ends)
            .await,
        Ok(ResolvedShortCode::BotAdd { .. })
    ));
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
    let invite = alice.published_invite();
    let code = alice
        .app
        .short_codes()
        .friend_code(&registry, &invite, NOW_MS)
        .await
        .unwrap();

    // Bob's own invite, sealed under Alice's code with Bob's own key, as
    // anyone holding the code can.
    let attacker = ShortCodePublisher::generate(&mut PatternEntropy(0x61)).unwrap();
    let bob_text = bob.published_invite().encode();
    let bob_ticket = ticket_binary(ShortTicketKind::FriendInvite, &bob_text).unwrap();
    let forge = |secret| {
        seal_short_ticket(
            &today_keys(&code),
            &secret,
            &attacker,
            CodeSubject::Account(alice.account_id),
            &ShortTicket {
                kind: ShortTicketKind::FriendInvite,
                ticket: &bob_ticket,
                label: Some("Alice"),
                expires_at_ms: Some(NOW_MS + DAY_MS / 2),
                friend_request_work_bits: 0,
            },
            &mut PatternEntropy(0x62),
        )
    };
    let guessed = generate_code_secret(&mut PatternEntropy(0x64)).unwrap();
    for secret in [[0x63; 16], guessed] {
        assert_eq!(
            forge(secret),
            Err(hub_crypto::ShortCodeError::Unbound),
            "another publisher cannot seal under Alice's code"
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

/// The HIGH finding: a removed device -- or anyone who copied its kept-codes
/// file -- holds the publisher seed and a live code's secret, but cannot make
/// that code stand for another account or Space. The subject is part of the
/// code derivation, and a sealed ticket's subject must name the payload.
#[tokio::test]
async fn a_publisher_seed_cannot_rebind_a_live_friend_or_space_code() {
    let alice = local_account(ALICE_WORDS, "rt1-alice", 91).await;
    let bob = local_account(BOB_WORDS, "rt1-bob", 93).await;
    let publisher = ShortCodePublisher::generate(&mut PatternEntropy(0x71)).unwrap();
    let secret = generate_code_secret(&mut PatternEntropy(0x72)).unwrap();
    let bob_ticket = ticket_binary(
        ShortTicketKind::FriendInvite,
        &bob.published_invite().encode(),
    )
    .unwrap();

    // Permanent friend code: Alice's code, sealed with Alice's publisher
    // seed and secret, but carrying Bob's invite.
    let friend_code = PermanentCode::bind(
        &publisher.public_key(),
        &secret,
        CodeSubject::Account(alice.account_id),
    );
    let friend_chunks = hub_crypto::seal_permanent_ticket(
        &friend_code,
        &secret,
        &publisher,
        CodeSubject::Account(alice.account_id),
        &ShortTicket {
            kind: ShortTicketKind::FriendInvite,
            ticket: &bob_ticket,
            label: Some("Alice"),
            expires_at_ms: Some(NOW_MS + hub_crypto::LOOKUP_TICKET_LIFETIME_MS),
            friend_request_work_bits: 0,
        },
        NOW_MS,
        &mut PatternEntropy(0x73),
    )
    .unwrap();
    let registry = MemoryShortCodeRegistry::default();
    publish_chunks(
        &registry,
        |index| friend_code.record_seed(index),
        &friend_chunks,
    )
    .await
    .unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &friend_code.encode(), NOW_MS)
            .await,
        Err(ShortCodeUseError::Unbound),
        "a publisher seed cannot rebind a friend code to another account"
    );

    // Short friend code: the same attack under the expiring form.
    let expires = NOW_MS + hub_crypto::SHORT_CODE_MAX_LIFETIME_MS;
    let short_code = ShortCode::bind(
        &publisher.public_key(),
        &secret,
        expires,
        CodeSubject::Account(alice.account_id),
    )
    .unwrap();
    let short_chunks = seal_short_ticket(
        &today_keys(&short_code),
        &secret,
        &publisher,
        CodeSubject::Account(alice.account_id),
        &ShortTicket {
            kind: ShortTicketKind::FriendInvite,
            ticket: &bob_ticket,
            label: Some("Alice"),
            expires_at_ms: Some(expires),
            friend_request_work_bits: 0,
        },
        &mut PatternEntropy(0x74),
    )
    .unwrap();
    let short_registry = MemoryShortCodeRegistry::default();
    publish_chunks(
        &short_registry,
        |index| today_keys(&short_code).record_seed(index),
        &short_chunks,
    )
    .await
    .unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&short_registry, &short_code.display(), NOW_MS)
            .await,
        Err(ShortCodeUseError::Unbound),
        "a publisher seed cannot rebind a short friend code to another account"
    );

    // Space code: Alice's code for her Space, carrying Bob's join link for
    // another Space.
    let alice_room = RoomId::from_bytes([0xa1; 32]);
    let space_code = PermanentCode::bind(
        &publisher.public_key(),
        &secret,
        CodeSubject::Room(alice_room),
    );
    let attacker_link = join_link_text(0xa2);
    let space_ticket = ticket_binary(ShortTicketKind::SpaceJoin, &attacker_link).unwrap();
    let space_chunks = hub_crypto::seal_permanent_ticket(
        &space_code,
        &secret,
        &publisher,
        CodeSubject::Room(alice_room),
        &ShortTicket {
            kind: ShortTicketKind::SpaceJoin,
            ticket: &space_ticket,
            label: None,
            expires_at_ms: Some(NOW_MS + hub_crypto::LOOKUP_TICKET_LIFETIME_MS),
            friend_request_work_bits: 0,
        },
        NOW_MS,
        &mut PatternEntropy(0x75),
    )
    .unwrap();
    let space_registry = MemoryShortCodeRegistry::default();
    publish_chunks(
        &space_registry,
        |index| space_code.record_seed(index),
        &space_chunks,
    )
    .await
    .unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&space_registry, &space_code.encode(), NOW_MS)
            .await,
        Err(ShortCodeUseError::Unbound),
        "a publisher seed cannot rebind a Space code to another Space"
    );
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
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    // The record days owed after today's, as the republisher writes them (REL-19).
    assert!(alice.app.short_code_state().owed.publish(&registry).await);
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
    assert_eq!(codes.current_friend_code(ends - 1), Ok(Some(code.clone())));
    assert_eq!(codes.current_friend_code(ends), Ok(None));

    let due = ends - crate::FRIEND_CODE_RENEW_BEFORE_MS;
    let report = codes.republish(&registry, due - 1).await.unwrap();
    assert!(!report.renewed_friend_code);
    assert_eq!(codes.current_friend_code(due - 1), Ok(Some(code.clone())));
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

/// A short code resolved on the record day after its last one (its clock crossed midnight past the
/// end) is still `Expired`, not "not found"; two record days on, its records are gone.
#[tokio::test]
async fn a_short_code_past_its_last_record_day_reads_expired_then_not_found() {
    let alice = local_account(ALICE_WORDS, "rel19-expired-alice", 54).await;
    let bob = local_account(BOB_WORDS, "rel19-expired-bob", 74).await;
    let registry = MemoryShortCodeRegistry::default();
    let code = alice
        .app
        .short_codes()
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    assert!(alice.app.short_code_state().owed.publish(&registry).await);
    let ends = NOW_MS + crate::FRIEND_CODE_LIFETIME_MS;
    let last_day = hub_crypto::short_code_record_day(ends);
    let resolve = |at: u64| {
        let (bob, registry, text) = (&bob, &registry, code.display());
        async move { bob.app.short_codes().resolve(registry, &text, at).await }
    };
    // The day after the last record day, the day before still holds it.
    let next_day = (u64::from(last_day) + 1) * DAY_MS;
    assert_eq!(resolve(next_day).await, Err(ShortCodeUseError::Expired));
    assert_eq!(
        resolve(next_day + DAY_MS - 1).await,
        Err(ShortCodeUseError::Expired)
    );
    // Two record days on, no record of either of the two days it looks under.
    assert_eq!(
        resolve(next_day + DAY_MS).await,
        Err(ShortCodeUseError::NotFound)
    );
    // A code no one published is still not found.
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, "AAAAA-AAAAA", ends)
            .await,
        Err(ShortCodeUseError::NotFound)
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
    let invite = alice.published_invite();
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
        .resolve(&registry, &format!(" {text} "), NOW_MS)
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

/// Plan slice FF1: a Space code stands for its join link until it is revoked
/// or expires: another app resolves it to the very link text; revoking it, or
/// the pass after its expiry, retires it, so it reads as no record. A link
/// without an expiry keeps one code.
#[tokio::test]
async fn a_space_code_stands_for_its_link_until_it_expires_or_is_revoked() {
    let alice = local_account(ALICE_WORDS, "ff1-space-alice", 13).await;
    let bob = local_account(BOB_WORDS, "ff1-space-bob", 43).await;
    let registry = MemoryShortCodeRegistry::default();
    let link = join_link_text(0x11);

    let shared = alice
        .app
        .short_codes()
        .create_space_code(&registry, &link, Some(NOW_MS + DAY_MS), None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(shared.room_id, RoomId::from_bytes([0x11; 32]));
    assert_eq!(shared.invite_operation_id, None);
    assert!(shared.join_link_operation_id.is_some());
    assert_eq!(shared.expires_at_ms, Some(NOW_MS + DAY_MS));
    assert_eq!(
        alice
            .app
            .short_codes()
            .space_codes(shared.room_id, NOW_MS)
            .unwrap(),
        vec![shared.clone()]
    );
    let found = alice
        .app
        .short_codes()
        .space_code(&shared.code, NOW_MS)
        .unwrap()
        .expect("the kept code is found by its own value");
    assert_eq!(found, shared);
    assert_eq!(
        found.join_link_operation_id,
        Some(ScopedJoinLink::parse(&link).unwrap().link_operation_id())
    );

    let display = shared.code.encode();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &display, NOW_MS)
            .await,
        Ok(ResolvedShortCode::SpaceJoin { link_text: link })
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

    // A code that expires is forgotten by the pass after and retired.
    let brief = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &join_link_text(0x16),
            Some(NOW_MS + DAY_MS),
            None,
            NOW_MS,
        )
        .await
        .unwrap();
    let report = alice
        .app
        .short_codes()
        .republish(&registry, NOW_MS + DAY_MS)
        .await
        .unwrap();
    assert_eq!(report.expired, 1);
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &brief.code.encode(), NOW_MS + DAY_MS)
            .await,
        Err(ShortCodeUseError::NotFound)
    );

    // A link without an expiry has a code that lives until revoked, and
    // asking again for the same link hands out the same code.
    let kept = alice
        .app
        .short_codes()
        .create_space_code(&registry, &join_link_text(0x15), None, None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(kept.expires_at_ms, None);
    let again = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &join_link_text(0x15),
            None,
            None,
            NOW_MS + 30 * DAY_MS,
        )
        .await
        .unwrap();
    assert_eq!(again.code, kept.code);
    // Its week-long short code ended meanwhile: asking again made a new one.
    assert_ne!(again.short, kept.short);
    assert_eq!(
        alice
            .app
            .short_codes()
            .space_codes(kept.room_id, NOW_MS + 30 * DAY_MS)
            .unwrap(),
        vec![again]
    );
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &kept.code.encode(), NOW_MS + 30 * DAY_MS)
            .await,
        Ok(ResolvedShortCode::SpaceJoin {
            link_text: join_link_text(0x15)
        })
    );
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
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    let lasting = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &join_link_text(0x12),
            Some(NOW_MS + 7 * DAY_MS),
            None,
            NOW_MS,
        )
        .await
        .unwrap();
    let brief = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &join_link_text(0x13),
            Some(NOW_MS + DAY_MS),
            None,
            NOW_MS,
        )
        .await
        .unwrap();

    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    assert_eq!(codes.current_friend_code(NOW_MS), Ok(Some(friend.clone())));
    assert_eq!(
        codes.space_codes(lasting.room_id, NOW_MS).unwrap(),
        vec![lasting.clone()]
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
        vec![lasting.clone()]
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
            .resolve(&registry, &lasting.code.encode(), later)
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
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    let new = codes
        .rotate_friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    assert_ne!(old, new);
    assert_eq!(codes.current_friend_code(NOW_MS), Ok(Some(new.clone())));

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
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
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
        .rotate_friend_code(&registry, &alice.published_invite(), NOW_MS)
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

    request_from_discovery(&bob, &alice, &resolved, 91);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// A retained short code follows fresh root-verified discovery without reopening the code.
#[tokio::test]
async fn the_friend_code_follows_current_discovery_components() {
    let alice = local_account(ALICE_WORDS, "t33-follow-alice", 29).await;
    let bob = local_account(BOB_WORDS, "t33-follow-bob", 59).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let initial = alice.published_invite();
    let code = codes
        .friend_code(&registry, &initial, NOW_MS)
        .await
        .unwrap();
    assert!(!codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    crate::friend_test_support::advance_epoch(
        &alice.app,
        &alice.mnemonic,
        &alice.device,
        alice.authority.operations(),
        2,
    );
    let _ = alice.published_invite();
    let stranger = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x71)).unwrap();
    assert!(codes.follow_current_card(&stranger, NOW_MS).is_err());
    assert!(codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    assert!(!codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    codes.republish(&registry, NOW_MS).await.unwrap();
    let ResolvedShortCode::FriendInvite {
        invite: resolved, ..
    } = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await
        .unwrap()
    else {
        panic!("expected friend discovery");
    };
    let current = alice.published_invite();
    assert_eq!(resolved.discovery_bytes(), current.discovery_bytes());
    assert_ne!(resolved.discovery_bytes(), initial.discovery_bytes());
    assert_eq!(
        resolved
            .discovery()
            .unwrap()
            .mailbox()
            .unwrap()
            .bootstrap
            .decode()
            .unwrap()
            .epoch,
        2
    );
}

/// A large supported live card never enlarges or replaces public friend discovery.
#[tokio::test]
async fn a_large_live_card_keeps_discovery_bounded_and_can_still_be_befriended() {
    let alice = local_account(ALICE_WORDS, "t33-large-alice", 31).await;
    let bob = local_account(BOB_WORDS, "t33-large-bob", 61).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let before = alice.published_invite();
    let code = codes.friend_code(&registry, &before, NOW_MS).await.unwrap();
    let large = rotated_card(&alice, 2, padding_relay_urls(&alice));
    assert!(encode_canonical_body(&large).unwrap().len() > QR_HUB_CARD_PAYLOAD_BYTES);
    let direct = alice.device.encode_direct_friend_card(&large).unwrap();
    let compact: HubCard = hub_core::codec::decode_canonical_body(direct.as_slice()).unwrap();
    assert!(compact.unsigned.inline_manifest_proof.is_none());
    assert_eq!(compact.unsigned.route, large.unsigned.route);
    hub_crypto::verify_hub_card(
        &compact,
        &hub_crypto::TestValidatedManifest(alice.authority.manifest()),
    )
    .unwrap();
    alice.app.install_local_hub_card(&large, 2_000).unwrap();
    assert!(!codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    codes.republish(&registry, NOW_MS).await.unwrap();
    let ResolvedShortCode::FriendInvite {
        invite: resolved, ..
    } = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await
        .unwrap()
    else {
        panic!("expected friend discovery");
    };
    assert_eq!(resolved.discovery_bytes(), before.discovery_bytes());
    assert!(resolved.discovery_bytes().len() <= 2302);
    assert!(
        resolved
            .discovery()
            .unwrap()
            .mailbox()
            .unwrap()
            .authority
            .decode()
            .unwrap()
            .is_latest()
    );
    request_from_discovery(&bob, &alice, &resolved, 92);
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
        "YAPPERS:AAAA",
        "yapcode1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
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
    let secret = [0x11; 16];
    let sealed_under = ShortCode::bind(
        &publisher.public_key(),
        &secret,
        NOW_MS + DAY_MS,
        CodeSubject::None,
    )
    .unwrap();
    let published_under = ShortCode::parse("4XH2K-9MQ7S").unwrap();
    let chunks = seal_short_ticket(
        &today_keys(&sealed_under),
        &secret,
        &publisher,
        CodeSubject::None,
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
        .publish(&today_keys(&published_under).record_seed(0), &chunks[0])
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
            .create_space_code(
                &registry,
                &join_link_text(0x14),
                Some(NOW_MS + DAY_MS),
                None,
                NOW_MS
            )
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
            .create_space_code(
                &registry,
                "yapinvite1:AAAA",
                Some(NOW_MS + DAY_MS),
                None,
                NOW_MS
            )
            .await,
        Err(ShortCodeUseError::TicketMalformed)
    );
    assert_eq!(
        codes
            .create_space_code(&registry, &join_link_text(0x14), Some(NOW_MS), None, NOW_MS)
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
                automated: None,
            },
            NOW_MS - 1_000,
        )
        .unwrap();
}

/// Resolved discovery composes signed R, then the fixture admits its exact requested node.
/// Real service transport is exercised separately; this fixture creates no request receipt.
fn request_from_discovery(
    from: &LocalAccount,
    to: &LocalAccount,
    invite: &FriendInvite,
    marker: u8,
) {
    crate::friend_test_support::know_peer(&from.app, &to.app);
    crate::friend_test_support::know_peer(&to.app, &from.app);
    let discovery = invite.discovery().unwrap();
    assert_eq!(discovery.account_id, to.account_id);
    from.app
        .store()
        .mailbox()
        .cache_request_discovery(
            from.account_id,
            &hub_core::codec::CanonicalBytes::from_value(&discovery).unwrap(),
            |_| Some(hub_store::mailbox::test_support::owner_service().public_key()),
        )
        .unwrap();
    let requested = from
        .app
        .friend_authoring()
        .request(
            &*from.device,
            from.authority.clone(),
            &from
                .app
                .store()
                .hub_cards()
                .local_route_card(from.account_id)
                .unwrap()
                .unwrap(),
            &to.app
                .store()
                .hub_cards()
                .local_route_card(to.account_id)
                .unwrap()
                .unwrap(),
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            NOW_MS,
            &mut PatternEntropy(marker),
        )
        .unwrap();
    let _ = crate::friend_test_support::admit_request(
        &to.app,
        &to.device,
        &requested.request,
        from.authority.operations(),
        NOW_MS + 1,
    );
}

/// A signed live card with current supported relay hints, independent of mailbox configuration.
fn rotated_card(local: &LocalAccount, rotation_epoch: u32, relay_urls: Vec<String>) -> HubCard {
    let relay_urls = RelayUrls::new(
        relay_urls
            .into_iter()
            .map(|url| BoundedString::new(url).unwrap())
            .collect(),
    )
    .unwrap();
    let route = local
        .device
        .sign_device_route(hub_core::manifest::DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: local.account_id,
            device_id: local.device.device_id(),
            device_generation: local.device.generation(),
            route_generation: u64::from(rotation_epoch),
            issued_at_ms: 1000,
            expires_at_ms: 1000 + 600_000,
            hint_mode: if relay_urls.is_empty() {
                hub_core::manifest::DeviceRouteHintMode::ENDPOINT_ONLY
            } else {
                hub_core::manifest::DeviceRouteHintMode::RELAY_ONLY
            },
            direct_addresses: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            relay_urls,
            ext: Default::default(),
        })
        .unwrap();
    local
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch,
            route: Some(route),
            ..local.card.unsigned.clone()
        })
        .unwrap()
}

/// Four relay URLs that take `local`'s card past the 2 KB an invite holds
/// while its inline proof rides along, and leave it well within them without
/// the proof.
fn padding_relay_urls(local: &LocalAccount) -> Vec<String> {
    let routed = rotated_card(local, 2, Vec::new());
    let bare = local
        .device
        .sign_hub_card(HubCardUnsigned {
            inline_manifest_proof: None,
            ..routed.unsigned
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

async fn local_account(words: &str, password_text: &str, marker: u8) -> LocalAccount {
    let fixture = AccountFixture::new(words, marker);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &fixture, words, password_text, marker);
    let account_id = fixture.root.account_id();
    let device = Arc::new(fixture.device);
    let authority = app.current_manifest_authority(account_id).unwrap();
    let mnemonic = AccountMnemonic::import(words).unwrap();
    crate::friend_test_support::install_local(&app, &mnemonic, &device, authority.operations());
    let card = hub_card(account_id, &device, &authority);
    app.install_local_hub_card(&card, 1_000).unwrap();
    LocalAccount {
        mnemonic,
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
    use hub_net::{ADDRESS_RECORD_REPUBLISH_EVERY, short_code_registry::RELAY_IP_WRITE_REFILL};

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
    let limit = 1.0 / RELAY_IP_WRITE_REFILL.as_secs_f64();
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
    let card = hub_card(account_id, device, authority);
    device
        .sign_hub_card(HubCardUnsigned {
            route: Some(route),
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
    let mnemonic = AccountMnemonic::import(words).unwrap();
    crate::friend_test_support::install_local(&app, &mnemonic, &device, authority.operations());
    let card = running_card(account_id, &device, &authority, NOW_MS - 1_000);
    app.install_local_hub_card(&card, NOW_MS).unwrap();
    LocalAccount {
        mnemonic,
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
    let invite = alice.published_invite();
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
        .friend_code(registry.as_ref(), &invite, NOW_MS)
        .await
        .unwrap();
    let shown = up.elapsed();
    assert_eq!(
        alice.app.short_codes().current_friend_code(NOW_MS),
        Ok(Some(code))
    );
    (shown, relay.taken().len())
}

/// Measured on the simulated relay: a fresh account's code (two records of
/// today's record day, one fewer than with its device route; its other record
/// days follow in the background) shows one refill after the network came up
/// when asked for at once, the address record having taken one of the two
/// writes at once, and at once when the republisher readied it for five
/// seconds first; a returning account's code, which the relay still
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

/// A new account's code goes out before its owner has given a name, and again with it: Home
/// shows it at once, not after the records of the codes nobody waits for.
#[tokio::test(start_paused = true)]
async fn a_new_accounts_code_shows_at_once_after_the_name_is_given() {
    use hub_net::short_code_registry::{
        PkarrShortCodeRegistry, awaited,
        test_support::{Health, SimulatedRelay},
    };

    let alice = running_account(ALICE_WORDS, "named-friend-code", 109).await;
    let relay = SimulatedRelay::new(Health::Up);
    let registry = Arc::new(PkarrShortCodeRegistry::over_simulated(&[&relay]));
    let passing = tokio::spawn({
        let app = Arc::clone(&alice.app);
        let device = Arc::clone(&alice.device);
        let registry = Arc::clone(&registry);
        async move {
            super::republish_pass(&app, registry.as_ref(), &device, true, None, NOW_MS).await;
        }
    });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let before = relay.taken().len();
    name_profile(&alice, "Alice");
    let asked = tokio::time::Instant::now();
    awaited(alice.app.short_codes().friend_code(
        registry.as_ref(),
        &alice.published_invite(),
        NOW_MS,
    ))
    .await
    .unwrap();
    assert!(relay.taken().len() > before, "it went out with the name");
    assert!(
        asked.elapsed() < std::time::Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
    passing.await.unwrap();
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
        .permanent_friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    let permanent_records = relay.taken().len();
    let short = codes
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    let short_records = relay.taken().len() - permanent_records;
    assert!(short_records > 0);
    assert!(relay.holds(&today_keys(&short).record_seed(0)).is_some());

    // Asked again, and with a renewed device route: nothing to publish.
    let renewed = running_card(
        alice.account_id,
        &alice.device,
        &alice.authority,
        NOW_MS + 240_000,
    );
    assert_ne!(renewed, alice.card);
    let before_renewal = alice.published_invite();
    alice
        .app
        .install_local_hub_card(&renewed, NOW_MS + 240_000)
        .unwrap();
    let after_renewal = alice.published_invite();
    assert_eq!(
        before_renewal.discovery_bytes(),
        after_renewal.discovery_bytes()
    );
    assert_eq!(
        codes
            .friend_code(&registry, &after_renewal, NOW_MS + 240_000)
            .await,
        Ok(short)
    );
    assert_eq!(
        codes
            .permanent_friend_code(&registry, &alice.published_invite(), NOW_MS)
            .await,
        Ok(permanent)
    );
    assert_eq!(relay.taken().len(), permanent_records + short_records);

    // A changed display name changes what both codes stand for: asking for
    // the short one publishes it alone, and the permanent one follows.
    name_profile(&alice, "Alice");
    codes
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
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

/// review R3-A-01: a code's chunks publish side by side, so a slow relay's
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

/// REL-19: a short friend code resolves as soon as its records of today are written; the
/// other record days its ticket may be looked up on are owed, and written once the owed days
/// are published (the republisher does at once, off the asker's path).
#[tokio::test]
async fn a_short_code_owes_its_other_record_days_until_they_are_written() {
    let alice = local_account(ALICE_WORDS, "rel19-owed", 125).await;
    let bob = local_account(BOB_WORDS, "rel19-owed-bob", 127).await;
    let registry = MemoryShortCodeRegistry::default();
    let code = alice
        .app
        .short_codes()
        .friend_code(&registry, &alice.published_invite(), NOW_MS)
        .await
        .unwrap();
    assert!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.display(), NOW_MS)
            .await
            .is_ok(),
        "today's records resolve at once"
    );
    let today = hub_crypto::short_code_record_day(NOW_MS);
    let days: Vec<u32> =
        hub_crypto::short_code_publish_days(NOW_MS, NOW_MS + super::FRIEND_CODE_LIFETIME_MS)
            .collect();
    assert!(days.len() > 1);
    let held = |day: u32| {
        let seed = code.records(day).unwrap().record_seed(0);
        let registry = &registry;
        async move { registry.resolve(&seed).await.unwrap().is_some() }
    };
    for day in days.iter().copied().filter(|day| *day != today) {
        assert!(!held(day).await, "day {day} is owed, not written yet");
    }
    assert!(alice.app.short_code_state().owed.publish(&registry).await);
    for day in days {
        assert!(held(day).await, "day {day} is written");
    }
    assert!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.display(), NOW_MS + DAY_MS * 3 / 4)
            .await
            .is_ok(),
        "a resolver on the next day, before the ticket expires, finds it"
    );
}

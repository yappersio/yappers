//! Runtime tests for ADR 0055 plan slice S34f: a device that gives accounts
//! a private channel they could not read introduces itself to them at once
//! ([`super::session_runtime::ScopedIntroductions`]), so a new reader holding
//! no session with any reader hears of the channel within seconds rather
//! than at a random dial or a rotation, minutes later.
//!
//! Every account runs its own session runtime over
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock.
//! `TestAccount`, `invite_and_join`, `join_space_with_members`, `space_of`,
//! `spawn_runtime`, `settle_session_graph`, `reads_text` and `test_now_ms`
//! are trimmed copies of `gossip_tests.rs`'s own helpers, per this module
//! tree's convention of copying rather than sharing across sibling test
//! modules. Everything is authored against [`test_now_ms`], since a
//! runtime's inbound admission stamps real wall time on every dial, and
//! floored at the history it depends on ([`after_history`]).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId},
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, IrohEndpointAddr, MemoryNetwork, ScopedDialer, ScopedLink, ScopedLinkError,
    ScopedLinkFuture, ScopedListener,
};
use hub_store::LocalIdentity;
use tokio::sync::Notify;

use crate::{HubApp, InitialVaultProtector};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, ScopedRoomSessionRuntime, authoring,
    governance, session_runtime::ScopedSessionFanout,
};

/// Bound on an introduction's effect, in virtual time: well inside both the
/// anti-entropy interval and the first session rotation, so neither can be
/// what delivered it.
const INTRODUCTION_BOUND: Duration = Duration::from_secs(10);

/// Bound on the session graph settling, in virtual time.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// Prevents paused time from auto-advancing while a store flush runs on the blocking pool.
/// Time progresses only in fixed steps, with at least that much real scheduling time between
/// steps. Protocol deadlines retain their bounds; machine load cannot consume them instantly.
struct TestClock(tokio::task::JoinHandle<()>);

impl TestClock {
    fn start() -> Self {
        Self(tokio::spawn(async {
            let step = Duration::from_millis(10);
            let mut last_step = std::time::Instant::now();
            loop {
                // Stay runnable to suppress auto-advance, but let both async tasks and the
                // blocking pool run without a busy loop monopolizing the test's CPU.
                std::thread::sleep(Duration::from_millis(1));
                tokio::task::yield_now().await;
                if last_step.elapsed() >= step {
                    tokio::time::advance(step).await;
                    last_step = std::time::Instant::now();
                }
            }
        }))
    }
}

impl Drop for TestClock {
    fn drop(&mut self) {
        self.0.abort();
    }
}
/// One locally created account plus its data directory, closed over its own
/// `HubApp`; see `session_runtime_tests.rs`'s own `TestAccount`.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        Self {
            _dir: dir,
            app,
            identity,
            device,
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// Invites `member` into `owner`'s Space and admits its acceptance into
/// `owner`'s store, `member` importing the Space's history first. Returns
/// the acceptance's operation id.
fn invite_and_join(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    base_ms: u64,
) -> RoomOperationId {
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member.account_id(), base_ms + 10)
        .expect("invite member");
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read owner's space scope operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, base_ms + 20)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, base_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
    accept_op.unsigned.operation_id
}

/// One Space and one channel `owner` creates and opens its own writer lane
/// in, every account of `members` invited, admitted and granted the channel
/// in `owner`'s store alone, before any runtime runs. Every pair holds the
/// other's authority first.
fn join_space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() == b.account_id() {
                continue;
            }
            a.app.scoped_rooms().register_account_authority(
                b.app
                    .scoped_rooms()
                    .local_account_authority(room_id)
                    .expect("peer local authority"),
            );
        }
    }
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .expect("open owner's writer lane");

    let mut step_ms = base_ms + 100;
    for member in members {
        let accept_operation_id = invite_and_join(owner, member, room_id, step_ms);
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: accept_operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 40,
            )
            .expect("grant member channel access");
        step_ms += 100;
    }
    (room_id, channel_id)
}

/// An owner and `members` members of one Space and one channel, all created
/// under `label` and joined through [`join_space_with_members`] at the wall
/// clock's now.
async fn space_of(label: &str, members: usize) -> (TestAccount, Vec<TestAccount>, RoomId) {
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let mut accounts = Vec::with_capacity(members);
    for index in 0..members {
        accounts.push(TestAccount::create(&format!("{label}-member-{index}")).await);
    }
    let member_refs: Vec<&TestAccount> = accounts.iter().collect();
    let (room_id, _general) = join_space_with_members(&owner, &member_refs, test_now_ms());
    (owner, accounts, room_id)
}

/// `account`'s own session runtime over `network`, under owner decision
/// 24's default fan-out.
fn spawn_runtime(network: &MemoryNetwork, account: &TestAccount) -> ScopedRoomSessionRuntime {
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    )
}

/// Polls every runtime's live peers for `room_id` until every account of
/// `accounts` is reachable from `accounts[0]`, the owner, over the live
/// session graph they describe, bounded by [`WAIT_FOR_HARD_BOUND`] of
/// virtual time. `runtimes` is index-aligned with `accounts`.
async fn settle_session_graph(
    runtimes: &[ScopedRoomSessionRuntime],
    accounts: &[AccountId],
    room_id: RoomId,
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let mut adjacency: BTreeMap<AccountId, BTreeSet<AccountId>> = BTreeMap::new();
        for (runtime, &account) in runtimes.iter().zip(accounts) {
            for peer in runtime.connected_peers(room_id).await {
                adjacency.entry(account).or_default().insert(peer);
                adjacency.entry(peer).or_default().insert(account);
            }
        }
        let mut reached = BTreeSet::from([accounts[0]]);
        let mut frontier = vec![accounts[0]];
        while let Some(current) = frontier.pop() {
            for &peer in adjacency.get(&current).into_iter().flatten() {
                if reached.insert(peer) {
                    frontier.push(peer);
                }
            }
        }
        if accounts.iter().all(|account| reached.contains(account)) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the live session graph reached only {} of {} accounts within \
             {WAIT_FOR_HARD_BOUND:?}",
            reached.len(),
            accounts.len()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits until `runtime` holds a live session in `room_id` with every one
/// of `peers`, bounded by [`WAIT_FOR_HARD_BOUND`] of virtual time.
async fn wait_for_peers(runtime: &ScopedRoomSessionRuntime, room_id: RoomId, peers: &[AccountId]) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let connected = runtime.connected_peers(room_id).await;
        if peers.iter().all(|peer| connected.contains(peer)) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the runtime never held sessions with every peer within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// A wall-clock `now_ms` no earlier than anything `account` holds in
/// `room_id`'s Space scope and, when named, `channel_id`'s scope, so an
/// operation chained after them is never authored before them.
fn after_history(account: &TestAccount, room_id: RoomId, channel_id: Option<RoomChannelId>) -> u64 {
    let mut scopes = vec![authoring::space_scope(room_id)];
    scopes.extend(channel_id.map(|channel_id| authoring::channel_scope(room_id, channel_id)));
    let latest = scopes
        .into_iter()
        .flat_map(|scope| {
            authoring::fetch_scope_operations(account.app.store(), scope)
                .expect("read the scope's history")
        })
        .map(|operation| operation.unsigned.id_body.created_at_ms)
        .max()
        .unwrap_or(0);
    test_now_ms().max(latest + 1)
}

/// A grant to `subject_account_id`'s current membership incarnation, by
/// `account`'s own folded Space state.
fn member_grantee(
    account: &TestAccount,
    room_id: RoomId,
    subject_account_id: AccountId,
) -> RoomChannelAccessGrantee {
    let state = governance::state(&account.app, room_id).expect("read the Space's governance");
    RoomChannelAccessGrantee::Member {
        account_id: subject_account_id,
        membership_operation_id: state
            .membership(subject_account_id)
            .expect("the subject is a current member"),
    }
}

/// Whether `account` reads `text` in `channel_id`.
fn reads_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> bool {
    let request = ScopedMessagePageRequest {
        before: None,
        limit: 50,
    };
    let rooms = account.app.scoped_rooms();
    let Ok(page) = rooms.messages(&account.device, room_id, channel_id, request) else {
        return false;
    };
    page.messages.iter().any(|message| {
        matches!(
            &message.content,
            ScopedMessageContent::Available { text: Some(value), .. } if value == text
        )
    })
}

/// How [`outsider_reads_once_the_channel_opens`] gives the outsider the
/// private channel.
#[derive(Clone, Copy)]
enum Opening {
    /// A channel access grant naming the outsider.
    Grant,
    /// Assigning the outsider a role the channel grants.
    RoleAssignment,
}

/// In a Space of twelve members, each on its own session runtime under
/// owner decision 24's default fan-out, a private channel of three readers
/// -- the owner and two members -- holds a message. Twelve keeps every
/// device's sessions (at most eleven) below the room's cap of fifteen, so
/// the cap can never drop the owner's introduction dial. An outsider the
/// network keeps from every reader holds no session with any of them once
/// the session graph settles; the network then lets it reach the owner, and
/// the owner gives it the channel by `opening`. The outsider reads the
/// message within [`INTRODUCTION_BOUND`]: the owner's runtime introduced
/// itself.
async fn outsider_reads_once_the_channel_opens(label: &str, opening: Opening) {
    const MEMBERS: usize = 11;
    const READERS: [usize; 2] = [5, 9];
    const OUTSIDER: usize = 3;
    let (owner, members, room_id) = space_of(label, MEMBERS).await;
    let rooms = owner.app.scoped_rooms();
    let at = after_history(&owner, room_id, None);
    let mut access: Vec<(RoomChannelAccessGrantee, RoomChannelAccessMode)> = READERS
        .iter()
        .map(|index| {
            let grantee = member_grantee(&owner, room_id, members[*index].account_id());
            (grantee, RoomChannelAccessMode::READ_WRITE)
        })
        .collect();
    let role_id = match opening {
        Opening::Grant => None,
        Opening::RoleAssignment => {
            let role_id = rooms
                .define_role(
                    &owner.device,
                    room_id,
                    "insiders",
                    RoomPermissions::VIEW_CHANNEL,
                    Default::default(),
                    at,
                )
                .expect("define the role");
            let grantee = RoomChannelAccessGrantee::Role { role_id };
            access.push((grantee, RoomChannelAccessMode::READ_WRITE));
            Some(role_id)
        }
    };
    let secret = rooms
        .create_channel_with_access(&owner.device, room_id, "secret", &access, at + 1)
        .expect("create the private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, at + 2)
        .expect("open the owner's lane in the private channel");
    let text = "sent before the outsider could read";
    rooms
        .send_text(&owner.device, room_id, secret, text, at + 3)
        .expect("the owner sends to the channel's readers");

    let outsider = &members[OUTSIDER];
    let readers: Vec<&TestAccount> = std::iter::once(&owner)
        .chain(READERS.iter().map(|index| &members[*index]))
        .collect();
    let network = MemoryNetwork::new();
    for reader in &readers {
        network.partition(outsider.endpoint_id(), reader.endpoint_id());
    }
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| spawn_runtime(&network, account))
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(&members)
        .map(TestAccount::account_id)
        .collect();
    settle_session_graph(&runtimes, &accounts, room_id).await;
    let outsider_peers = runtimes[OUTSIDER + 1].connected_peers(room_id).await;
    assert!(
        readers
            .iter()
            .all(|reader| !outsider_peers.contains(&reader.account_id())),
        "the outsider holds a session with a reader of the channel"
    );
    assert!(!reads_text(outsider, room_id, secret, text));

    network.heal(outsider.endpoint_id(), owner.endpoint_id());
    let outsider_id = outsider.account_id();
    match role_id {
        None => {
            let grantee = member_grantee(&owner, room_id, outsider_id);
            let now_ms = after_history(&owner, room_id, Some(secret));
            rooms
                .grant_channel_access(
                    &owner.device,
                    room_id,
                    secret,
                    grantee,
                    RoomChannelAccessMode::READ_WRITE,
                    now_ms,
                )
                .expect("the owner grants the outsider the channel");
        }
        Some(role_id) => {
            let now_ms = after_history(&owner, room_id, None);
            rooms
                .assign_role(&owner.device, room_id, role_id, outsider_id, now_ms)
                .expect("the owner assigns the outsider the channel's role");
        }
    }
    let deadline = tokio::time::Instant::now() + INTRODUCTION_BOUND;
    while !reads_text(outsider, room_id, secret, text) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the outsider never read the private channel within {INTRODUCTION_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// ADR 0055 plan slice S34f: a member granted a private channel while it
/// holds no session with any of its readers reads the channel's existing
/// messages within seconds; see [`outsider_reads_once_the_channel_opens`].
#[tokio::test(start_paused = true)]
async fn granted_member_without_a_reader_session_reads_the_private_channel() {
    let _clock = TestClock::start();
    outsider_reads_once_the_channel_opens("s34f-grant", Opening::Grant).await;
}

/// ADR 0055 plan slice S34f: the same for a role assignment whose role the
/// private channel grants.
#[tokio::test(start_paused = true)]
async fn assigned_member_without_a_reader_session_reads_the_private_channel() {
    let _clock = TestClock::start();
    outsider_reads_once_the_channel_opens("s34f-role", Opening::RoleAssignment).await;
}

/// ADR 0055 plan slice S34f: no introduction for a grant to everyone, which
/// opens the channel, nor for a member the granting device already holds a
/// session with; a grant of a private channel to a member that runs no
/// runtime is one, which shows they would be seen. The runtime's own record
/// of its introductions is counted, never its dials: rotation, cover and
/// retries dial too, and under load a paused clock jumps far enough ahead
/// while the store works for them to run inside any window.
#[tokio::test(start_paused = true)]
async fn no_introduction_for_a_grant_to_everyone_or_a_member_in_session() {
    let _clock = TestClock::start();
    let owner = TestAccount::create("s34f-quiet-owner").await;
    let first = TestAccount::create("s34f-quiet-first").await;
    let second = TestAccount::create("s34f-quiet-second").await;
    let offline = TestAccount::create("s34f-quiet-offline").await;
    let (room_id, _general) =
        join_space_with_members(&owner, &[&first, &second, &offline], test_now_ms());
    let rooms = owner.app.scoped_rooms();
    let at = after_history(&owner, room_id, None);
    let opened = rooms
        .create_channel_with_access(&owner.device, room_id, "opened", &[], at)
        .expect("create the channel to open");
    let for_first = rooms
        .create_channel_with_access(&owner.device, room_id, "for-first", &[], at + 10)
        .expect("create the first member's channel");
    let first_grantee = member_grantee(&owner, room_id, first.account_id());
    let second_grantee = member_grantee(&owner, room_id, second.account_id());
    let both = [
        (first_grantee, RoomChannelAccessMode::READ_WRITE),
        (second_grantee, RoomChannelAccessMode::READ_WRITE),
    ];
    let for_offline = rooms
        .create_channel_with_access(&owner.device, room_id, "for-offline", &both, at + 20)
        .expect("create the offline member's channel");

    let network = MemoryNetwork::new();
    let owner_dialer = network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>;
    // A private-channel cover or double-dial resolution can make the owner's side
    // outbound. Keep room for both live members instead of pruning those sessions
    // with a zero target; only introduction records, not natural dials, are asserted.
    let quiet = ScopedSessionFanout {
        outbound_target_per_room: 2,
        inbound_limit_per_room: 15,
    };
    let owner_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        owner_dialer,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        quiet,
    );
    let member_runtimes = [
        spawn_runtime(&network, &first),
        spawn_runtime(&network, &second),
    ];
    let in_session = [first.account_id(), second.account_id()];
    wait_for_peers(&owner_runtime, room_id, &in_session).await;
    // Whatever the owner dialed while its first sessions came up is done.
    tokio::time::sleep(Duration::from_secs(5)).await;
    wait_for_peers(&owner_runtime, room_id, &in_session).await;
    // Only introductions count: under load a paused clock jumps ahead while
    // the store works, and rotation, cover and retry dials then come and go
    // whatever the grants do.
    let introductions = owner.app.scoped_room_runtime.introductions();
    let introduced =
        |account: &TestAccount| introductions.introductions_to(room_id, account.account_id());
    let introductions_to_offline = introduced(&offline);
    let introductions_to_first = introduced(&first);

    let now_ms = after_history(&owner, room_id, Some(opened));
    rooms
        .grant_channel_access(
            &owner.device,
            room_id,
            opened,
            RoomChannelAccessGrantee::Everyone,
            RoomChannelAccessMode::READ_WRITE,
            now_ms,
        )
        .expect("the owner opens the channel to everyone");
    tokio::time::sleep(INTRODUCTION_BOUND).await;
    assert_eq!(
        introduced(&offline),
        introductions_to_offline,
        "a grant to everyone introduced the owner to a member"
    );

    wait_for_peers(&owner_runtime, room_id, &in_session).await;
    let grantee = member_grantee(&owner, room_id, first.account_id());
    let now_ms = after_history(&owner, room_id, Some(for_first));
    rooms
        .grant_channel_access(
            &owner.device,
            room_id,
            for_first,
            grantee,
            RoomChannelAccessMode::READ_WRITE,
            now_ms,
        )
        .expect("the owner grants the first member its channel");
    tokio::time::sleep(INTRODUCTION_BOUND).await;
    assert_eq!(
        introduced(&first),
        introductions_to_first,
        "the owner introduced itself to a member it already held a session with"
    );

    let grantee = member_grantee(&owner, room_id, offline.account_id());
    let now_ms = after_history(&owner, room_id, Some(for_offline));
    rooms
        .grant_channel_access(
            &owner.device,
            room_id,
            for_offline,
            grantee,
            RoomChannelAccessMode::READ_WRITE,
            now_ms,
        )
        .expect("the owner grants the offline member its channel");
    let deadline = tokio::time::Instant::now() + INTRODUCTION_BOUND;
    while introduced(&offline) == introductions_to_offline {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the owner never introduced itself to the member it granted a private channel"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let _ = owner_runtime.shutdown().await;
    for runtime in member_runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// Reaches only `held`: its first dial waits for `release`, then fails; later dials go
/// through `inner`. Other members must dial this device, so its existing reader cover is
/// inbound and cannot be replaced by a pinned introduction during outbound pruning.
struct HoldFirstDial {
    inner: Arc<dyn ScopedDialer>,
    held: IrohEndpointId,
    attempts: Arc<std::sync::atomic::AtomicUsize>,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl ScopedDialer for HoldFirstDial {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        let to_held = remote.id.as_bytes() == self.held.as_bytes();
        if !to_held {
            return Box::pin(async { Err(ScopedLinkError::Partitioned) });
        }
        let hold = to_held
            && self
                .attempts
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
                == 0;
        if !hold {
            return self.inner.dial(remote, alpn);
        }
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            Err(ScopedLinkError::Partitioned)
        })
    }
}

/// A dialer whose every dial fails: its device is reached only by others' dials.
struct DialsNobody;

impl ScopedDialer for DialsNobody {
    fn dial<'a>(
        &'a self,
        _remote: IrohEndpointAddr,
        _alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async { Err(ScopedLinkError::Partitioned) })
    }
}

/// ADR 0055 plan slice S34f: an introduction that finds a dial to the same member in flight
/// is not lost when that dial fails: the runtime dials the member again for it. Two private
/// channels have two readers each in session with the owner, so its cover asks for no dial to
/// a new reader, and the owner dials nobody else on its own (no outbound target). The granted
/// member dials nobody and the other readers cannot reach it, so only an introduction brings
/// it the channel: the first grant's dial is held, the second grant's introduction finds it in
/// flight, then the held dial fails.
#[tokio::test(start_paused = true)]
async fn an_introduction_meeting_a_dial_that_then_fails_still_reaches_the_member() {
    let _clock = TestClock::start();
    let (owner, members, room_id) = space_of("s34f-in-flight", 3).await;
    let readers = [&members[0], &members[1]];
    let granted = &members[2];
    let rooms = owner.app.scoped_rooms();
    let at = after_history(&owner, room_id, None);
    let access: Vec<(RoomChannelAccessGrantee, RoomChannelAccessMode)> = readers
        .iter()
        .map(|reader| {
            let grantee = member_grantee(&owner, room_id, reader.account_id());
            (grantee, RoomChannelAccessMode::READ_WRITE)
        })
        .collect();
    let first = rooms
        .create_channel_with_access(&owner.device, room_id, "first", &access, at)
        .expect("create the first private channel");
    let second = rooms
        .create_channel_with_access(&owner.device, room_id, "second", &access, at + 1)
        .expect("create the second private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, second, at + 2)
        .expect("open the owner's lane in the second channel");
    let text = "only the second channel's readers read this";
    rooms
        .send_text(&owner.device, room_id, second, text, at + 3)
        .expect("the owner sends to the second channel");

    let network = MemoryNetwork::new();
    for reader in readers {
        network.partition(granted.endpoint_id(), reader.endpoint_id());
    }
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dialer = HoldFirstDial {
        inner: network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        held: granted.endpoint_id(),
        attempts: Arc::clone(&attempts),
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    };
    let mut runtimes = vec![ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        Arc::new(dialer) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        ScopedSessionFanout {
            outbound_target_per_room: 0,
            inbound_limit_per_room: 15,
        },
    )];
    runtimes.extend(readers.iter().map(|reader| spawn_runtime(&network, reader)));
    runtimes.push(ScopedRoomSessionRuntime::spawn(
        Arc::clone(&granted.app),
        granted.identity,
        Arc::clone(&granted.device),
        Arc::new(DialsNobody) as Arc<dyn ScopedDialer>,
        network.listen(granted.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    ));
    let reader_ids: Vec<AccountId> = readers.iter().map(|reader| reader.account_id()).collect();
    wait_for_peers(&runtimes[0], room_id, &reader_ids).await;
    assert_eq!(
        runtimes[0].outbound_session_count(room_id).await,
        0,
        "both existing private readers must form inbound cover"
    );
    let introductions = owner.app.scoped_room_runtime.introductions();
    let granted_id = granted.account_id();
    let grant = |channel_id: RoomChannelId| {
        let grantee = member_grantee(&owner, room_id, granted_id);
        let now_ms = after_history(&owner, room_id, Some(channel_id));
        rooms
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                grantee,
                RoomChannelAccessMode::READ_WRITE,
                now_ms,
            )
            .expect("the owner grants the member a private channel");
    };

    grant(first);
    tokio::time::timeout(INTRODUCTION_BOUND, entered.notified())
        .await
        .expect("the first introduction starts the held dial");
    assert_eq!(introductions.introductions_to(room_id, granted_id), 1);
    grant(second);
    let deadline = tokio::time::Instant::now() + INTRODUCTION_BOUND;
    while introductions.introductions_to(room_id, granted_id) < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the owner never took the second introduction"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !runtimes[0]
            .connected_peers(room_id)
            .await
            .contains(&granted_id)
    );
    // The dial the second introduction found in flight fails.
    assert_eq!(attempts.load(std::sync::atomic::Ordering::Acquire), 1);
    release.notify_one();

    let deadline = tokio::time::Instant::now() + INTRODUCTION_BOUND;
    while !reads_text(granted, room_id, second, text) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the member never read the channel whose introduction met the failed dial"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(attempts.load(std::sync::atomic::Ordering::Acquire) >= 2);
    assert!(
        runtimes[0]
            .connected_peers(room_id)
            .await
            .contains(&granted_id)
    );
    let covered = runtimes[0].connected_peers(room_id).await;
    assert!(
        reader_ids.iter().all(|reader| covered.contains(reader)),
        "the pinned introduction must leave both inbound readers connected"
    );
    // Its introduction grants a bounded initial exchange, not a permanent exception to the
    // zero outbound target. Existing readers already satisfy both private-channel covers.
    let deadline = tokio::time::Instant::now() + INTRODUCTION_BOUND;
    while runtimes[0]
        .connected_peers(room_id)
        .await
        .contains(&granted_id)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the introduction kept its session past the service grace"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let covered = runtimes[0].connected_peers(room_id).await;
    assert!(
        reader_ids.iter().all(|reader| covered.contains(reader)),
        "both inbound readers must still cover the channels after the introduction expires"
    );
    assert_eq!(runtimes[0].outbound_session_count(room_id).await, 0);
    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

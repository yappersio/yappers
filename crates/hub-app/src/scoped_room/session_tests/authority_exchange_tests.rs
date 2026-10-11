//! Audit NET-01 (2026-10-11): the handshake's account-authority exchange
//! must progress under any stream flow-control window. Before the fix both
//! roles wrote their whole closure before reading the peer's, so two
//! closures larger than the window stalled both writers until the page
//! deadline. Every test here bounds each stream direction
//! ([`MemoryNetwork::with_stream_window`], or a real QUIC stream receive
//! window over `LocalOnly` Iroh) well below each closure, and grows the
//! accounts' own root governance with [`grow_governance`] until it is.

use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicUsize, Ordering},
};

use hub_core::governance::RootGovernanceEnvelope;
use hub_net::{IrohEndpoint, IrohScopedDialer, IrohScopedListener, scoped_link::MemoryStreamWrite};
use iroh::endpoint::{PortmapperConfig, QuicTransportConfig, VarInt, presets};
use tokio::sync::Notify;

use super::*;

/// Per-direction window every in-memory stream here enforces: far below
/// each grown closure, comfortably above nothing in particular -- the
/// exchange must progress at any window.
const SMALL_WINDOW_BYTES: usize = 1_024;
/// Authorize-then-revoke pairs [`grow_governance`] appends to a "large"
/// account: 24 root operations, several times [`SMALL_WINDOW_BYTES`].
const LARGE_PAIRS: usize = 12;
/// Virtual time a progressing handshake may take: every frame here moves
/// at once, so anything near a read, write or page deadline is a stall the
/// paused clock skipped over.
const PROGRESS_BOUND: Duration = Duration::from_secs(1);

/// Appends `pairs` root-signed authorize-then-revoke pairs of fresh devices
/// to `account`'s own stored governance -- what pairing a device and later
/// removing it leaves behind -- so its authority closure grows by
/// `2 * pairs` envelopes while its active devices stay as they were.
pub(super) fn grow_governance(account: &TestAccount, pairs: usize) {
    let account_id = account.account_id();
    let store = account.app.store();
    let root = unlock_root(account);
    for index in 0..pairs {
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
        for revoke in [false, true] {
            let current = load_current_governance(store, account_id).expect("load governance");
            let reduction = current.complete().reduction();
            let height = reduction
                .accepted
                .iter()
                .map(|node| node.logical_height)
                .max()
                .expect("accepted governance")
                + 1;
            let parents =
                GovernanceRefs::new(current.frontier().to_vec()).expect("governance parents");
            let operation = if revoke {
                root.root().revoke_device(
                    device.device_id(),
                    device.generation(),
                    0,
                    None,
                    parents,
                    height,
                )
            } else {
                let marker = u8::try_from(index % 200).expect("small marker") + 40;
                root.root().authorize_device_payload(
                    DeviceAuthorizedPayload {
                        version: WireVersion::new(),
                        device_id: device.device_id(),
                        device_generation: device.generation(),
                        signing_public_key: device.signing_key().public_key(),
                        encryption_public_key: device.encryption_key().public_key(),
                        iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                        mailbox_inbox_id: reduction.mailbox_inbox_id.expect("account mailbox"),
                    },
                    parents,
                    height,
                )
            }
            .expect("sign governance");
            let mut operations = current.operations().to_vec();
            operations.push(operation.clone());
            let updated =
                validate_complete_governance(account_id, &operations).expect("governance");
            let manifest = updated
                .authority_snapshot()
                .expect("authority snapshot")
                .manifest()
                .clone();
            let mut catalog = ManifestCatalog::new();
            catalog
                .validate_and_insert(&manifest, &operations)
                .expect("validate manifest");
            let validated = catalog
                .validated_manifest(manifest.manifest_id)
                .expect("validated manifest");
            store
                .append_governance_with_manifest(&operation, current.frontier(), &validated)
                .expect("append governance");
        }
    }
    root.lock();
    account
        .app
        .rebuild_account(account_id, &[], &ExternalContactEvidenceCatalog::empty())
        .expect("rebuild account");
    account
        .app
        .rebuild_account_view(account_id)
        .expect("rebuild account view");
}

/// The canonical bytes of `account`'s whole authority closure for `room_id`.
fn closure_bytes(account: &TestAccount, room_id: RoomId) -> usize {
    let authority = account
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("local authority");
    authority
        .governance_envelopes()
        .iter()
        .map(|envelope: &RootGovernanceEnvelope| {
            encode_canonical_body(envelope)
                .expect("encode envelope")
                .len()
        })
        .sum()
}

/// One Space of `owner`'s that `member` joined, set up exactly as
/// [`member_handshake_exchanges_and_persists_authorities`] sets it up.
pub(super) fn joined_space(owner: &TestAccount, member: &TestAccount) -> RoomId {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "NET-01 Space", 1_000)
        .expect("create space")
        .room_id;
    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("member local authority"),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member.account_id(), 1_010)
        .expect("invite member");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert_eq!(report.admitted, vec![accept_op.unsigned.operation_id]);
    room_id
}

/// Runs one full handshake, `initiator` dialing `responder` over `network`,
/// and checks it settled before any deadline could have fired.
async fn handshake_progresses(
    network: &MemoryNetwork,
    initiator: &TestAccount,
    responder: &TestAccount,
    room_id: RoomId,
    _seeds: (u8, u8),
) {
    let (dialer_link, acceptor_link) =
        dial_between(network, initiator.endpoint_id(), responder.endpoint_id()).await;
    let started = tokio::time::Instant::now();
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &initiator.app,
            dialer_link,
            room_id,
            initiator.device(),
            2_000
        ),
        scoped_session_accept(&responder.app, acceptor_link, responder.device(), 2_000),
    );
    let elapsed = started.elapsed();
    let initiated = initiated.expect("the initiator completes the authority exchange");
    let accepted = accepted.expect("the responder completes the authority exchange");
    assert_eq!(initiated.peer_account_id, responder.account_id());
    assert_eq!(accepted.peer_account_id, initiator.account_id());
    assert!(
        elapsed < PROGRESS_BOUND,
        "the exchange waited {elapsed:?}: it stalled until a deadline"
    );
}

/// NET-01: both closures several times the window, both roles -- each
/// account initiates once and responds once.
#[tokio::test(start_paused = true)]
async fn authority_exchange_progresses_when_both_closures_exceed_the_stream_window() {
    let owner = TestAccount::create("net01-both-owner");
    let member = TestAccount::create("net01-both-member");
    grow_governance(&owner, LARGE_PAIRS);
    grow_governance(&member, LARGE_PAIRS);
    let room_id = joined_space(&owner, &member);
    for account in [&owner, &member] {
        let bytes = closure_bytes(account, room_id);
        assert!(
            bytes > 4 * SMALL_WINDOW_BYTES,
            "a {bytes}-byte closure must dwarf the {SMALL_WINDOW_BYTES}-byte window"
        );
    }

    let network = MemoryNetwork::with_stream_window(SMALL_WINDOW_BYTES);
    handshake_progresses(&network, &member, &owner, room_id, (110, 111)).await;
    handshake_progresses(&network, &owner, &member, room_id, (112, 113)).await;
}

/// NET-01: one large and one small closure, in both orders. One large side
/// alone never stalled; this keeps it that way.
#[tokio::test(start_paused = true)]
async fn authority_exchange_progresses_with_asymmetric_closures_under_a_small_window() {
    let owner = TestAccount::create("net01-asym-owner");
    let member = TestAccount::create("net01-asym-member");
    grow_governance(&owner, LARGE_PAIRS);
    let room_id = joined_space(&owner, &member);
    assert!(closure_bytes(&owner, room_id) > 4 * SMALL_WINDOW_BYTES);

    let network = MemoryNetwork::with_stream_window(SMALL_WINDOW_BYTES);
    // Small initiator, large responder.
    handshake_progresses(&network, &member, &owner, room_id, (114, 115)).await;
    // Large initiator, small responder.
    handshake_progresses(&network, &owner, &member, room_id, (116, 117)).await;
}

/// A bounded network whose tap wakes `reached` once the endpoint `writer`
/// has written more than `threshold` bytes in all: past its Hello and
/// Proof, into its authority pages.
fn tapped_network(
    writer: hub_core::ids::IrohEndpointId,
    threshold: usize,
    reached: Arc<Notify>,
) -> MemoryNetwork {
    let written = Arc::new(AtomicUsize::new(0));
    MemoryNetwork::with_stream_window(SMALL_WINDOW_BYTES).with_write_tap(Arc::new(
        move |write: MemoryStreamWrite<'_>| {
            if write.writer != writer {
                return;
            }
            let before = written.fetch_add(write.bytes.len(), Ordering::SeqCst);
            if before <= threshold && before + write.bytes.len() > threshold {
                reached.notify_one();
            }
        },
    ))
}

/// NET-01: the responder cancelled while the initiator's pages are on the
/// wire closes the transport, and the initiator fails at once rather than
/// waiting out a deadline.
#[tokio::test(start_paused = true)]
async fn cancelling_the_responder_mid_authority_exchange_fails_the_initiator_at_once() {
    let owner = TestAccount::create("net01-cancel-r-owner");
    let member = TestAccount::create("net01-cancel-r-member");
    grow_governance(&owner, LARGE_PAIRS);
    grow_governance(&member, LARGE_PAIRS);
    let room_id = joined_space(&owner, &member);
    let reached = Arc::new(Notify::new());
    let (_, dialer_id) = endpoint_id_from_seed(120);
    let network = tapped_network(dialer_id, 2 * SMALL_WINDOW_BYTES, Arc::clone(&reached));
    let (dialer_link, acceptor_link) = dial_pair(&network, 120, 121).await;

    let initiate =
        scoped_session_initiate(&member.app, dialer_link, room_id, member.device(), 2_000);
    tokio::pin!(initiate);
    {
        let accept = scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000);
        tokio::pin!(accept);
        tokio::select! {
            () = reached.notified() => {}
            result = &mut accept => panic!("the responder settled first: {:?}", result.map(|_| ())),
            result = &mut initiate => panic!("the initiator settled first: {:?}", result.map(|_| ())),
        }
        // `accept` drops here: the responder is cancelled mid-exchange.
    }
    let cancelled = tokio::time::Instant::now();
    let result = tokio::time::timeout(TEST_TIMEOUT, &mut initiate)
        .await
        .expect("the initiator settles");
    assert!(
        result.is_err(),
        "the initiator must fail once its peer is gone"
    );
    assert!(
        cancelled.elapsed() < PROGRESS_BOUND,
        "the initiator waited {:?} for a deadline instead of seeing the close",
        cancelled.elapsed()
    );
}

/// NET-01: the initiator cancelled while its pages are on the wire fails
/// the responder at once, which closes its transport.
#[tokio::test(start_paused = true)]
async fn cancelling_the_initiator_mid_authority_exchange_fails_the_responder_at_once() {
    let owner = TestAccount::create("net01-cancel-i-owner");
    let member = TestAccount::create("net01-cancel-i-member");
    grow_governance(&owner, LARGE_PAIRS);
    grow_governance(&member, LARGE_PAIRS);
    let room_id = joined_space(&owner, &member);
    let reached = Arc::new(Notify::new());
    let (_, dialer_id) = endpoint_id_from_seed(122);
    let network = tapped_network(dialer_id, 2 * SMALL_WINDOW_BYTES, Arc::clone(&reached));
    let (dialer_link, acceptor_link) = dial_pair(&network, 122, 123).await;

    let accept = scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000);
    tokio::pin!(accept);
    {
        let initiate = scoped_session_initiate(
            &member.app,
            Arc::clone(&dialer_link),
            room_id,
            member.device(),
            2_000,
        );
        tokio::pin!(initiate);
        tokio::select! {
            () = reached.notified() => {}
            result = &mut accept => panic!("the responder settled first: {:?}", result.map(|_| ())),
            result = &mut initiate => panic!("the initiator settled first: {:?}", result.map(|_| ())),
        }
        // `initiate` drops here, its streams with it: the initiator is
        // cancelled mid-exchange.
    }
    let cancelled = tokio::time::Instant::now();
    let result = tokio::time::timeout(TEST_TIMEOUT, &mut accept)
        .await
        .expect("the responder settles");
    assert!(
        result.is_err(),
        "the responder must fail once its peer is gone"
    );
    assert!(
        cancelled.elapsed() < PROGRESS_BOUND,
        "the responder waited {:?} for a deadline instead of seeing the close",
        cancelled.elapsed()
    );
    tokio::time::timeout(TEST_TIMEOUT, dialer_link.closed())
        .await
        .expect("the refused responder closes the transport");
}

/// `account`'s device key: its real endpoint's, as its manifest names it (TH-35).
fn device_key(account: &TestAccount) -> iroh::SecretKey {
    account.unlocked.iroh_secret_key()
}

/// A `LocalOnly`-shaped real Iroh endpoint (loopback only, no relay,
/// discovery or port mapping) whose every QUIC stream advertises a receive
/// window of `window` bytes.
async fn bind_with_stream_window(key: iroh::SecretKey, window: u32) -> IrohEndpoint {
    let transport = QuicTransportConfig::builder()
        .stream_receive_window(VarInt::from_u32(window))
        .build();
    let bind = iroh::Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .transport_config(transport)
        .portmapper_config(PortmapperConfig::Disabled)
        .clear_ip_transports()
        .bind_addr((Ipv4Addr::LOCALHOST, 0))
        .expect("the loopback bind address is valid")
        .bind();
    tokio::time::timeout(TEST_TIMEOUT, bind)
        .await
        .expect("bind in time")
        .expect("bind a loopback endpoint")
}

/// NET-01 over real QUIC: both closures several times a forced small stream
/// receive window. Real time, so a stall shows as the page deadline (20 s)
/// failing the handshake; [`REAL_HANDSHAKE_BOUND`] is longer than that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authority_exchange_progresses_over_real_quic_with_a_small_stream_window() {
    const REAL_WINDOW_BYTES: u32 = 1_024;
    const REAL_HANDSHAKE_BOUND: Duration = Duration::from_secs(45);
    let owner = TestAccount::create("net01-quic-owner");
    let member = TestAccount::create("net01-quic-member");
    grow_governance(&owner, LARGE_PAIRS);
    grow_governance(&member, LARGE_PAIRS);
    let room_id = joined_space(&owner, &member);
    for account in [&owner, &member] {
        assert!(closure_bytes(account, room_id) > 4 * REAL_WINDOW_BYTES as usize);
    }

    let owner_endpoint = bind_with_stream_window(device_key(&owner), REAL_WINDOW_BYTES).await;
    let owner_addr = owner_endpoint.addr();
    let listener = IrohScopedListener::bind(owner_endpoint, ROOM_SCOPED_SESSION_ALPN);
    let member_endpoint = bind_with_stream_window(device_key(&member), REAL_WINDOW_BYTES).await;
    let dialer = IrohScopedDialer::new(member_endpoint);
    let (dialed, accepted) = tokio::join!(
        tokio::time::timeout(
            TEST_TIMEOUT,
            dialer.dial(owner_addr, ROOM_SCOPED_SESSION_ALPN)
        ),
        tokio::time::timeout(TEST_TIMEOUT, listener.accept()),
    );
    let member_link = dialed.expect("dial in time").expect("dial the owner");
    let owner_link = accepted
        .expect("accept in time")
        .expect("accept the member");

    let started = std::time::Instant::now();
    let (initiated, accepted) = tokio::join!(
        tokio::time::timeout(
            REAL_HANDSHAKE_BOUND,
            scoped_session_initiate(&member.app, member_link, room_id, member.device(), 2_000),
        ),
        tokio::time::timeout(
            REAL_HANDSHAKE_BOUND,
            scoped_session_accept(&owner.app, owner_link, owner.device(), 2_000),
        ),
    );
    let elapsed = started.elapsed();
    let initiated = initiated.expect("the initiator settles in time");
    let accepted = accepted.expect("the responder settles in time");
    initiated.unwrap_or_else(|error| {
        panic!("the initiator completes the authority exchange after {elapsed:?}: {error}")
    });
    accepted.unwrap_or_else(|error| {
        panic!("the responder completes the authority exchange after {elapsed:?}: {error}")
    });
}

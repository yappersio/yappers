//! Audit NET-02 follow-up (2026-10-11): the app's one authority reception
//! budget (`super::super::authority_budget`) across concurrent handshakes.
//! Hostile initiators are played by hand ([`hold_after_first_page`]): each
//! presents a real member's closure under a commitment declaring far more
//! than it holds -- what a malicious client does to make a receiver reserve
//! room -- sends the first page, and then sends nothing more until
//! released, so its responder holds the reservation meanwhile.

use std::{future::Future, pin::Pin, task::Poll};

use hub_core::{
    governance::GovernanceEnvelope,
    manifest_authority::ManifestAuthorityCommitment,
    room_scoped_session::{RoomScopedAuthorityEnvelopes, SignedRoomScopedProof},
};
use hub_crypto::{ROOM_SCOPED_SESSION_EXPORTER_LABEL, room_scoped_session_exporter_context};
use tokio::sync::watch;

use super::super::authority_budget::{
    AUTHORITY_BUDGET_WAIT, AUTHORITY_BUSY_RETRY_AFTER_MS, AUTHORITY_RECEPTION_BUDGET_BYTES,
    AUTHORITY_SMALL_CLOSURE_BYTES, AUTHORITY_SMALL_LANE_BYTES,
};
use super::authority_exchange_tests::{grow_governance, joined_space};
use super::*;

const MIB: u64 = 1_024 * 1_024;
/// The responder every test here dials.
const RESPONDER_SEED: u8 = 200;

/// Polls every future to completion, all on this one task.
async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures = futures
        .into_iter()
        .map(Box::pin)
        .collect::<Vec<Pin<Box<F>>>>();
    let mut outputs = futures
        .iter()
        .map(|_| None)
        .collect::<Vec<Option<F::Output>>>();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (future, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            if output.is_none() {
                match future.as_mut().poll(context) {
                    Poll::Ready(value) => *output = Some(value),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    outputs
        .into_iter()
        .map(|output| output.expect("polled to completion"))
        .collect()
}

/// `account`'s real closure for `room_id` under a commitment declaring
/// `declared_bytes` and 10,000 envelopes: a lie the contract's receiver can
/// only catch once the closure falls short, after it reserved room.
fn inflated(
    account: &TestAccount,
    room_id: RoomId,
    declared_bytes: u64,
) -> (ManifestAuthorityCommitment, Vec<GovernanceEnvelope>) {
    let authority = account
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("local authority");
    let mut commitment = authority.commitment().clone();
    commitment.operation_count = 10_000;
    commitment.aggregate_closure_byte_count =
        u32::try_from(declared_bytes).expect("a declaration within the contract");
    (commitment, authority.governance_envelopes().to_vec())
}

/// How a hand-played initiator's handshake ended.
#[derive(Debug, PartialEq, Eq)]
enum Ending {
    /// It sent its first page and held until released.
    Released,
    /// The responder closed it with this code and `retry_after_ms`.
    Closed(u16, Option<u32>),
    /// Something else: a read failed or an unexpected frame came.
    Other(String),
}

/// Plays the initiator as `account`'s own device over `link`: Hello, Proof,
/// then the first page of `envelopes` under `commitment`, short of the last,
/// followed by `more` copies of it as further pages. Then it sends nothing
/// more until `release` turns true, unless the responder answers first.
async fn hold_after_first_page(
    link: Arc<dyn ScopedLink>,
    room_id: RoomId,
    account: &TestAccount,
    (commitment, envelopes): (ManifestAuthorityCommitment, Vec<GovernanceEnvelope>),
    more: usize,
    mut release: watch::Receiver<bool>,
) -> Ending {
    let (mut send, mut recv) = link.open_bi().await.expect("open the handshake stream");
    let hello = test_hello(
        room_id,
        account.device(),
        account.account_id(),
        commitment.target_manifest_id,
        70,
        2_000,
    );
    write_frame_generic(
        &mut send,
        MessageType::RoomScoped,
        &encode_canonical_body(&hello).expect("encode hello"),
        TEST_TIMEOUT,
    )
    .await
    .expect("write hello");
    let frame = read_frame_generic(&mut recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
        .await
        .expect("read the responder's hello");
    let responder_hello: RoomScopedHello =
        decode_canonical_body(frame.body()).expect("decode the responder's hello");
    let transcript = RoomScopedTranscript {
        version: WireVersion::new(),
        initiator: hello,
        responder: responder_hello,
    };
    let context = room_scoped_session_exporter_context(&transcript).expect("exporter context");
    let exporter = RoomScopedSessionExporterSecret::try_from_bytes(
        link.export_secret(ROOM_SCOPED_SESSION_EXPORTER_LABEL, &context)
            .expect("export the link secret"),
    )
    .expect("exporter secret");
    let proof = sign_room_scoped_proof(
        account.device(),
        &transcript,
        RoomScopedSessionRole::INITIATOR,
        &exporter,
    )
    .expect("sign the proof");
    write_frame_generic(
        &mut send,
        MessageType::RoomScoped,
        &encode_canonical_body(&proof).expect("encode proof"),
        TEST_TIMEOUT,
    )
    .await
    .expect("write proof");
    let frame = read_frame_generic(&mut recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
        .await
        .expect("read the responder's proof");
    let _: SignedRoomScopedProof =
        decode_canonical_body(frame.body()).expect("decode the responder's proof");

    let page = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AuthorityPage {
            commitment,
            envelopes: RoomScopedAuthorityEnvelopes::new(envelopes).expect("a bounded page"),
            page_index: 0,
            last: false,
        },
    };
    let page = encode_canonical_body(&page).expect("encode the page");
    for _ in 0..=more {
        if let Err(error) =
            write_frame_generic(&mut send, MessageType::RoomScoped, &page, TEST_TIMEOUT).await
        {
            return Ending::Other(format!("writing a page failed: {error}"));
        }
    }

    tokio::select! {
        _ = release.wait_for(|released| *released) => Ending::Released,
        frame = read_frame_generic(&mut recv, &[MessageType::RoomScoped], Duration::from_secs(600)) => {
            match frame.map(|frame| decode_canonical_body::<RoomScopedFrame>(frame.body())) {
                Ok(Ok(RoomScopedFrame {
                    kind: RoomScopedFrameKind::Close { code, retry_after_ms },
                    ..
                })) => Ending::Closed(code.code(), retry_after_ms),
                other => Ending::Other(format!("{other:?}")),
            }
        }
    }
}

/// Waits, on the paused clock, until `owner`'s budget holds `bytes`.
async fn until_held(owner: &TestAccount, bytes: u64) {
    let budget = owner.app.scoped_room_runtime.authority_reception();
    for _ in 0..1_000 {
        if budget.held() == bytes {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("the budget holds {} bytes, not {bytes}", budget.held());
}

/// Four hostile initiators, each from its own endpoint, declare 30 MiB at
/// once: two fit the 80 MiB large lane and hold their room; the other two
/// wait [`AUTHORITY_BUDGET_WAIT`] and are refused `BUSY`. Meanwhile an
/// honest member's real handshake, a small closure, completes at once. The
/// budget never holds more than the large lane allows, and gives every
/// byte back once the held handshakes end.
#[tokio::test(start_paused = true)]
async fn concurrent_large_closures_stay_within_the_budget_and_a_small_one_still_passes() {
    let owner = TestAccount::create("budget-concurrent-owner");
    let member = TestAccount::create("budget-concurrent-member");
    let room_id = joined_space(&owner, &member);
    let network = MemoryNetwork::new();
    let mut links = Vec::new();
    for seed in 160..164 {
        links.push(dial_pair(&network, seed, RESPONDER_SEED).await);
    }
    // TH-35: the honest member dials from its own endpoint to the owner's.
    let (honest_dialer, honest_acceptor) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (release, released) = watch::channel(false);
    let budget = owner.app.scoped_room_runtime.authority_reception();

    let hostile = links
        .into_iter()
        .map(|(dialer, acceptor)| {
            let released = released.clone();
            let member = &member;
            let owner = &owner;
            async move {
                tokio::join!(
                    scoped_session_accept(&owner.app, acceptor, owner.device(), 2_000),
                    hold_after_first_page(
                        dialer,
                        room_id,
                        member,
                        inflated(member, room_id, 30 * MIB),
                        0,
                        released,
                    ),
                )
            }
        })
        .collect::<Vec<_>>();
    let probe = async {
        until_held(&owner, 60 * MIB).await;
        let started = tokio::time::Instant::now();
        let (initiated, accepted) = tokio::join!(
            scoped_session_initiate(&member.app, honest_dialer, room_id, member.device(), 2_000),
            scoped_session_accept(&owner.app, honest_acceptor, owner.device(), 2_000),
        );
        initiated.expect("the honest member's handshake completes");
        accepted.expect("the owner accepts the honest member");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a small closure never waits on large ones ({:?})",
            started.elapsed()
        );
        // The refused two have waited out their wait meanwhile.
        tokio::time::sleep(AUTHORITY_BUDGET_WAIT + Duration::from_secs(1)).await;
        assert_eq!(
            budget.held(),
            60 * MIB,
            "the admitted two still hold their room"
        );
        release.send(true).expect("release the held handshakes");
    };
    let (outcomes, ()) = tokio::join!(join_all(hostile), probe);

    let busy = outcomes
        .iter()
        .filter(|(accepted, ending)| {
            matches!(
                accepted,
                Err(ScopedSessionError::AuthorityBusy { retry_after_ms })
                    if *retry_after_ms == AUTHORITY_BUSY_RETRY_AFTER_MS
            ) && *ending
                == Ending::Closed(
                    RoomScopedCloseCode::BUSY.code(),
                    Some(AUTHORITY_BUSY_RETRY_AFTER_MS),
                )
        })
        .count();
    let held = outcomes
        .iter()
        .filter(|(accepted, ending)| accepted.is_err() && *ending == Ending::Released)
        .count();
    assert_eq!((busy, held), (2, 2), "{outcomes:?}");
    // The two admitted 30 MiB declarations, and the honest closure's few
    // hundred bytes beside them: nothing more was ever held.
    let peak = budget.peak();
    assert!(
        (60 * MIB..60 * MIB + AUTHORITY_SMALL_CLOSURE_BYTES).contains(&peak),
        "peak {peak}"
    );
    const _: () =
        assert!(60 * MIB <= AUTHORITY_RECEPTION_BUDGET_BYTES - AUTHORITY_SMALL_LANE_BYTES);
    assert_eq!(budget.held(), 0, "every reservation was given back");
}

/// One transport peer holds at most one maximal closure (64 MiB) at once:
/// a second handshake from the same endpoint is refused `BUSY` even for a
/// tiny declaration while the budget has room, and another peer's large
/// closure still fits beside it.
#[tokio::test(start_paused = true)]
async fn one_peer_holds_at_most_its_share() {
    let owner = TestAccount::create("budget-share-owner");
    let member = TestAccount::create("budget-share-member");
    let room_id = joined_space(&owner, &member);
    let network = MemoryNetwork::new();
    let first = dial_pair(&network, 180, RESPONDER_SEED).await;
    let second = dial_pair(&network, 180, RESPONDER_SEED).await;
    let other = dial_pair(&network, 181, RESPONDER_SEED).await;
    let (release, released) = watch::channel(false);
    let budget = owner.app.scoped_room_runtime.authority_reception();

    let attempt = |(dialer, acceptor): (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>),
                   declared: u64| {
        let released = released.clone();
        let member = &member;
        let owner = &owner;
        async move {
            tokio::join!(
                scoped_session_accept(&owner.app, acceptor, owner.device(), 2_000),
                hold_after_first_page(
                    dialer,
                    room_id,
                    member,
                    inflated(member, room_id, declared),
                    0,
                    released,
                ),
            )
        }
    };
    let (maximal, other_peer, same_peer) = tokio::join!(
        attempt(first, 64 * MIB),
        async {
            until_held(&owner, 64 * MIB).await;
            attempt(other, 16 * MIB).await
        },
        async {
            until_held(&owner, 80 * MIB).await;
            let same_peer = attempt(second, 1_024).await;
            release.send(true).expect("release the held handshakes");
            same_peer
        },
    );

    assert_eq!(maximal.1, Ending::Released);
    assert!(
        matches!(same_peer.0, Err(ScopedSessionError::AuthorityBusy { .. })),
        "{same_peer:?}"
    );
    assert_eq!(
        same_peer.1,
        Ending::Closed(
            RoomScopedCloseCode::BUSY.code(),
            Some(AUTHORITY_BUSY_RETRY_AFTER_MS)
        )
    );
    assert_eq!(
        other_peer.1,
        Ending::Released,
        "another peer still fits beside it"
    );
    assert_eq!(budget.peak(), 80 * MIB);
    assert_eq!(budget.held(), 0);
}

/// A real initiator still writing a closure larger than its stream window
/// when the responder has no room reads the responder's `BUSY` refusal --
/// the responder drains its remaining pages unread -- and reports the
/// `retry_after` its dialer backs off by.
#[tokio::test(start_paused = true)]
async fn a_refused_initiator_reads_busy_and_its_retry_after() {
    let owner = TestAccount::create("budget-refused-owner");
    let member = TestAccount::create("budget-refused-member");
    grow_governance(&member, 12);
    let room_id = joined_space(&owner, &member);
    // The whole budget held elsewhere, small lane included.
    let budget = owner.app.scoped_room_runtime.authority_reception();
    // Small closures from as many peers as the budget holds, so it stays full whatever its
    // size, lanes or per-peer share.
    let fillers = (0..AUTHORITY_RECEPTION_BUDGET_BYTES / AUTHORITY_SMALL_CLOSURE_BYTES)
        .map(|index| {
            let mut peer = [0xf0_u8; 32];
            peer[..8].copy_from_slice(&index.to_be_bytes());
            budget
                .try_reserve(
                    hub_core::ids::IrohEndpointId::from_bytes(peer),
                    AUTHORITY_SMALL_CLOSURE_BYTES,
                )
                .expect("an empty budget takes it")
        })
        .collect::<Vec<_>>();
    assert_eq!(budget.held(), AUTHORITY_RECEPTION_BUDGET_BYTES);

    let network = MemoryNetwork::with_stream_window(1_024);
    let (dialer, acceptor) = dial_pair(&network, 190, RESPONDER_SEED).await;
    let started = tokio::time::Instant::now();
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(&member.app, dialer, room_id, member.device(), 2_000),
        scoped_session_accept(&owner.app, acceptor, owner.device(), 2_000),
    );
    assert!(
        matches!(accepted, Err(ScopedSessionError::AuthorityBusy { .. })),
        "{accepted:?}"
    );
    let error = initiated.expect_err("the initiator is refused");
    assert_eq!(
        error.busy_retry_after(),
        Some(Duration::from_millis(u64::from(
            AUTHORITY_BUSY_RETRY_AFTER_MS
        ))),
        "{error:?}"
    );
    assert!(
        started.elapsed() < AUTHORITY_BUDGET_WAIT + Duration::from_secs(1),
        "refused after the budget wait, not a deadline ({:?})",
        started.elapsed()
    );

    // A hostile initiator still writing page after page into a 1 KiB
    // window: the refusal drains them, so it too reads the `BUSY` close.
    let (dialer, acceptor) = dial_pair(&network, 191, RESPONDER_SEED).await;
    let (_release, released) = watch::channel(false);
    let (accepted, ending) = tokio::join!(
        scoped_session_accept(&owner.app, acceptor, owner.device(), 2_000),
        hold_after_first_page(
            dialer,
            room_id,
            &member,
            inflated(&member, room_id, 30 * MIB),
            16,
            released,
        ),
    );
    assert!(
        matches!(accepted, Err(ScopedSessionError::AuthorityBusy { .. })),
        "{accepted:?}"
    );
    assert_eq!(
        ending,
        Ending::Closed(
            RoomScopedCloseCode::BUSY.code(),
            Some(AUTHORITY_BUSY_RETRY_AFTER_MS)
        )
    );
    drop(fillers);
    assert_eq!(budget.held(), 0);
}

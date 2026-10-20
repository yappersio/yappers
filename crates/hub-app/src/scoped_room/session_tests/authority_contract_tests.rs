//! Audit NET-02 (2026-10-11): the handshake carries every closure the
//! authority format admits, and refuses a page outside the shared contract
//! (`hub_core::room_scoped_authority`) with its own error. Before, the
//! reader stopped at 64 pages of 512 envelopes -- 32,768 -- while the writer
//! and the format went to 100,000.
//!
//! The initiator here is played by hand ([`present_authority`]) so a test
//! chooses the closure and its pages: a closure past 32,768 envelopes is far
//! too large to grow in a store one append at a time. Its pages are 512
//! envelopes each, as the writer before the contract paged, so the same
//! peer drives the handshake before and after.

use hub_core::{
    governance::GovernanceEnvelope,
    ids::GovernanceOpId,
    manifest_authority::ManifestAuthorityCommitment,
    room_scoped_session::{RoomScopedAuthorityEnvelopes, RoomScopedReady, SignedRoomScopedProof},
};
use hub_crypto::{ROOM_SCOPED_SESSION_EXPORTER_LABEL, room_scoped_session_exporter_context};

use super::authority_exchange_tests::joined_space;
use super::*;

/// The handshake reader's page bound before the contract, in envelopes.
const PRE_CONTRACT_ENVELOPE_BOUND: usize = 64 * 512;

/// `account`'s stored closure grown to exactly `total` envelopes by devices
/// authorized and revoked, root-signed and never stored, in commitment
/// (id) order. Shaped so the governance replay's ancestry walks stay short,
/// whatever `total`: every authorization hangs off the account's stored
/// frontier, and its revocation joins one revocation chain behind the
/// previous one -- a plain linear history of that length would exhaust the
/// replay's own ancestry budget long before 32,768 envelopes. When one
/// envelope is left over, its device stays authorized.
fn wide_closure(account: &TestAccount, total: usize) -> Vec<GovernanceEnvelope> {
    let account_id = account.account_id();
    let current = load_current_governance(account.app.store(), account_id).expect("governance");
    let reduction = current.complete().reduction();
    let mailbox_inbox_id = reduction.mailbox_inbox_id.expect("account mailbox");
    let base_height = reduction
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .expect("accepted governance");
    let frontier = current.frontier().to_vec();
    let mut operations = current.operations().to_vec();
    assert!(total > operations.len(), "the closure only grows");
    let root = unlock_root(account);
    let mut tail: Option<(GovernanceOpId, u64)> = None;
    let mut index = 0_u32;
    while operations.len() < total {
        index += 1;
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
        let mut endpoint = [0xA5_u8; 32];
        endpoint[..4].copy_from_slice(&index.to_le_bytes());
        let authorization = root
            .root()
            .authorize_device_payload(
                DeviceAuthorizedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    signing_public_key: device.signing_key().public_key(),
                    encryption_public_key: device.encryption_key().public_key(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes(endpoint),
                    mailbox_inbox_id,
                },
                GovernanceRefs::new(frontier.clone()).expect("governance parents"),
                base_height + 1,
            )
            .expect("authorize a device");
        let authorization_id = authorization.unsigned.governance_op_id;
        operations.push(authorization);
        if operations.len() == total {
            break;
        }
        let (mut parents, height) = match tail {
            Some((previous, height)) => (vec![previous, authorization_id], height + 1),
            None => (vec![authorization_id], base_height + 2),
        };
        parents.sort();
        let revocation = root
            .root()
            .revoke_device(
                device.device_id(),
                device.generation(),
                0,
                None,
                GovernanceRefs::new(parents).expect("governance parents"),
                height,
            )
            .expect("revoke the device");
        tail = Some((revocation.unsigned.governance_op_id, height));
        operations.push(revocation);
    }
    root.lock();
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    operations
}

/// The current manifest id of the closure `commitment` names.
fn manifest_of(commitment: &ManifestAuthorityCommitment) -> ManifestId {
    commitment.target_manifest_id
}

/// Writes one handshake body as a frame.
async fn write_body<T: hub_core::codec::WireBody>(send: &mut ScopedSendStream, body: &T) {
    write_frame_generic(
        send,
        MessageType::RoomScoped,
        &encode_canonical_body(body).expect("encode a handshake body"),
        TEST_TIMEOUT,
    )
    .await
    .expect("write a handshake frame");
}

/// Reads one frame as `T`, or the peer's `Close` code as the error.
async fn read_body<T: hub_core::codec::WireBody>(recv: &mut ScopedRecvStream) -> Result<T, String> {
    let frame = read_frame_generic(recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
        .await
        .map_err(|error| format!("read failed: {error}"))?;
    if let Ok(body) = decode_canonical_body::<T>(frame.body()) {
        return Ok(body);
    }
    match decode_canonical_body::<RoomScopedFrame>(frame.body()) {
        Ok(RoomScopedFrame {
            kind: RoomScopedFrameKind::Close { code, .. },
            ..
        }) => Err(format!("closed with code {}", code.code())),
        _ => Err("an unexpected frame".to_string()),
    }
}

/// Plays the initiator over `link` as `account`'s own device, presenting
/// `commitment` in `pages`, in the transcript's order: Hello, Proof, every
/// page, then the responder's closure and Ready. Returns how many envelopes
/// the responder's closure held, or how the responder ended it.
async fn present_authority(
    link: Arc<dyn ScopedLink>,
    room_id: RoomId,
    account: &TestAccount,
    commitment: &ManifestAuthorityCommitment,
    pages: &[&[GovernanceEnvelope]],
) -> Result<usize, String> {
    let (mut send, mut recv) = link.open_bi().await.expect("open the handshake stream");
    let hello = test_hello(
        room_id,
        account.device(),
        account.account_id(),
        manifest_of(commitment),
        60,
        2_000,
    );
    write_body(&mut send, &hello).await;
    let responder_hello: RoomScopedHello = read_body(&mut recv).await?;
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
    write_body(&mut send, &proof).await;
    let _responder_proof: SignedRoomScopedProof = read_body(&mut recv).await?;

    for (index, page) in pages.iter().enumerate() {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::AuthorityPage {
                commitment: commitment.clone(),
                envelopes: RoomScopedAuthorityEnvelopes::new(page.to_vec())
                    .expect("a bounded page"),
                page_index: u32::try_from(index).expect("page index"),
                last: index + 1 == pages.len(),
            },
        };
        write_body(&mut send, &frame).await;
    }

    let mut received = 0;
    loop {
        let frame: RoomScopedFrame = read_body(&mut recv).await?;
        let (envelopes, last) = match frame.kind {
            RoomScopedFrameKind::AuthorityPage {
                envelopes, last, ..
            } => (envelopes, last),
            RoomScopedFrameKind::Close { code, .. } => {
                return Err(format!("closed with code {}", code.code()));
            }
            _ => return Err("expected an authority page".to_string()),
        };
        received += envelopes.as_slice().len();
        if last {
            break;
        }
    }
    let _ready: RoomScopedReady = read_body(&mut recv).await?;
    Ok(received)
}

/// `closure` in pages of 512 envelopes, as the writer paged before the
/// contract.
fn pages_of_512(closure: &[GovernanceEnvelope]) -> Vec<&[GovernanceEnvelope]> {
    closure.chunks(512).collect()
}

/// Runs the hand-played initiator for `member` against `owner`'s real
/// responder over a fresh link, presenting `closure` in `pages`.
async fn handshake_with(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    authority: &AcceptedRoomAccountAuthority,
    pages: &[&[GovernanceEnvelope]],
    _seeds: (u8, u8),
) -> (
    Result<super::super::EstablishedScopedSession, ScopedSessionError>,
    Result<usize, String>,
) {
    let network = MemoryNetwork::new();
    let (dialer, acceptor) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    tokio::join!(
        scoped_session_accept(&owner.app, acceptor, owner.device(), 2_000),
        present_authority(dialer, room_id, member, authority.commitment(), pages),
    )
}

/// NET-02: a closure one envelope past the old bound -- 65 pages of 512 --
/// that the format admits crosses the handshake: the responder assembles,
/// validates and accepts all of it. (Keeping it is another matter: the
/// store caches at most 1,024 records of a Space member's closure, R-SYNC-6,
/// and skips a larger one with a warning, the session going on.)
#[tokio::test(start_paused = true)]
async fn a_closure_of_more_than_32768_envelopes_crosses_the_handshake() {
    let owner = TestAccount::create("net02-wide-owner");
    let member = TestAccount::create("net02-wide-member");
    let room_id = joined_space(&owner, &member);
    let closure = wide_closure(&member, PRE_CONTRACT_ENVELOPE_BOUND + 1);
    let authority = branch_authority(&member, room_id, closure);
    let pages = pages_of_512(authority.governance_envelopes());
    assert_eq!(pages.len(), 65);

    let (accepted, presented) =
        handshake_with(&owner, &member, room_id, &authority, &pages, (130, 131)).await;
    let accepted = accepted.expect("the responder accepts a closure the format admits");
    assert_eq!(accepted.peer_account_id, member.account_id());
    assert_eq!(accepted.visibility, ScopedSessionVisibility::Member);
    let responder_closure = presented.expect("the responder answers with its closure and Ready");
    assert!(responder_closure > 0);
}

/// NET-02, the receiving half's page bound: a closure in exactly the pages
/// its commitment allows crosses; the same closure split over one page more
/// is refused at the page that would need it, with the contract's own
/// error, and the responder closes `PROTOCOL`.
#[tokio::test(start_paused = true)]
async fn a_closure_split_past_its_page_bound_is_refused_with_the_contract_error() {
    let owner = TestAccount::create("net02-split-owner");
    let member = TestAccount::create("net02-split-member");
    let room_id = joined_space(&owner, &member);
    // Three envelopes: one page, short of both page bounds.
    let authority = branch_authority(&member, room_id, wide_closure(&member, 3));
    let closure = authority.governance_envelopes();
    assert_eq!(
        hub_core::limits::room_scoped_authority_max_pages(
            authority.commitment().operation_count,
            authority.commitment().aggregate_closure_byte_count,
        ),
        1
    );

    let (accepted, presented) =
        handshake_with(&owner, &member, room_id, &authority, &[closure], (132, 133)).await;
    accepted.expect("one page, the bound, crosses");
    presented.expect("the responder answers");

    let split: [&[GovernanceEnvelope]; 2] = [&closure[..1], &closure[1..]];
    let (accepted, presented) =
        handshake_with(&owner, &member, room_id, &authority, &split, (134, 135)).await;
    assert!(
        matches!(
            accepted,
            Err(ScopedSessionError::AuthorityContract(
                hub_core::room_scoped_authority::RoomScopedAuthorityContractError::TooManyPages {
                    limit: 1
                }
            ))
        ),
        "{accepted:?}"
    );
    assert_eq!(
        presented,
        Err(format!(
            "closed with code {}",
            RoomScopedCloseCode::PROTOCOL.code()
        ))
    );
}

/// NET-02's shared time budget: a deadline bound by an [`AuthorityAllowance`]
/// stretches by exactly what the exchange inside it grants -- a closure's
/// transfer allowance at the contract's rate -- and no further.
#[tokio::test(start_paused = true)]
async fn an_authority_allowance_stretches_its_deadline_by_what_is_granted() {
    use super::super::session::AuthorityAllowance;
    // 256 KiB at 128 KiB/s: two seconds.
    const BYTES: u32 = 256 * 1024;
    assert_eq!(
        hub_core::room_scoped_authority::room_scoped_authority_transfer_allowance(BYTES),
        Duration::from_secs(2)
    );
    let allowance = AuthorityAllowance::default();
    let stretched = allowance
        .bound(Duration::from_secs(1), async {
            allowance.grant(BYTES);
            tokio::time::sleep(Duration::from_millis(2_900)).await;
        })
        .await;
    assert!(stretched.is_some(), "1 s + 2 s granted covers 2.9 s");
    assert_eq!(allowance.granted(), Duration::from_secs(2));

    let allowance = AuthorityAllowance::default();
    let started = tokio::time::Instant::now();
    let expired = allowance
        .bound(Duration::from_secs(1), async {
            allowance.grant(BYTES);
            tokio::time::sleep(Duration::from_millis(3_100)).await;
        })
        .await;
    assert!(expired.is_none(), "1 s + 2 s granted does not cover 3.1 s");
    assert_eq!(started.elapsed(), Duration::from_secs(3));

    let ungranted = AuthorityAllowance::default()
        .bound(
            Duration::from_secs(1),
            tokio::time::sleep(Duration::from_millis(1_100)),
        )
        .await;
    assert!(
        ungranted.is_none(),
        "nothing granted keeps the fixed deadline"
    );
}

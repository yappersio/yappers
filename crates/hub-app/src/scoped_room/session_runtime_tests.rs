//! In-process tests for ADR 0055 plan slice S11c:
//! [`super::ScopedRoomSessionRuntime`], over `hub_net::scoped_link::MemoryNetwork`
//! with a paused clock. No real network, iroh endpoint bind for its own
//! sake, or account network runtime is started anywhere in this file --
//! `TestAccount::create` binds one throwaway `LocalOnly` endpoint per
//! account purely to move its already-established `DeviceKeyBundle` out of
//! its vault session as an owned, `Arc`-shared value (that type deliberately
//! has no `Clone`); the bound endpoint itself is never dialed or accepted
//! on, since every session below runs over `MemoryNetwork` instead.
//!
//! `TestAccount`/`join_space`/`wait_for`/`settle`/`has_message_text` are
//! trimmed, adapted copies of `sync_tests.rs`'s own helpers of the same
//! name, per that module's own doc comment about copying rather than
//! sharing across sibling test modules.
//! [`owner_creates_space_with_history_and_invite`] is copied the same way
//! from `join_tests.rs`'s own helper of the same (singular) name.
//!
//! Every test that needs an accept side to actually exist, but is not
//! itself testing the accept side's own scheduling, drives it by hand
//! ([`spawn_manual_acceptor`], or [`spawn_busy_refuser`] for one that
//! refuses every dial) rather than spinning up a second full runtime: this
//! both keeps each test focused on the one behaviour it names and gives it
//! an independent count of dials no runtime API exposes, for the timing
//! assertions `runtime_waits_out_a_busy_peers_retry_after`/
//! `runtime_reconnects_after_a_session_ends`/
//! `redeemed_session_keeps_syncing_without_a_further_dial` need. Two full
//! runtimes with no manual session call at all, invite redemption over a
//! fully self-scheduled invitee runtime included, are `end_to_end_tests.rs`.
//!
//! The `redeem_invite_*`/`redeemed_session_*` tests below (S15) and ADR
//! 0055 plan slice S27c's own tests author against [`test_now_ms`] rather
//! than a small virtual constant -- see
//! `end_to_end_tests.rs`'s own `invitee_joins_over_the_runtimes_and_receives_history`
//! doc comment for exactly why: the issuing runtime's inbound admission
//! stamps `current_time_ms()` (real wall time) on the very dial a
//! redemption drives, however paused this test's own timers are, so a
//! small constant would make the invite look years expired by the time the
//! handshake classifies it.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    governance::{DeviceAuthorizedPayload, GovernanceRefs},
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes, RelayUrls},
    message::MessageType,
    room_scope::derive_room_scope_id,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedAttachmentPermitRefusal, RoomScopedCloseCode,
        RoomScopedFrame, RoomScopedFrameKind,
    },
    space_blob_get::{SpaceBlobChunkRange, SpaceBlobChunkRanges},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret, OsEntropy, VaultPassword, VaultRecordKind};
use hub_net::{
    EndpointMode, IrohEndpointAddr, MemoryNetwork, ScopedDialer, ScopedLink, ScopedLinkError,
    ScopedLinkFuture, ScopedListener, endpoint_addr_from_id, write_frame_generic,
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{LocalIdentity, VaultKey};
use hub_viewbase::ValidatedGovernanceClosure;

use crate::{HubApp, InitialVaultProtector};

use super::{
    ScopedEndpointHint, ScopedInviteRedemptionError, ScopedInviteTicket, ScopedMessageContent,
    ScopedMessagePageRequest, ScopedRoomSessionRuntime, ScopedSessionError, authoring, blocks,
    establish_and_join_scoped_session, governance, scoped_session_accept, scoped_session_initiate,
    session_runtime, sync,
};

const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

mod bounded_runtime_tests;
mod ordinary_route_tests;
mod seeder_budget_tests;
mod seeder_gate_tests;

#[tokio::test(start_paused = true)]
async fn unknown_inbound_accepts_over_reserve_cap_close_and_shutdown_closes_pending_accepts() {
    let owner = TestAccount::create("batch-cr02-inbound-cap").await;
    let network = MemoryNetwork::new();
    let listener = network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
    let runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        listener as Arc<dyn ScopedListener>,
        session_runtime::ScopedSessionFanout {
            outbound_target_per_room: 0,
            inbound_limit_per_room: 15,
        },
    );
    let mut held = Vec::new();
    for marker in 0..=session_runtime::MAX_UNKNOWN_INBOUND_ACCEPTS {
        let dialer_id = IrohEndpointId::from_bytes([marker as u8 + 101; 32]);
        let link = network
            .dialer(dialer_id)
            .dial(
                endpoint_addr_from_id(owner.endpoint_id()).unwrap(),
                ROOM_SCOPED_SESSION_ALPN,
            )
            .await
            .unwrap();
        held.push(link);
        settle().await;
    }
    let over_cap = held.last().unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(1), over_cap.closed())
        .await
        .expect("the first unknown accept beyond its allowance closes immediately");
    assert_eq!(closed.code, u32::from(RoomScopedCloseCode::BUSY.code()));
    assert!(
        tokio::time::timeout(Duration::from_millis(1), held[0].closed())
            .await
            .is_err()
    );
    runtime.shutdown().await.unwrap();
    for link in held {
        tokio::time::timeout(Duration::from_secs(1), link.closed())
            .await
            .expect("shutdown closes every unestablished transport");
    }
}

fn start_inbound_runtime(owner: &TestAccount, network: &MemoryNetwork) -> ScopedRoomSessionRuntime {
    ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        session_runtime::ScopedSessionFanout {
            outbound_target_per_room: 0,
            inbound_limit_per_room: 15,
        },
    )
}

async fn dial_streamless(
    network: &MemoryNetwork,
    owner: &TestAccount,
    endpoint: IrohEndpointId,
) -> Arc<dyn ScopedLink> {
    let link = network
        .dialer(endpoint)
        .dial(
            endpoint_addr_from_id(owner.endpoint_id()).unwrap(),
            ROOM_SCOPED_SESSION_ALPN,
        )
        .await
        .unwrap();
    settle().await;
    link
}

async fn establish_inbound_member(
    owner: &TestAccount,
    member: &TestAccount,
    network: &MemoryNetwork,
    runtime: &ScopedRoomSessionRuntime,
    room_id: RoomId,
) -> super::ScopedSyncHandle {
    let link = dial_streamless(network, owner, member.endpoint_id()).await;
    let now_ms = test_now_ms();
    let session = scoped_session_initiate(
        &member.app,
        Arc::clone(&link),
        room_id,
        &member.device,
        now_ms,
    )
    .await
    .expect("a genuine member completes the authority handshake");
    let handle = establish_and_join_scoped_session(
        Arc::clone(&member.app),
        link,
        session,
        Arc::clone(&member.device),
        None,
        now_ms,
    )
    .await
    .expect("a genuine member establishes sync");
    wait_for_connected_peer(runtime, room_id, member.account_id()).await;
    handle
}

async fn assert_streamless_open(link: &Arc<dyn ScopedLink>) {
    assert!(
        tokio::time::timeout(Duration::ZERO, link.closed())
            .await
            .is_err(),
        "the honest member connected while the hostile accept was still pending"
    );
}

#[tokio::test(start_paused = true)]
async fn one_streamless_endpoint_cannot_stop_another_member_establishing() {
    let owner = TestAccount::create("batch-a3-per-endpoint-owner").await;
    let member = TestAccount::create("batch-a3-per-endpoint-member").await;
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let attacker = IrohEndpointId::from_bytes([0xa1; 32]);
    let mut held = Vec::new();
    for _ in 0..session_runtime::MAX_INBOUND_ACCEPTS_PER_ENDPOINT {
        held.push(dial_streamless(&network, &owner, attacker).await);
    }
    let refused = dial_streamless(&network, &owner, attacker).await;
    let close = tokio::time::timeout(Duration::from_millis(100), refused.closed())
        .await
        .expect("the third connection from one endpoint closes promptly");
    assert_eq!(close.code, u32::from(RoomScopedCloseCode::BUSY.code()));
    let handle = tokio::time::timeout(
        Duration::from_secs(2),
        establish_inbound_member(&owner, &member, &network, &runtime, room_id),
    )
    .await
    .expect("the member establishes before hostile first-stream deadlines expire");
    for link in &held {
        assert_streamless_open(link).await;
    }
    handle.stop().await.unwrap();
    runtime.shutdown().await.unwrap();
    for link in held {
        link.closed().await;
    }
}

#[tokio::test(start_paused = true)]
async fn relayed_unknown_endpoints_cannot_use_the_known_member_reserve() {
    let owner = TestAccount::create("batch-a3-reserve-owner").await;
    let member = TestAccount::create("batch-a3-reserve-member").await;
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let mut held = Vec::new();
    for marker in 0..session_runtime::MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS {
        held.push(
            dial_streamless(
                &network,
                &owner,
                IrohEndpointId::from_bytes([0xb0 + marker as u8; 32]),
            )
            .await,
        );
    }
    let refused = dial_streamless(&network, &owner, IrohEndpointId::from_bytes([0xbf; 32])).await;
    let close = tokio::time::timeout(Duration::from_millis(100), refused.closed())
        .await
        .expect("one relayed unknown endpoint past the relayed share closes promptly");
    assert_eq!(close.code, u32::from(RoomScopedCloseCode::BUSY.code()));
    let handle = tokio::time::timeout(
        Duration::from_secs(2),
        establish_inbound_member(&owner, &member, &network, &runtime, room_id),
    )
    .await
    .expect("the genuine member uses the reserve while every relayed unknown remains pending");
    for link in &held {
        assert_streamless_open(link).await;
    }
    handle.stop().await.unwrap();
    runtime.shutdown().await.unwrap();
    for link in held {
        link.closed().await;
    }
}

#[tokio::test(start_paused = true)]
async fn streamless_unknowns_close_after_five_seconds_and_known_members_keep_twenty() {
    let owner = TestAccount::create("batch-a3-stream-deadline-owner").await;
    let member = TestAccount::create("batch-a3-stream-deadline-member").await;
    join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let started = tokio::time::Instant::now();
    let unknown = dial_streamless(&network, &owner, IrohEndpointId::from_bytes([0xc1; 32])).await;
    let known = dial_streamless(&network, &owner, member.endpoint_id()).await;
    let unknown_close = unknown.closed().await;
    assert_eq!(
        unknown_close.code,
        u32::from(RoomScopedCloseCode::PROTOCOL.code())
    );
    assert_eq!(
        started.elapsed(),
        session_runtime::UNKNOWN_INBOUND_FIRST_STREAM_DEADLINE
    );
    assert_streamless_open(&known).await;
    let known_close = known.closed().await;
    assert_eq!(
        known_close.code,
        u32::from(RoomScopedCloseCode::PROTOCOL.code())
    );
    assert_eq!(
        started.elapsed(),
        super::session::SCOPED_SESSION_ACCEPT_DEADLINE
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn kicked_blocked_and_revoked_member_endpoints_lose_the_pending_member_reserve() {
    for policy in ["kick", "block", "revoke"] {
        let owner = TestAccount::create("batch-a3-policy-owner").await;
        let member = TestAccount::create("batch-a3-policy-member").await;
        let base = test_now_ms();
        let (room_id, _) = join_space(&owner, &member, base);
        let network = MemoryNetwork::new();
        let runtime = start_inbound_runtime(&owner, &network);
        settle().await;
        let mut held = Vec::new();
        for marker in 0..session_runtime::MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS {
            held.push(
                dial_streamless(
                    &network,
                    &owner,
                    IrohEndpointId::from_bytes([0xd0 + marker as u8; 32]),
                )
                .await,
            );
        }
        let previously_known = dial_streamless(&network, &owner, member.endpoint_id()).await;
        assert_streamless_open(&previously_known).await;
        match policy {
            "block" => blocks::set_blocked_for_test(&owner.app, &[member.account_id()]),
            "revoke" => revoke_member_endpoint(&owner, &member, room_id),
            "kick" => {
                owner
                    .app
                    .scoped_rooms()
                    .kick_member(
                        &owner.device,
                        room_id,
                        member.account_id(),
                        test_now_ms().max(base + 40),
                    )
                    .expect("the owner removes the member");
            }
            _ => unreachable!(),
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        settle().await;
        let refused = dial_streamless(&network, &owner, member.endpoint_id()).await;
        let close = tokio::time::timeout(Duration::from_millis(100), refused.closed())
            .await
            .expect("a removed, blocked or revoked endpoint can no longer use the member reserve");
        assert_eq!(close.code, u32::from(RoomScopedCloseCode::BUSY.code()));
        for link in &held {
            assert_streamless_open(link).await;
        }
        runtime.shutdown().await.unwrap();
        previously_known.closed().await;
    }
}

fn revoke_member_endpoint(owner: &TestAccount, member: &TestAccount, room_id: RoomId) {
    let newer = revoked_member_authority(member, room_id);
    owner
        .app
        .scoped_rooms()
        .persist_peer_account_authority(&newer)
        .unwrap();
    assert!(
        !owner
            .app
            .scoped_rooms()
            .peer_active_endpoint_ids(room_id, member.account_id())
            .unwrap()
            .contains(&member.endpoint_id())
    );
}

fn revoked_member_authority(member: &TestAccount, room_id: RoomId) -> AcceptedRoomAccountAuthority {
    let authority = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let highest = authority
        .governance()
        .reduction()
        .accepted
        .iter()
        .map(|operation| operation.logical_height)
        .max()
        .unwrap();
    let root = member
        .app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(member.account_id(), VaultRecordKind::Root),
            &VaultPassword::new(&member.password),
            test_now_ms(),
        )
        .unwrap();
    let replacement = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let addition = root
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: replacement.device_id(),
                device_generation: replacement.generation(),
                signing_public_key: replacement.signing_key().public_key(),
                encryption_public_key: replacement.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([0xe1; 32]),
            },
            authority
                .current_manifest()
                .id_body
                .governance_heads
                .clone(),
            highest + 1,
        )
        .unwrap();
    let revocation = root
        .root()
        .revoke_device(
            member.device.device_id(),
            member.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![addition.unsigned.governance_op_id]).unwrap(),
            highest + 2,
        )
        .unwrap();
    root.lock();
    let mut operations = authority.governance_envelopes().to_vec();
    operations.extend([addition, revocation]);
    // The library canonicalizes evidence by operation id and verifies the complete root closure.
    let closure = ValidatedGovernanceClosure::validate(member.account_id(), operations).unwrap();
    AcceptedRoomAccountAuthority::new(
        room_id,
        member.account_id(),
        closure.manifest_authority_commitment().clone(),
        closure.operations().to_vec(),
        Vec::new(),
    )
    .unwrap()
}

#[tokio::test(start_paused = true)]
async fn peer_authority_committed_without_a_scoped_event_immediately_loses_member_reserve() {
    let owner = TestAccount::create("batch-a3-silent-authority-owner").await;
    let member = TestAccount::create("batch-a3-silent-authority-member").await;
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let mut held = Vec::new();
    for marker in 0..session_runtime::MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS {
        held.push(
            dial_streamless(
                &network,
                &owner,
                IrohEndpointId::from_bytes([0xf0 + marker as u8; 32]),
            )
            .await,
        );
    }
    let previously_known = dial_streamless(&network, &owner, member.endpoint_id()).await;
    assert_streamless_open(&previously_known).await;
    let mut authority_events = owner
        .app
        .scoped_room_runtime
        .authority_changes()
        .subscribe();
    let mut invalidations = owner.app.subscribe_state_invalidations();
    let stamp_before = owner
        .app
        .store()
        .peer_account_authority_stamp(owner.account_id(), member.account_id())
        .unwrap();
    let newer = revoked_member_authority(&member, room_id);
    // These are the real durable writes behind card/bootstrap authority import. Deliberately do
    // not call the scoped persistence wrapper: that wrapper publishes the event under test here.
    owner
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            owner.account_id(),
            member.account_id(),
            newer.governance_envelopes(),
        )
        .unwrap();
    let manifest = newer
        .manifests()
        .validated_manifest(newer.current_manifest().manifest_id)
        .unwrap();
    owner
        .app
        .store()
        .manifests()
        .put_trusted(&manifest)
        .unwrap();
    let stamp_after = owner
        .app
        .store()
        .peer_account_authority_stamp(owner.account_id(), member.account_id())
        .unwrap();
    assert_ne!(stamp_before, stamp_after);
    assert!(matches!(
        authority_events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    // No reconcile tick elapses: a cached endpoint must check its own current authority stamp.
    let started = tokio::time::Instant::now();
    let refused = dial_streamless(&network, &owner, member.endpoint_id()).await;
    let close = tokio::time::timeout(Duration::from_millis(100), refused.closed())
        .await
        .expect("a silently revoked cached endpoint cannot borrow the member reserve");
    assert_eq!(close.code, u32::from(RoomScopedCloseCode::BUSY.code()));
    assert!(started.elapsed() < Duration::from_secs(1));
    for link in &held {
        assert_streamless_open(link).await;
    }
    runtime.shutdown().await.unwrap();
    previously_known.closed().await;
}

fn added_member_device_card(member: &TestAccount, room_id: RoomId) -> (HubCard, IrohEndpointId) {
    let authority = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let highest = authority
        .governance()
        .reduction()
        .accepted
        .iter()
        .map(|operation| operation.logical_height)
        .max()
        .unwrap();
    let root = member
        .app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(member.account_id(), VaultRecordKind::Root),
            &VaultPassword::new(&member.password),
            test_now_ms(),
        )
        .unwrap();
    let added = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let endpoint = IrohEndpointSecret::from_bytes([0x71; 32]).endpoint_id();
    let addition = root
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: added.device_id(),
                device_generation: added.generation(),
                signing_public_key: added.signing_key().public_key(),
                encryption_public_key: added.encryption_key().public_key(),
                iroh_endpoint_id: endpoint,
            },
            authority
                .current_manifest()
                .id_body
                .governance_heads
                .clone(),
            highest + 1,
        )
        .unwrap();
    root.lock();
    let mut operations = authority.governance_envelopes().to_vec();
    operations.push(addition);
    let closure = ValidatedGovernanceClosure::validate(member.account_id(), operations).unwrap();
    let manifest = closure.manifest().clone();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
            .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(closure.operations().to_vec())
            .unwrap(),
        checkpoint: None,
    };
    let card = member
        .device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: member.account_id(),
            rotation_epoch: 1,
            signer_device_id: member.device.device_id(),
            signer_device_generation: member.device.generation(),
            signer_public_key: member.device.signing_key().public_key(),
            iroh_endpoint_id: member.endpoint_id(),
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ),
        })
        .unwrap();
    (card, endpoint)
}

#[tokio::test(start_paused = true)]
async fn public_hub_card_import_notifies_once_and_adds_a_new_endpoint_to_member_reserve() {
    let owner = TestAccount::create("batch-a3-card-notify-owner").await;
    let member = TestAccount::create("batch-a3-card-notify-member").await;
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let mut held = Vec::new();
    for marker in 0..session_runtime::MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS {
        held.push(
            dial_streamless(
                &network,
                &owner,
                IrohEndpointId::from_bytes([0x80 + marker as u8; 32]),
            )
            .await,
        );
    }
    let mut changes = owner
        .app
        .scoped_room_runtime
        .authority_changes()
        .subscribe();
    let (card, endpoint) = added_member_device_card(&member, room_id);
    let before = owner
        .app
        .store()
        .peer_account_authority_stamp(owner.account_id(), member.account_id())
        .unwrap();
    owner
        .app
        .import_hub_card(&card)
        .expect("the public API imports a fully signed inline proof");
    let after = owner
        .app
        .store()
        .peer_account_authority_stamp(owner.account_id(), member.account_id())
        .unwrap();
    assert_ne!(before, after);
    assert_eq!(changes.try_recv().unwrap(), member.account_id());
    assert!(matches!(
        changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    owner
        .app
        .import_hub_card(&card)
        .expect("an equal card may be imported again");
    assert_eq!(
        after,
        owner
            .app
            .store()
            .peer_account_authority_stamp(owner.account_id(), member.account_id())
            .unwrap()
    );
    assert!(matches!(
        changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    settle().await;
    let started = tokio::time::Instant::now();
    let newly_known = dial_streamless(&network, &owner, endpoint).await;
    assert_streamless_open(&newly_known).await;
    for link in &held {
        assert_streamless_open(link).await;
    }
    for link in held {
        let closed = link.closed().await;
        assert_eq!(closed.code, u32::from(RoomScopedCloseCode::PROTOCOL.code()));
    }
    assert_streamless_open(&newly_known).await;
    let closed = newly_known.closed().await;
    assert_eq!(closed.code, u32::from(RoomScopedCloseCode::PROTOCOL.code()));
    assert_eq!(
        started.elapsed(),
        super::session::SCOPED_SESSION_ACCEPT_DEADLINE
    );
    runtime.shutdown().await.unwrap();
}

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Unlike `sync_tests.rs`'s own `TestAccount`, this keeps an owned
/// `Arc<DeviceKeyBundle>` (never just a borrow), since
/// `ScopedRoomSessionRuntime::spawn` -- unlike every S11a/b/b2 function this
/// file's siblings drive directly -- must hold the device for its own
/// long-running task, exactly like every other per-account background
/// runtime already does for the same reason.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    password: String,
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
        // `DeviceKeyBundle` deliberately has no `Clone` (it carries secret
        // key material); binding is the only way to move this account's
        // already-established device out of its vault session as an owned
        // value. The resulting endpoint is otherwise unused and simply
        // dropped once its device is extracted.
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
            password: password.to_owned(),
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// Authorizes a fresh device, dialable at `endpoint_id`, as another active
/// device of `account` with its root key, straight into its store's
/// governance -- what a pairing appends, minus a second app behind it. Copied
/// from `authority_cache_tests.rs`'s own helper, which shows a fresh device
/// moves the account's current manifest.
fn authorize_new_device(account: &TestAccount, endpoint_id: IrohEndpointId) {
    let store = account.app.store();
    let account_id = account.account_id();
    let root = store
        .vault()
        .unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            &VaultPassword::new(&account.password),
            1,
        )
        .expect("unlock the root key");
    let governance = store
        .governance()
        .load_page(account_id, None, 512)
        .expect("load the account's governance");
    let parents = governance.frontier.clone();
    let highest_parent = governance
        .operations
        .iter()
        .filter(|operation| parents.contains(&operation.unsigned.governance_op_id))
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .expect("the account has governance");
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
    let authorization = root
        .root()
        .authorize_device(
            &device,
            endpoint_id,
            GovernanceRefs::new(parents.clone()).expect("governance parents"),
            highest_parent + 1,
        )
        .expect("authorize the device");
    store
        .governance()
        .append(&authorization, &parents)
        .expect("append the authorization");
}

/// Creates a Space as `owner`, invites `member`, and admits exactly the
/// S6/S10 bootstrapping needed for `member` to exist as a Space member from
/// `owner`'s own point of view -- adapted from `sync_tests.rs`'s own
/// `join_space` of the same shape. Returns the room id and the member's own
/// `TARGET_INVITE_ACCEPTED` operation id.
fn join_space(
    owner: &TestAccount,
    member: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomOperationId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    join_room(owner, member, space.room_id, base_ms)
}

/// Invites and admits `member` into an existing Space or group `room_id`; the
/// account-authority and invite flow [`join_space`] used before it gained a
/// group variant.
fn join_room(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    base_ms: u64,
) -> (RoomId, RoomOperationId) {
    let member_account = member.account_id();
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
        .invite(&owner.device, room_id, member_account, base_ms + 10)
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

    (room_id, accept_op.unsigned.operation_id)
}

/// Like [`join_space`], but for `owner` plus every account in `members`:
/// creates one Space and one channel, invites and admits each member into
/// the Space (into `owner`'s own store only -- see below), and grants each
/// one access to the channel. ADR 0055 plan slice S27's own bounded-fan-out
/// tests (`bounded_fanout_still_converges_a_message_to_every_member`,
/// `busy_refused_member_still_converges_through_another_member`) and S27c's
/// `twenty_member_space_converges_within_the_default_fanout` use this for a
/// Space with more than one non-owner member.
///
/// Every pair among `owner` and `members` -- not just `owner` with each
/// member, unlike [`join_space`] -- registers the other's own account
/// authority: `peer_active_endpoint_ids` (`mod.rs`'s own `resolve_authority`)
/// needs a registered authority to resolve *any* endpoint for a peer at
/// all, so without this, which pairs end up connected would be decided by
/// which pairs happen to have a resolvable address, not purely by the
/// bounded fan-out logic under test.
///
/// Unlike `join_space`, no member's own store is seeded with any sibling's
/// history here -- only `owner`'s store admits every invite/acceptance/grant
/// (`owner`'s own space-scope operations, imported once into each member the
/// same way `join_space` does for its own single member). Each member
/// instead learns about its siblings, the channel and any message a test
/// sends entirely through its own runtime's real, bounded sync -- exactly
/// the behaviour under test.
fn join_space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, hub_core::ids::RoomChannelId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    // Every account learns every other's authority before anyone joins:
    // each join imports the Space scope, which already holds the earlier
    // members' acceptances, and admitting those needs their authors'
    // authority. The runtimes under test relay authorities themselves
    // (decision 25); this in-process setup has no session to do it.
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
        let member_account = member.account_id();
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room_id, member_account, step_ms)
            .expect("invite member");
        step_ms += 10;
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
            .request_join(&member.device, &ticket, step_ms)
            .expect("build join request");
        step_ms += 10;
        let accept_op = member
            .app
            .scoped_rooms()
            .accept_join(&member.device, &ticket, request, step_ms)
            .expect("member accepts invite");
        step_ms += 10;
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![accept_op.clone()], Vec::new())
            .expect("owner imports acceptance");
        assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member_account,
                    membership_operation_id: accept_op.unsigned.operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms,
            )
            .expect("grant member channel access");
        step_ms += 10;
    }

    (room_id, channel_id)
}

fn has_message_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: hub_core::ids::RoomChannelId,
    text: &str,
) -> bool {
    let Ok(page) = account.app.scoped_rooms().messages(
        &account.device,
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(|message| {
        matches!(
            &message.content,
            ScopedMessageContent::Available { text: Some(value), .. } if value == text
        )
    })
}

/// Polls `condition` every 10 virtual ms (auto-advancing the paused clock as
/// needed) until it becomes true, bounded by [`WAIT_FOR_HARD_BOUND`] of
/// virtual time. Copied from `sync_tests.rs`'s own helper of the same name.
async fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if condition() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition never became true within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Cooperatively yields long enough for any already-queued, non-timer work
/// to settle, without advancing the clock. Copied from `sync_tests.rs`'s own
/// helper of the same name.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// Manually drives `listener`'s own accept loop, completing a real S11a
/// handshake and (for a not-yet-member peer) the join exchange for every
/// inbound link, exactly the accept path `ScopedRoomSessionRuntime` itself
/// runs -- hand-rolled here so a test can count every dial attempt through
/// `dial_count` independently of anything the runtime under test exposes.
/// Every established session is left running detached (never stopped),
/// matching `ScopedSyncHandle`'s own documented behaviour and production's
/// own accept side, which does exactly the same.
fn spawn_manual_acceptor(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    listener: Arc<dyn ScopedListener>,
    dial_count: Arc<AtomicUsize>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let Ok(link) = listener.accept().await else {
                return;
            };
            dial_count.fetch_add(1, Ordering::SeqCst);
            let app = Arc::clone(&app);
            let device = Arc::clone(&device);
            tokio::spawn(async move {
                let now_ms = test_now_ms();
                let Ok(session) =
                    scoped_session_accept(&app, Arc::clone(&link), &device, now_ms).await
                else {
                    return;
                };
                let _ = establish_and_join_scoped_session(app, link, session, device, None, now_ms)
                    .await;
            });
        }
    })
}

/// Supplies genuine authenticated, completed sync handles to budget-policy
/// regressions, while keeping all account stores and the opposite ends alive.
pub(super) async fn with_private_reader_sessions<F, Fut>(check: F)
where
    F: FnOnce(Arc<HubApp>, RoomId, Vec<(AccountId, super::ScopedSyncHandle)>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let owner = TestAccount::create("maintenance-cover-owner").await;
    let mut readers = Vec::new();
    for index in 0..3 {
        readers.push(TestAccount::create(&format!("maintenance-cover-reader-{index}")).await);
    }
    let refs: Vec<_> = readers.iter().collect();
    let (room, _) = join_space_with_members(&owner, &refs, test_now_ms());
    let state = governance::state(&owner.app, room).unwrap();
    let access: Vec<_> = readers
        .iter()
        .map(|reader| {
            (
                RoomChannelAccessGrantee::Member {
                    account_id: reader.account_id(),
                    membership_operation_id: state.membership(reader.account_id()).unwrap(),
                },
                RoomChannelAccessMode::READ_WRITE,
            )
        })
        .collect();
    owner
        .app
        .scoped_rooms()
        .create_channel_with_access(&owner.device, room, "private", &access, test_now_ms() + 200)
        .unwrap();
    owner.app.scoped_rooms().set_on_screen(None, None).unwrap();
    let network = MemoryNetwork::new();
    let mut local = Vec::new();
    let mut remote = Vec::new();
    for reader in &readers {
        let listener = network.listen(reader.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
        let app = Arc::clone(&reader.app);
        let device = Arc::clone(&reader.device);
        let accepting = tokio::spawn(async move {
            let link = listener.accept().await.unwrap();
            let now = test_now_ms();
            let session = scoped_session_accept(&app, Arc::clone(&link), &device, now)
                .await
                .unwrap();
            establish_and_join_scoped_session(app, link, session, device, None, now)
                .await
                .unwrap()
        });
        let link = network
            .dialer(owner.endpoint_id())
            .dial(
                endpoint_addr_from_id(reader.endpoint_id()).unwrap(),
                ROOM_SCOPED_SESSION_ALPN,
            )
            .await
            .unwrap();
        let now = test_now_ms();
        let session =
            scoped_session_initiate(&owner.app, Arc::clone(&link), room, &owner.device, now)
                .await
                .unwrap();
        let handle = establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            link,
            session,
            Arc::clone(&owner.device),
            None,
            now,
        )
        .await
        .unwrap();
        local.push((reader.account_id(), handle));
        remote.push(accepting.await.unwrap());
    }
    wait_for(|| {
        local
            .iter()
            .all(|(_, handle)| handle.exchange_status() == sync::OpeningStatus::Complete)
    })
    .await;
    check(Arc::clone(&owner.app), room, local).await;
    for handle in remote {
        let _ = handle.stop().await;
    }
}

/// Like [`spawn_manual_acceptor`], but refuses every inbound link the way a
/// device over owner decision 24's inbound cap does (`sync.rs`'s own
/// `refuse_inbound_member_busy`, ADR 0055 plan slice S27c): it completes a
/// real S11a handshake, accepts the dialer's sync stream, writes a `BUSY`
/// close carrying `retry_after_ms`, then drains the stream until the dialer
/// finishes its own side, so the dialer's loop always reads the close.
/// Records the virtual instant of every inbound link in `dials`.
/// Hand-rolled rather than calling that function so a test can choose
/// `retry_after_ms`: production always sends
/// `sync::SCOPED_SYNC_BUSY_RETRY_AFTER_MS`, no longer than the retry
/// schedule's own first delay, which could not tell honoring it apart from
/// ignoring it.
fn spawn_busy_refuser(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    listener: Arc<dyn ScopedListener>,
    retry_after_ms: u32,
    dials: Arc<Mutex<Vec<tokio::time::Instant>>>,
) -> tokio::task::JoinHandle<()> {
    spawn_close_refuser(
        app,
        device,
        listener,
        RoomScopedCloseCode::BUSY,
        Some(retry_after_ms),
        dials,
    )
}

/// [`spawn_busy_refuser`]'s body, closing with any code a test chooses.
fn spawn_close_refuser(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    listener: Arc<dyn ScopedListener>,
    code: RoomScopedCloseCode,
    retry_after_ms: Option<u32>,
    dials: Arc<Mutex<Vec<tokio::time::Instant>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let Ok(link) = listener.accept().await else {
                return;
            };
            dials
                .lock()
                .expect("dial log lock")
                .push(tokio::time::Instant::now());
            let app = Arc::clone(&app);
            let device = Arc::clone(&device);
            tokio::spawn(async move {
                let now_ms = test_now_ms();
                let Ok(_session) =
                    scoped_session_accept(&app, Arc::clone(&link), &device, now_ms).await
                else {
                    return;
                };
                let Ok((mut send, mut recv)) = link.accept_bi().await else {
                    return;
                };
                let close = RoomScopedFrame {
                    version: WireVersion::new(),
                    kind: RoomScopedFrameKind::Close {
                        code,
                        retry_after_ms,
                    },
                };
                let body = encode_canonical_body(&close).expect("encode the busy close");
                let written = write_frame_generic(
                    &mut send,
                    MessageType::RoomScoped,
                    &body,
                    Duration::from_secs(5),
                )
                .await;
                if written.is_err() {
                    return;
                }
                drop(send);
                let _ = tokio::time::timeout(
                    Duration::from_secs(5),
                    tokio::io::copy(&mut recv, &mut tokio::io::sink()),
                )
                .await;
            });
        }
    })
}

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

#[tokio::test(start_paused = true)]
async fn runtime_starts_sessions_for_known_rooms_on_startup() {
    let owner = TestAccount::create("s11c-owner-1").await;
    let member = TestAccount::create("s11c-member-1").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let _ = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| {
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner_account, member_account)
            .unwrap_or(None)
            .is_some()
    })
    .await;

    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn runtime_starts_a_session_when_a_new_room_is_authored() {
    let owner = TestAccount::create("s11c-owner-2").await;
    let member = TestAccount::create("s11c-member-2").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // A few idle reconcile passes with no room to act on yet.
    tokio::time::advance(Duration::from_secs(3)).await;
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        0,
        "no room exists yet, so nothing should be dialed"
    );

    let _ = join_space(&owner, &member, 10_000);

    wait_for(|| {
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner_account, member_account)
            .unwrap_or(None)
            .is_some()
    })
    .await;

    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn runtime_reconnects_after_a_session_ends() {
    let owner = TestAccount::create("s11c-owner-3").await;
    let member = TestAccount::create("s11c-member-3").await;
    let _ = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| dial_count.load(Ordering::SeqCst) >= 1).await;

    // `MemoryNetwork::partition` force-closes the already-open link, ending
    // the owner's established session out from underneath the runtime;
    // `heal` only re-enables a *new* dial, it never resurrects the old one.
    network.partition(owner.endpoint_id(), member.endpoint_id());
    network.heal(owner.endpoint_id(), member.endpoint_id());

    wait_for(|| dial_count.load(Ordering::SeqCst) >= 2).await;

    let _ = owner_runtime.shutdown().await;
}

/// ADR 0055 plan slice S27c: a dialer refused with a `BUSY` close does not
/// dial that peer again until the close's own `retry_after_ms` has passed.
/// The refusal arrives the way it does in production
/// ([`spawn_busy_refuser`]): the handshake succeeds, the owner's runtime
/// installs the session, and the session then ends almost at once on the
/// close -- so the delay can only come from that session's own result,
/// which the runtime reads when it reaps it. `retry_after_ms` is the
/// carrier's own maximum, 5 s, well past the retry schedule's own first
/// delay (1 s plus at most 250 ms of jitter), so a runtime that ignored it
/// would dial again far too early.
#[tokio::test(start_paused = true)]
async fn runtime_waits_out_a_busy_peers_retry_after() {
    const RETRY_AFTER_MS: u32 = 5_000;
    let owner = TestAccount::create("s27c-busy-owner").await;
    let member = TestAccount::create("s27c-busy-member").await;
    let _ = join_space(&owner, &member, test_now_ms());

    let network = MemoryNetwork::new();
    let dial_log = Arc::new(Mutex::new(Vec::new()));
    let _refuser = spawn_busy_refuser(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        RETRY_AFTER_MS,
        Arc::clone(&dial_log),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| dial_log.lock().expect("dial log lock").len() >= 2).await;
    let dials = dial_log.lock().expect("dial log lock").clone();
    let waited = dials[1].duration_since(dials[0]);
    assert!(
        waited >= Duration::from_millis(u64::from(RETRY_AFTER_MS)),
        "a busy refusal must hold the next dial back for its own retry_after_ms \
         ({RETRY_AFTER_MS} ms), not merely the retry schedule's own delay (waited only \
         {waited:?})"
    );

    let _ = owner_runtime.shutdown().await;
}

/// Dormancy: a peer's `DORMANT` close puts its pair on the six-hour floor for ordinary
/// reconciliation, but a person opening or posting in the Space dials it at once
/// ([`ScopedRoomSessionRuntime::ensure_session_with`] ignores the retry cooldown).
#[tokio::test(start_paused = true)]
async fn a_dormant_close_blocks_reconcile_but_not_a_targeted_open_or_post() {
    let owner = TestAccount::create("dormant-owner").await;
    let member = TestAccount::create("dormant-member").await;
    let member_account = member.account_id();
    let (room_id, _) = join_space(&owner, &member, test_now_ms());

    let network = MemoryNetwork::new();
    let dials = Arc::new(Mutex::new(Vec::new()));
    let _refuser = spawn_close_refuser(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        RoomScopedCloseCode::DORMANT,
        None,
        Arc::clone(&dials),
    );
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| !dials.lock().expect("dial log lock").is_empty()).await;
    // Let the DORMANT close reach the runtime and end that first session.
    for _ in 0..100 {
        if owner_runtime.outbound_session_count(room_id).await == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(owner_runtime.outbound_session_count(room_id).await, 0);
    let before = dials.lock().expect("dial log lock").len();
    assert!(
        owner_runtime
            .ensure_session_with(room_id, member_account)
            .await,
        "opening or posting could not dial a dormant Space"
    );
    wait_for(|| dials.lock().expect("dial log lock").len() > before).await;
    assert_eq!(
        dials.lock().expect("dial log lock").len(),
        before + 1,
        "the targeted dial did not immediately bypass the six-hour dormant retry"
    );

    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn runtime_stops_cleanly_on_shutdown() {
    let owner = TestAccount::create("s11c-owner-5").await;
    let member = TestAccount::create("s11c-member-5").await;
    let _ = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // Let a real session establish before stopping, so this proves shutdown
    // tears an active session down cleanly, not just an idle runtime.
    wait_for(|| dial_count.load(Ordering::SeqCst) >= 1).await;

    let result = tokio::time::timeout(Duration::from_secs(30), owner_runtime.shutdown()).await;
    assert!(result.is_ok(), "shutdown must complete promptly, not hang");
    assert!(
        result.expect("bounded above").is_ok(),
        "shutdown must report success"
    );
}

/// Creates a Space, a channel and one pre-join message as `owner`, then
/// issues `invitee_account` an invite ticket carrying `owner`'s own endpoint
/// hint ([`loopback_endpoint_hint`]) -- copied from `join_tests.rs`'s
/// own `owner_creates_space_with_history_and_invites`, per this file's own
/// doc comment about copying rather than sharing helpers across sibling
/// test modules. Unlike [`join_space`], `invitee_account`'s own store is
/// left completely untouched here (no `register_account_authority`, no
/// imported operations): every ADR 0055 plan slice S15 test below needs to
/// start from exactly "an account holding nothing but a ticket", which is
/// the one gap [`ScopedRoomSessionRuntime::redeem_invite`] exists to close.
fn owner_creates_space_with_history_and_invite(
    owner: &TestAccount,
    invitee_account: AccountId,
    base_ms: u64,
) -> (RoomId, hub_core::ids::RoomChannelId, ScopedInviteTicket) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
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
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "before you joined",
            base_ms + 30,
        )
        .expect("owner sends text before the invite");
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, invitee_account, base_ms + 40)
        .expect("invite the invitee");
    let ticket = ScopedInviteTicket {
        issuer_endpoint_hint: Some(loopback_endpoint_hint(owner.endpoint_id())),
        ..ticket
    };
    (room_id, channel_id, ticket)
}

/// A dialable hint naming `endpoint_id` at one loopback address -- what an
/// issuing device attaches from its own live endpoint before sharing a
/// ticket (ADR 0055 plan slice S17b; `invite` itself attaches none).
/// `MemoryNetwork` routes a dial by endpoint id alone, so the address is
/// carried and turned into the dialed `IrohEndpointAddr` but never read.
fn loopback_endpoint_hint(endpoint_id: IrohEndpointId) -> ScopedEndpointHint {
    let address = endpoint_addr_from_id(endpoint_id)
        .expect("an account's endpoint id is a valid key")
        .with_ip_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 4_433)));
    ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint")
}

/// ADR 0055 plan slice S15, requirement 2: the session a successful
/// `redeem_invite` installs is not a one-shot join-only link -- it keeps
/// syncing exactly like any other session `install_session` tracks
/// (`outbound = true`), so a message the issuer authors right after the
/// join arrives too, with no further dial. The issuer's own side is driven
/// by [`spawn_manual_acceptor`] here, rather than a second full
/// [`ScopedRoomSessionRuntime`] as in the previous test: this test's whole
/// point is proving *no further dial* happens, and `dial_count` is exactly
/// this file's own established way to observe that from outside a
/// runtime's otherwise-opaque reconcile loop
/// (`runtime_reconnects_after_a_session_ends` and siblings already rely on
/// it the same way). The invitee's own side is still a genuine
/// [`ScopedRoomSessionRuntime`], since that is what `redeem_invite` lives
/// on and is exactly what must be proven to keep using its own installed
/// session rather than reconnecting.
#[tokio::test(start_paused = true)]
async fn redeemed_session_keeps_syncing_without_a_further_dial() {
    let base = test_now_ms();
    let owner = TestAccount::create("s15-owner-2").await;
    let invitee = TestAccount::create("s15-invitee-2").await;
    let invitee_account = invitee.account_id();

    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&owner.app),
        Arc::clone(&owner.device),
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let redeemed_room_id = invitee_runtime
        .redeem_invite(ticket)
        .await
        .expect("redeeming the ticket succeeds");
    assert_eq!(redeemed_room_id, room_id);
    wait_for(|| has_message_text(&invitee, room_id, channel_id, "before you joined")).await;
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        1,
        "the redemption's own dial must be the only one so far"
    );
    settle().await;

    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "after you joined",
            base + 2_000,
        )
        .expect("owner sends a live message");
    wait_for(|| has_message_text(&invitee, room_id, channel_id, "after you joined")).await;

    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        1,
        "the live message must arrive through the redemption's own session -- no further dial"
    );

    let _ = invitee_runtime.shutdown().await;
}

/// ADR 0055 plan slice S15, requirement 3: a ticket can carry no endpoint
/// hint at all -- `invite` attaches none, leaving it to the device sharing
/// the ticket (ADR 0055 plan slice S17b; see `super::ScopedInviteTicket`'s
/// own doc) -- and redeeming such a ticket has nothing to dial at all, so
/// it must fail with the typed
/// `ScopedInviteRedemptionError::NoEndpointHint` rather than hang or panic,
/// and the runtime itself must come through unaffected: shutdown afterward
/// still completes promptly and cleanly, exactly as
/// `runtime_stops_cleanly_on_shutdown` already proves for an otherwise-idle
/// runtime.
#[tokio::test(start_paused = true)]
async fn redeem_invite_without_an_endpoint_hint_fails() {
    let base = test_now_ms();
    let owner = TestAccount::create("s15-owner-3").await;
    let invitee = TestAccount::create("s15-invitee-3").await;
    let invitee_account = invitee.account_id();

    let (_room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base);
    let ticket_without_hint = ScopedInviteTicket {
        issuer_endpoint_hint: None,
        ..ticket
    };

    let network = MemoryNetwork::new();
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let error = invitee_runtime
        .redeem_invite(ticket_without_hint)
        .await
        .expect_err("redeeming a ticket with no endpoint hint must fail");
    assert!(
        matches!(error, ScopedInviteRedemptionError::NoEndpointHint),
        "expected NoEndpointHint, got {error:?}"
    );

    let result = tokio::time::timeout(Duration::from_secs(30), invitee_runtime.shutdown()).await;
    assert!(result.is_ok(), "shutdown must complete promptly, not hang");
    assert!(
        result.expect("bounded above").is_ok(),
        "shutdown must report success"
    );
}

/// ADR 0055 plan slice S15, requirement 4: an issuer nobody can actually
/// reach -- here, simply nobody ever calls `network.listen` for the
/// owner's own endpoint id, so the ticket's own hint names an address with
/// no registered listener at all -- must fail the redemption with the
/// typed dial error, promptly (this test needs no virtual clock advance at
/// all: `MemoryScopedDialer::dial` refuses an unregistered endpoint
/// synchronously, so the elapsed-time assertion below also incidentally
/// shows the failure path never waits out the establishment deadline for a
/// failure this immediate), and the runtime must still shut down cleanly
/// afterward.
#[tokio::test(start_paused = true)]
async fn redeem_invite_with_an_unreachable_issuer_fails() {
    let base = test_now_ms();
    let owner = TestAccount::create("s15-owner-4").await;
    let invitee = TestAccount::create("s15-invitee-4").await;
    let invitee_account = invitee.account_id();

    let (_room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base);

    let network = MemoryNetwork::new();
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let started_at = tokio::time::Instant::now();
    let error = invitee_runtime
        .redeem_invite(ticket)
        .await
        .expect_err("redeeming against an unreachable issuer must fail");
    assert!(
        matches!(error, ScopedInviteRedemptionError::DialFailed(_)),
        "expected DialFailed, got {error:?}"
    );
    assert!(
        tokio::time::Instant::now().duration_since(started_at) < Duration::from_secs(5),
        "an unreachable endpoint must fail the dial immediately, not wait out its deadline"
    );

    let result = tokio::time::timeout(Duration::from_secs(30), invitee_runtime.shutdown()).await;
    assert!(result.is_ok(), "shutdown must complete promptly, not hang");
    assert!(
        result.expect("bounded above").is_ok(),
        "shutdown must report success"
    );
}

/// The chunk ranges of a Blob GET for a blob nothing of which is held locally
/// yet: one unbounded range from the first chunk.
fn whole_blob_ranges() -> SpaceBlobChunkRanges {
    SpaceBlobChunkRanges::new(vec![
        SpaceBlobChunkRange::new(0, None).expect("an unbounded range is well-shaped"),
    ])
    .expect("one range is within the bound")
}

/// ADR 0055 plan slice S23c2a, owner decision 21: the runtime-level entry
/// points -- `ScopedRoomSessionRuntime::request_attachment_permit`/
/// `connected_peers` -- forwarding into a live session and back. The grant
/// decision itself (the four conditions) is exhaustively covered at the
/// session level already (`sync_tests.rs`, `attachment_permit.rs`'s own
/// S23c1 tests); a made-up origin id and a refusal are enough here to prove
/// this runtime's own command-forwarding plumbing (`RuntimeCommand`, the
/// `permit_request_tasks` `JoinSet`, `sync::AttachmentPermitRequester`)
/// carries a real answer all the way from one runtime's own public method,
/// through its loop and a live session's wire round trip, and back.
#[tokio::test(start_paused = true)]
async fn runtime_requests_attachment_permit_from_a_connected_peer() {
    let owner = TestAccount::create("s23c2a-runtime-owner-1").await;
    let member = TestAccount::create("s23c2a-runtime-member-1").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| {
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner_account, member_account)
            .unwrap_or(None)
            .is_some()
    })
    .await;
    settle().await;

    let peers = owner_runtime.connected_peers(room_id).await;
    assert_eq!(
        peers,
        vec![member_account],
        "owner's own runtime must report exactly member as a connected peer"
    );

    let bogus_origin_id = RoomOperationId::from_bytes([55; 32]);
    let error = owner_runtime
        .request_attachment_permit(
            room_id,
            member_account,
            bogus_origin_id,
            whole_blob_ranges(),
        )
        .await
        .expect_err("a made-up origin id can never be granted");
    assert!(
        matches!(
            error,
            sync::ScopedAttachmentPermitRequestError::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT
            )
        ),
        "expected a typed refusal forwarded from member's own live session, got {error:?}"
    );

    let _ = owner_runtime.shutdown().await;
}

/// ADR 0055 plan slice S23c2a: `request_attachment_permit` resolves
/// `NoLiveSession` itself, before ever touching a session, for a peer this
/// runtime has no live session with -- member's own runtime here never
/// reaches owner at all (nothing on `network` ever listens for owner), so
/// no session can ever be installed for this pair.
#[tokio::test(start_paused = true)]
async fn runtime_attachment_permit_request_fails_fast_with_no_live_session() {
    let owner = TestAccount::create("s23c2a-runtime-owner-2").await;
    let member = TestAccount::create("s23c2a-runtime-member-2").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    settle().await;

    let bogus_origin_id = RoomOperationId::from_bytes([56; 32]);
    let error = member_runtime
        .request_attachment_permit(
            room_id,
            owner.account_id(),
            bogus_origin_id,
            whole_blob_ranges(),
        )
        .await
        .expect_err("no live session with owner exists");
    assert!(
        matches!(
            error,
            sync::ScopedAttachmentPermitRequestError::NoLiveSession
        ),
        "expected NoLiveSession, got {error:?}"
    );

    let _ = member_runtime.shutdown().await;
}

/// ADR 0055 plan slice S27, owner decision 24: with a small
/// `outbound_target_per_room`, a device keeps sessions with only a bounded
/// subset of a Space's other members, yet the Space still converges -- an
/// operation a member authors reaches every other member -- because a
/// session already relays every operation both its own sides may see, not
/// only the peer's own (see `sync.rs`'s own module doc). Six accounts
/// (`owner` plus five members) all mutually Space members, each runtime
/// limited to at most 2 outbound sessions per room: with only 5 other
/// members each, no single device can directly reach everyone, so this can
/// only converge through relay for at least one pair -- deterministically,
/// not merely "likely" (`inbound_limit_per_room = 4`: even accepting every
/// inbound dialer on top of its own 2 outbound picks, a device's own total
/// live sessions for the room can never exceed 4, one short of the 5 peers
/// it actually has -- see `ScopedSessionFanout::inbound_limit_per_room`'s
/// own doc for why the same shared count this bounds also covers a
/// device's own outbound sessions).
#[tokio::test(start_paused = true)]
async fn bounded_fanout_still_converges_a_message_to_every_member() {
    crate::scoped_room::test_support::bounded_session(converge_bounded_fanout()).await;
}

async fn converge_bounded_fanout() {
    let fanout = session_runtime::ScopedSessionFanout {
        outbound_target_per_room: 2,
        inbound_limit_per_room: 4,
    };

    let owner = TestAccount::create("s27-bounded-owner").await;
    let member_1 = TestAccount::create("s27-bounded-member-1").await;
    let member_2 = TestAccount::create("s27-bounded-member-2").await;
    let member_3 = TestAccount::create("s27-bounded-member-3").await;
    let member_4 = TestAccount::create("s27-bounded-member-4").await;
    let member_5 = TestAccount::create("s27-bounded-member-5").await;
    let members = [&member_1, &member_2, &member_3, &member_4, &member_5];

    let (room_id, channel_id) = join_space_with_members(&owner, &members, 1_000);

    // Authored before any session exists: this must still reach every
    // member entirely through each runtime's own ordinary catch-up sync,
    // never a manual import.
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "bounded fanout hello",
            5_000,
        )
        .expect("owner sends text");

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_1_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_1.app),
        member_1.identity,
        Arc::clone(&member_1.device),
        network.dialer(member_1.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_1.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_2_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_2.app),
        member_2.identity,
        Arc::clone(&member_2.device),
        network.dialer(member_2.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_2.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_3_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_3.app),
        member_3.identity,
        Arc::clone(&member_3.device),
        network.dialer(member_3.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_3.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_4_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_4.app),
        member_4.identity,
        Arc::clone(&member_4.device),
        network.dialer(member_4.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_4.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_5_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_5.app),
        member_5.identity,
        Arc::clone(&member_5.device),
        network.dialer(member_5.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_5.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );

    wait_for(|| {
        [&member_1, &member_2, &member_3, &member_4, &member_5]
            .iter()
            .all(|member| has_message_text(member, room_id, channel_id, "bounded fanout hello"))
    })
    .await;

    // By the time every member has the message, this graph has run many
    // reconcile passes -- exactly the point at which the outbound cap
    // invariant is worth checking: every runtime, for this room, must hold
    // at most its own configured `outbound_target_per_room` outbound
    // sessions, never more.
    for (label, runtime) in [
        ("owner", &owner_runtime),
        ("member_1", &member_1_runtime),
        ("member_2", &member_2_runtime),
        ("member_3", &member_3_runtime),
        ("member_4", &member_4_runtime),
        ("member_5", &member_5_runtime),
    ] {
        let outbound_count = runtime.outbound_session_count(room_id).await;
        assert!(
            outbound_count <= 2,
            "{label} holds {outbound_count} outbound sessions for the room, more than its own \
             outbound_target_per_room of 2"
        );
    }

    let _ = owner_runtime.shutdown().await;
    let _ = member_1_runtime.shutdown().await;
    let _ = member_2_runtime.shutdown().await;
    let _ = member_3_runtime.shutdown().await;
    let _ = member_4_runtime.shutdown().await;
    let _ = member_5_runtime.shutdown().await;
}

/// ADR 0055 plan slice S27, owner decision 24: a second dialer beyond a
/// room's `inbound_limit_per_room` is refused a typed `BUSY` close instead
/// of a sync session, and does not retry forever against the now-permanently-full
/// peer -- it still converges, through a *different* member. Three accounts:
/// `hub` (`inbound_limit_per_room = 1`, and, just as load-bearing,
/// `outbound_target_per_room = 0` -- purely passive, so it never dials
/// `member_b` itself; without this, `hub`'s own generous default outbound
/// budget would happily dial `member_b` directly, both defeating the point
/// of this test and making `member_b`'s own convergence route ambiguous),
/// `member_a` (dials `hub` first and keeps that one session alive for the
/// rest of the test, permanently occupying `hub`'s one slot) and `member_b`
/// (started only once `member_a`'s own session with `hub` is confirmed
/// live, so `member_b`'s own first attempt at `hub` is deterministically
/// refused, never a race). `member_b` also knows `member_a` as a fellow
/// Space member from the start (`join_space_with_members` registers every
/// pair's authority up front), so its own reconciliation loop has a real
/// second candidate to fall back to rather than only ever retrying `hub`.
#[tokio::test(start_paused = true)]
async fn busy_refused_member_still_converges_through_another_member() {
    let hub = TestAccount::create("s27-busy-hub").await;
    let member_a = TestAccount::create("s27-busy-member-a").await;
    let member_b = TestAccount::create("s27-busy-member-b").await;
    let member_a_account = member_a.account_id();

    let (room_id, channel_id) = join_space_with_members(&hub, &[&member_a, &member_b], 1_000);

    let network = MemoryNetwork::new();

    let hub_fanout = session_runtime::ScopedSessionFanout {
        outbound_target_per_room: 0,
        inbound_limit_per_room: 1,
    };
    let hub_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&hub.app),
        hub.identity,
        Arc::clone(&hub.device),
        network.dialer(hub.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(hub.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        hub_fanout,
    );
    let member_a_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member_a.app),
        member_a.identity,
        Arc::clone(&member_a.device),
        network.dialer(member_a.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_a.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // `member_a` occupies `hub`'s one inbound slot before `member_b` ever
    // starts -- see this test's own doc for why the order matters.
    wait_for_connected_peer(&hub_runtime, room_id, member_a_account).await;

    let member_b_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member_b.app),
        member_b.identity,
        Arc::clone(&member_b.device),
        network.dialer(member_b.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_b.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    hub.app
        .scoped_rooms()
        .send_text(
            &hub.device,
            room_id,
            channel_id,
            "relayed past a full hub",
            5_000,
        )
        .expect("hub sends text");

    // `member_b` can only ever receive this through `member_a`: `hub` stays
    // permanently full for the rest of the test, so this succeeding at all
    // already proves the relay path, not merely a slow direct dial.
    wait_for(|| has_message_text(&member_b, room_id, channel_id, "relayed past a full hub")).await;

    // `hub`'s own one slot is still held by `member_a`, never `member_b`:
    // the busy refusal never quietly let a later dialer displace the peer
    // already holding it.
    assert_eq!(
        hub_runtime.connected_peers(room_id).await,
        vec![member_a_account],
        "hub's one inbound slot must still be member_a's, never member_b's"
    );

    let _ = hub_runtime.shutdown().await;
    let _ = member_a_runtime.shutdown().await;
    let _ = member_b_runtime.shutdown().await;
}

/// ADR 0055 plan slice M11d: a device's own dials take a slot under owner
/// decision 24's cap on the sessions a room holds, the way an inbound
/// member's admission does. `twenty_member_space_converges_within_the_default_fanout`
/// once saw a device hold 16 live sessions: a reconcile pass dialed up to
/// its outbound target whatever the room held, so a device whose inbound
/// members filled the room while one of its own dials was down dialed back
/// over the cap. Here the owner may hold one session in the room but would
/// dial up to five: its first pass has two candidates, both reachable, and
/// before this slice dialed both. Each member only accepts, so every dial
/// is the owner's and is counted.
#[tokio::test(start_paused = true)]
async fn runtime_never_dials_past_its_room_session_cap() {
    let fanout = session_runtime::ScopedSessionFanout {
        outbound_target_per_room: 5,
        inbound_limit_per_room: 1,
    };
    let owner = TestAccount::create("m11d-cap-owner").await;
    let member_a = TestAccount::create("m11d-cap-member-a").await;
    let member_b = TestAccount::create("m11d-cap-member-b").await;
    let (room_id, _channel_id) =
        join_space_with_members(&owner, &[&member_a, &member_b], test_now_ms());

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    for member in [&member_a, &member_b] {
        let _acceptor = spawn_manual_acceptor(
            Arc::clone(&member.app),
            Arc::clone(&member.device),
            network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                as Arc<dyn ScopedListener>,
            Arc::clone(&dial_count),
        );
    }
    let owner_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );

    wait_for(|| dial_count.load(Ordering::SeqCst) >= 1).await;
    // Several reconcile passes, each of which would dial the other member
    // were its dials not held to the room's cap.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        1,
        "the owner dialed past its room's session cap of 1"
    );
    assert_eq!(
        owner_runtime.connected_peers(room_id).await.len(),
        1,
        "the owner holds more sessions in the room than its cap of 1"
    );

    let _ = owner_runtime.shutdown().await;
}

/// Polls until `runtime` reports a live session with `expected` in
/// `room_id` -- `connected_peers` is itself `async`, so this cannot reuse
/// the plain synchronous [`wait_for`] above; mirrors
/// `scoped_attachment_fetch_tests.rs`'s own `wait_for_connected_peer` for
/// the identical reason, adapted to this file's own paused-clock polling
/// shape (virtual-time sleeps, [`WAIT_FOR_HARD_BOUND`] of virtual time)
/// rather than that file's real-time one.
async fn wait_for_connected_peer(
    runtime: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    expected: AccountId,
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if runtime.connected_peers(room_id).await.contains(&expected) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "peer never connected within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// ADR 0055 plan slice S27c: a Space of 20 members (the owner plus 19),
/// each on its own runtime under owner decision 24's default fan-out, forms
/// a live session graph that reaches every member from the owner, and one
/// message the owner then sends reaches every member through it -- while no
/// device ever holds more than 5 sessions it dialed itself or more than 15
/// in total for the room. B1 found a 25-member Space never formed that
/// graph while scoped sessions held the legacy recovery budget: a device
/// served at most two member sessions and dialed one member at a time (see
/// `sync.rs`'s own "Inbound admission control" and `session_runtime.rs`'s
/// own "Reconnect discipline").
///
/// Only the owner's store admits every invite, acceptance and grant
/// ([`join_space_with_members`]), so each member starts out knowing only the
/// owner and the members that joined before it, and learns every other
/// sibling through its own runtime's sync. Arrival is a cheap point lookup
/// of the message's own operation in each member's store; decryption is
/// checked only once every member holds it.
#[tokio::test(start_paused = true)]
async fn twenty_member_space_converges_within_the_default_fanout() {
    crate::scoped_room::test_support::bounded_session(converge_twenty_members()).await;
}

async fn converge_twenty_members() {
    const MEMBERS: usize = 19;
    let owner = TestAccount::create("s27c-twenty-owner").await;
    let owner_account = owner.account_id();
    let mut members = Vec::with_capacity(MEMBERS);
    for index in 0..MEMBERS {
        members.push(TestAccount::create(&format!("s27c-twenty-member-{index}")).await);
    }
    let member_refs: Vec<&TestAccount> = members.iter().collect();
    let (room_id, channel_id) = join_space_with_members(&owner, &member_refs, test_now_ms());

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| {
            ScopedRoomSessionRuntime::spawn(
                Arc::clone(&account.app),
                account.identity,
                Arc::clone(&account.device),
                network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
                network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                    as Arc<dyn ScopedListener>,
            )
        })
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(&members)
        .map(TestAccount::account_id)
        .collect();

    settle_session_graph_within_default_fanout(&runtimes, &accounts, room_id).await;

    let text = "hello, twenty members";
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, text, test_now_ms())
        .expect("owner sends text");
    let owner_membership = governance::state(&owner.app, room_id)
        .expect("read the owner's governance")
        .channel_lane_basis(channel_id, owner_account)
        .expect("owner holds access to its own channel");
    let owner_lane = derive_room_scope_id(&authoring::writer_scope(
        room_id,
        channel_id,
        owner_account,
        owner_membership,
    ))
    .expect("derive the owner's writer lane scope id");
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let missing: Vec<usize> = members
            .iter()
            .enumerate()
            .filter(|(_, member)| {
                member
                    .app
                    .store()
                    .room_scoped_durable_operation(owner_lane, sent.operation_id)
                    .ok()
                    .flatten()
                    .is_none()
            })
            .map(|(index, _)| index)
            .collect();
        if missing.is_empty() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            let mut peers = Vec::with_capacity(runtimes.len());
            for runtime in &runtimes {
                peers.push(runtime.connected_peers(room_id).await.len());
            }
            panic!(
                "members {missing:?} never received the owner's message within \
                 {WAIT_FOR_HARD_BOUND:?}; live peers per runtime, owner first: {peers:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_for(|| {
        members
            .iter()
            .all(|member| has_message_text(member, room_id, channel_id, text))
    })
    .await;
    // Delivery took more reconcile passes: the graph must still reach
    // everyone, and every device must still be within bounds.
    settle_session_graph_within_default_fanout(&runtimes, &accounts, room_id).await;

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// Polls every runtime's own `connected_peers` for `room_id` until every
/// account in `accounts` is reachable from `accounts[0]` (the owner) over
/// the live session graph those answers describe -- an edge counts as soon
/// as either end reports it, since each side installs its own end of a
/// session independently -- bounded by [`WAIT_FOR_HARD_BOUND`] of virtual
/// time. `runtimes` is index-aligned with `accounts`. Every poll also
/// asserts owner decision 24's own bounds
/// ([`session_runtime::ScopedSessionFanout::default`]) on every device, so
/// one that overshoots them while the graph is still forming fails at once:
/// at most 5 live sessions it dialed itself and at most 15 in total.
/// Adapted from `b1_measurement_tests.rs`'s own `settle_session_topology`.
async fn settle_session_graph_within_default_fanout(
    runtimes: &[ScopedRoomSessionRuntime],
    accounts: &[AccountId],
    room_id: RoomId,
) {
    let fanout = session_runtime::ScopedSessionFanout::default();
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let mut adjacency: BTreeMap<AccountId, BTreeSet<AccountId>> = BTreeMap::new();
        for (runtime, &account) in runtimes.iter().zip(accounts) {
            let peers = runtime.connected_peers(room_id).await;
            let outbound = runtime.outbound_session_count(room_id).await;
            assert!(
                outbound <= fanout.outbound_target_per_room,
                "{account:?} dialed {outbound} of its live sessions for the room, more than \
                 decision 24's {}",
                fanout.outbound_target_per_room
            );
            assert!(
                peers.len() <= fanout.inbound_limit_per_room,
                "{account:?} holds {} live sessions for the room, more than decision 24's {}",
                peers.len(),
                fanout.inbound_limit_per_room
            );
            for peer in peers {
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
        if tokio::time::Instant::now() >= deadline {
            let degrees: Vec<(usize, bool)> = accounts
                .iter()
                .map(|account| {
                    (
                        adjacency.get(account).map_or(0, BTreeSet::len),
                        reached.contains(account),
                    )
                })
                .collect();
            panic!(
                "the live session graph reached only {} of {} accounts within \
                 {WAIT_FOR_HARD_BOUND:?}; (live peers, reached) per account, owner first: \
                 {degrees:?}",
                reached.len(),
                accounts.len()
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The account id `seed` fills, for the cover and rotation tests below,
/// which weigh sessions without opening any.
fn account(seed: u8) -> AccountId {
    AccountId::from_bytes([seed; 32])
}

/// ADR 0055 plan slice M11f: the private-channel cover dials only fellow
/// readers of a channel still short of its two sessions, a member before
/// the owner, who reads every channel, and the one covering the most short
/// channels first; nobody once every channel holds its two.
#[tokio::test(start_paused = true)]
async fn private_channel_cover_dials_fellow_readers_before_the_owner() {
    let owner = account(1);
    let (x, y, z) = (account(2), account(3), account(4));
    let cover = session_runtime::PrivateChannelCover::new(
        vec![BTreeSet::from([owner, x]), BTreeSet::from([owner, y])],
        BTreeSet::from([owner]),
    );
    let dials = cover.dials(&BTreeSet::new(), &[owner, x, y, z], |_| None);
    assert_eq!(dials.len(), 3, "one dial per missing reader: {dials:?}");
    assert_eq!(
        BTreeSet::from([dials[0], dials[1]]),
        BTreeSet::from([x, y]),
        "the members come first: {dials:?}"
    );
    assert_eq!(dials[2], owner, "the owner covers what is left: {dials:?}");
    assert!(
        cover
            .dials(&BTreeSet::from([owner, x, y]), &[z], |_| None)
            .is_empty(),
        "a covered channel dials nobody"
    );

    let wide = session_runtime::PrivateChannelCover::new(
        vec![BTreeSet::from([x, y]), BTreeSet::from([x, z])],
        BTreeSet::new(),
    );
    assert_eq!(
        wide.dials(&BTreeSet::from([y]), &[z, x], |_| None),
        vec![x, z],
        "the reader of both short channels goes first"
    );
}

/// B8: the rotation period doubles with each quiet rotation, from a minute
/// up to 32 minutes and no further, its jitter on top.
#[test]
fn rotation_backs_off_while_quiet() {
    let minute = Duration::from_secs(60);
    for (quiet, period) in [(0, 1), (1, 2), (2, 4), (5, 32), (9, 32)] {
        let delay = session_runtime::rotation_delay(quiet);
        assert!(delay >= minute * period, "{quiet}: {delay:?}");
        assert!(
            delay <= minute * period + Duration::from_secs(30),
            "{quiet}: {delay:?}"
        );
    }
}

/// B8/F7: real traffic in a Space resets the quiet rotation count, and a
/// rotation scheduled far out is brought back to one short period.
#[test]
fn rotation_quiet_starts_over_on_traffic() {
    let mut quiet = 4;
    let mut due = Some(tokio::time::Instant::now() + Duration::from_secs(3_600));
    session_runtime::note_rotation_traffic(&mut quiet, &mut due);
    assert_eq!(quiet, 0);
    let due = due.expect("a scheduled rotation stays scheduled");
    assert!(
        due <= tokio::time::Instant::now() + Duration::from_secs(90),
        "the rotation was left far out: {due:?}"
    );
}

/// ADR 0055 plan slice M11h: rotation closes the oldest outbound session no
/// private channel's cover needs, never one that would take a channel below
/// its two sessions -- none at all when every outbound session is needed --
/// and nothing in a room holding fewer than three sessions or whose outbound
/// dials are not all in use.
#[tokio::test(start_paused = true)]
async fn rotation_keeps_private_channel_cover_and_spares_small_rooms() {
    let (a, b, c, d, e) = (account(1), account(2), account(3), account(4), account(5));
    let start = tokio::time::Instant::now();
    let session = |peer, outbound, order: u64| session_runtime::RoomSession {
        peer,
        outbound,
        established: start + Duration::from_secs(order),
    };
    // `d` is the oldest session, but inbound; `a` is the oldest outbound.
    let sessions = [
        session(d, false, 0),
        session(a, true, 1),
        session(b, true, 2),
        session(c, true, 3),
    ];
    let uncovered = session_runtime::PrivateChannelCover::default();
    assert_eq!(
        session_runtime::rotation_victim(&uncovered, &sessions, 3, 3),
        Some(a),
        "the oldest outbound session rotates"
    );

    let covered =
        session_runtime::PrivateChannelCover::new(vec![BTreeSet::from([a, b])], BTreeSet::new());
    assert_eq!(
        session_runtime::rotation_victim(&covered, &sessions, 3, 3),
        Some(c),
        "a session the private channel's cover needs never rotates"
    );

    let fully_covered = session_runtime::PrivateChannelCover::new(
        vec![BTreeSet::from([a, b]), BTreeSet::from([c, e])],
        BTreeSet::new(),
    );
    assert_eq!(
        session_runtime::rotation_victim(&fully_covered, &sessions, 3, 3),
        None,
        "every outbound session is needed"
    );

    assert_eq!(
        session_runtime::rotation_victim(&uncovered, &sessions[1..3], 2, 2),
        None,
        "a room holding two sessions rotates none"
    );
    assert_eq!(
        session_runtime::rotation_victim(&uncovered, &sessions, 3, 5),
        None,
        "a room with outbound dials to spare rotates none"
    );
}

fn slot_device(marker: u8) -> hub_core::ids::DeviceId {
    hub_core::ids::DeviceId::from_bytes([marker; 32])
}

/// ADR 0055 plan slice S37d, SW-18: a member account takes one place in a
/// room's cap however many of its devices hold sessions; its devices past
/// two fill the room's spare places, so a third device of a member is no
/// longer refused while the room has room, and the account count still
/// bounds the room.
#[test]
fn a_members_extra_devices_fill_spare_places_and_its_account_takes_one_place() {
    use session_runtime::{InboundSlot, Refusal, RoomSessionSlots, SessionPeer};

    let room_id = RoomId::from_bytes([0x41; 32]);
    let crowded = (
        room_id,
        SessionPeer::Member(AccountId::from_bytes([0x42; 32])),
    );
    let slots = Arc::new(Mutex::new(RoomSessionSlots::default()));
    let limit = 3;

    let mut admitted = Vec::new();
    for marker in 1..=4 {
        let (slot, evict) =
            InboundSlot::admit(&slots, crowded, slot_device(marker), limit, 0, |_| false)
                .expect("every device of the account fits while the room has room");
        assert_eq!(evict, None);
        admitted.push(slot);
    }
    for marker in [0x43, 0x44] {
        let other = (
            room_id,
            SessionPeer::Member(AccountId::from_bytes([marker; 32])),
        );
        let (slot, _) = InboundSlot::admit(&slots, other, slot_device(marker), limit, 0, |_| false)
            .expect("another member still gets a place");
        admitted.push(slot);
    }
    let late = (
        room_id,
        SessionPeer::Member(AccountId::from_bytes([0x45; 32])),
    );
    assert_eq!(
        InboundSlot::admit(&slots, late, slot_device(0x45), limit, 0, |_| false).err(),
        Some(Refusal::Accounts),
        "three accounts fill a cap of three"
    );
    drop(admitted);
    assert!(
        InboundSlot::admit(&slots, late, slot_device(0x45), limit, 0, |_| false).is_ok(),
        "a dropped admission frees its place"
    );
}

/// NW-2: fifteen member accounts dialing in (Sybils, possibly) never take the places this
/// device's own dials need: inbound members stop short of the cap by the outbound target, so
/// the device still dials members it chose itself.
#[test]
fn inbound_members_never_take_the_places_this_devices_own_dials_need() {
    use session_runtime::{InboundSlot, RoomSessionSlots, SessionPeer};

    let room_id = RoomId::from_bytes([0x79; 32]);
    let slots = Arc::new(Mutex::new(RoomSessionSlots::default()));
    let limit = 15;
    let held: Vec<_> = (1..=15_u8)
        .filter_map(|marker| {
            let key = (
                room_id,
                SessionPeer::Member(AccountId::from_bytes([marker; 32])),
            );
            InboundSlot::admit(&slots, key, slot_device(marker), limit, 5, |_| false).ok()
        })
        .collect();
    let honest: Vec<_> = (0x40..0x45_u8)
        .map(|marker| {
            (
                room_id,
                SessionPeer::Member(AccountId::from_bytes([marker; 32])),
            )
        })
        .collect();
    let dialed = slots.lock().unwrap().take_dial_slots(honest.clone(), limit);
    assert_eq!(
        dialed, honest,
        "the device still dials the members of its own choice"
    );
    drop(held);
}

/// SW-18: a device that already holds a place -- a reconnect while its old
/// session has not ended, a double dial -- is admitted however full the
/// room is: one place per peer device.
#[test]
fn a_device_holding_a_place_is_admitted_again_in_a_full_room() {
    use session_runtime::{InboundSlot, Refusal, RoomSessionSlots, SessionPeer};

    let room_id = RoomId::from_bytes([0x51; 32]);
    let member = (
        room_id,
        SessionPeer::Member(AccountId::from_bytes([0x52; 32])),
    );
    let slots = Arc::new(Mutex::new(RoomSessionSlots::default()));
    let limit = 1;
    let first =
        InboundSlot::admit(&slots, member, slot_device(1), limit, 0, |_| false).expect("first");
    let second =
        InboundSlot::admit(&slots, member, slot_device(2), limit, 0, |_| false).expect("second");
    assert_eq!(
        InboundSlot::admit(&slots, member, slot_device(3), limit, 0, |_| false).err(),
        Some(Refusal::ExtraDevice),
        "a cap of one account holds two of its devices"
    );
    let again = InboundSlot::admit(&slots, member, slot_device(1), limit, 0, |_| false)
        .expect("the first device reconnects into its own place");
    assert_eq!(again.1, None);
    drop((first, second, again));
}

/// SW-18: a full room gives an extra device's place -- a live session past
/// the two an account is sure of, of the account holding the most -- to a
/// device of an account holding fewer than two, never to another extra
/// device; each place given away goes to one admission alone; and a sibling
/// of the local account is never refused.
#[test]
fn a_full_room_gives_an_extra_devices_place_to_a_member_holding_fewer() {
    use session_runtime::{InboundSlot, Refusal, RoomSessionSlots, SessionPeer};

    let room_id = RoomId::from_bytes([0x61; 32]);
    let crowded = SessionPeer::Member(AccountId::from_bytes([0x62; 32]));
    let slots = Arc::new(Mutex::new(RoomSessionSlots::default()));
    let limit = 3;
    {
        let mut guard = slots.lock().unwrap();
        for marker in 1..=5 {
            guard.track_for_test((room_id, crowded, slot_device(marker)), Default::default());
        }
    }
    let second = (
        room_id,
        SessionPeer::Member(AccountId::from_bytes([0x63; 32])),
    );
    let (_second, evict) =
        InboundSlot::admit(&slots, second, slot_device(0x63), limit, 0, |_| false).unwrap();
    assert_eq!(evict, None, "six devices fill a cap of three accounts");

    let newcomer = (
        room_id,
        SessionPeer::Member(AccountId::from_bytes([0x64; 32])),
    );
    let (_newcomer, evict) =
        InboundSlot::admit(&slots, newcomer, slot_device(0x64), limit, 0, |_| false)
            .expect("a new account's device takes an extra device's place");
    assert_eq!(evict, Some((room_id, crowded, slot_device(5))));
    let (_second_again, evict) =
        InboundSlot::admit(&slots, second, slot_device(0x65), limit, 0, |_| false)
            .expect("an account's second device takes an extra device's place");
    assert_eq!(
        evict,
        Some((room_id, crowded, slot_device(4))),
        "a place already given away is never given twice"
    );
    assert_eq!(
        InboundSlot::admit(&slots, (room_id, crowded), slot_device(6), limit, 0, |_| {
            false
        })
        .err(),
        Some(Refusal::ExtraDevice),
        "an extra device never takes another's place"
    );
    let sibling = (room_id, SessionPeer::Sibling(slot_device(0x66)));
    assert!(
        InboundSlot::admit(&slots, sibling, slot_device(0x66), limit, 0, |_| false).is_ok(),
        "a sibling is never refused"
    );
}

/// SW-18: an extra device's session busy with content keeps its place in a
/// full room until that transfer ends or passes its own deadline -- one
/// serving its peer a transfer (a granted permit's
/// [`super::sync::ServingWindow`]) or one this device fetches content over
/// (the run loop's service demand). Another extra device gives way, or the
/// newcomer is refused.
#[tokio::test(start_paused = true)]
async fn a_full_room_never_takes_the_place_of_a_session_busy_with_content() {
    use session_runtime::{InboundSlot, Refusal, RoomSessionSlots, SessionPeer};

    let room_id = RoomId::from_bytes([0x71; 32]);
    let crowded = SessionPeer::Member(AccountId::from_bytes([0x72; 32]));
    let slots = Arc::new(Mutex::new(RoomSessionSlots::default()));
    let limit = 2;
    let serving = super::sync::ServingWindow::default();
    {
        let mut guard = slots.lock().unwrap();
        for marker in 1..=3 {
            guard.track_for_test((room_id, crowded, slot_device(marker)), Default::default());
        }
        guard.track_for_test((room_id, crowded, slot_device(4)), serving.clone());
    }
    serving.note_grant(tokio::time::Instant::now());
    let newcomer = (
        room_id,
        SessionPeer::Member(AccountId::from_bytes([0x73; 32])),
    );

    let (admitted, evict) =
        InboundSlot::admit(&slots, newcomer, slot_device(0x73), limit, 0, |_| false)
            .expect("an extra device serving nothing gives way");
    assert_eq!(
        evict,
        Some((room_id, crowded, slot_device(3))),
        "the session serving its peer a transfer keeps its place"
    );
    drop(admitted);

    assert_eq!(
        InboundSlot::admit(&slots, newcomer, slot_device(0x73), limit, 0, |slot| {
            (slot.0, slot.1) == (room_id, crowded)
        })
        .err(),
        Some(Refusal::InUse),
        "no session of an account this device fetches content from gives way"
    );

    tokio::time::advance(super::sync::SCOPED_SYNC_SERVING_HOLD).await;
    let (_admitted, evict) =
        InboundSlot::admit(&slots, newcomer, slot_device(0x73), limit, 0, |_| false)
            .expect("an extra device gives way");
    assert_eq!(
        evict,
        Some((room_id, crowded, slot_device(4))),
        "a transfer past its own deadline holds its session no longer"
    );
}

/// SW-18: granted permits keep a session in use for one bounded run. A peer
/// asking a permit every thirty seconds cannot hold its session out of the
/// budget and eviction forever: past the run's ceiling its grants keep the
/// session in use no longer, until it has been out of use for a whole hold.
#[tokio::test(start_paused = true)]
async fn repeated_permits_cannot_keep_a_session_in_use_forever() {
    use super::sync::{SCOPED_SYNC_SERVING_HOLD, SCOPED_SYNC_SERVING_RUN, ServingWindow};

    let serving = ServingWindow::default();
    let start = tokio::time::Instant::now();
    let ceiling = start + SCOPED_SYNC_SERVING_RUN;
    let mut now = start;
    while now < ceiling {
        serving.note_grant(now);
        assert!(serving.in_use(now), "a running transfer keeps its session");
        now += Duration::from_secs(30);
    }
    serving.note_grant(ceiling);
    assert!(
        !serving.in_use(ceiling),
        "a grant past the run's ceiling keeps the session in use no longer"
    );
    let rested = ceiling + SCOPED_SYNC_SERVING_HOLD;
    serving.note_grant(rested - Duration::from_millis(1));
    assert!(!serving.in_use(rested - Duration::from_millis(1)));
    serving.note_grant(rested);
    assert!(
        serving.in_use(rested),
        "after a whole hold out of use a new run starts"
    );
}

/// SW-18: a session established less than the eviction grace ago keeps its
/// place in a full room. Any inbound member device -- a short-lived visitor
/// too -- may claim an extra device's place; without the grace the extra
/// device that reconnected once one visitor left would give way to the next
/// at once, one session churned per visit. An older extra device gives way
/// instead, or the newcomer waits.
#[tokio::test(start_paused = true)]
async fn a_full_room_never_takes_the_place_of_a_session_just_established() {
    use session_runtime::{InboundSlot, Refusal, RoomSessionSlots, SessionPeer};

    let room_id = RoomId::from_bytes([0x81; 32]);
    let crowded = SessionPeer::Member(AccountId::from_bytes([0x82; 32]));
    let slots = Arc::new(Mutex::new(RoomSessionSlots::default()));
    let limit = 2;
    let start = tokio::time::Instant::now();
    {
        let mut guard = slots.lock().unwrap();
        for marker in 1..=4 {
            let slot = (room_id, crowded, slot_device(marker));
            guard.track_for_test(slot, Default::default());
            guard.note_established_for_test(slot, start);
        }
    }
    let newcomer = (
        room_id,
        SessionPeer::Member(AccountId::from_bytes([0x83; 32])),
    );
    assert_eq!(
        InboundSlot::admit(&slots, newcomer, slot_device(0x83), limit, 0, |_| false).err(),
        Some(Refusal::InUse),
        "no extra device that has only just connected gives way"
    );

    slots.lock().unwrap().note_established_for_test(
        (room_id, crowded, slot_device(2)),
        start - Duration::from_secs(60),
    );
    let (admitted, evict) =
        InboundSlot::admit(&slots, newcomer, slot_device(0x83), limit, 0, |_| false)
            .expect("an extra device connected for long enough gives way");
    assert_eq!(evict, Some((room_id, crowded, slot_device(2))));
    drop(admitted);

    tokio::time::advance(Duration::from_secs(30)).await;
    let (_admitted, evict) =
        InboundSlot::admit(&slots, newcomer, slot_device(0x83), limit, 0, |_| false)
            .expect("past the grace every extra device may give way");
    assert_eq!(evict, Some((room_id, crowded, slot_device(4))));
}

/// Polls until `runtime` reports no live session with `peer` in `room_id`,
/// the mirror image of [`wait_for_connected_peer`].
async fn wait_for_no_session_with(
    runtime: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    peer: AccountId,
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if !runtime.connected_peers(room_id).await.contains(&peer) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the session never ended within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whether `account` may write in `channel_id` of `room_id` by its own
/// state: it knows the channel and its access to it.
fn can_write(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: hub_core::ids::RoomChannelId,
) -> bool {
    let Ok(state) = governance::state(&account.app, room_id) else {
        return false;
    };
    state
        .channel_lane_basis(channel_id, account.account_id())
        .is_some()
}

/// Plan slice S40: a device of an account the local account blocked is
/// never dialed -- not by any reconcile pass, nor by a targeted dial -- and
/// its own handshake is refused `UNAUTHORIZED` at the step, and with the
/// close, a stranger to the Space gets.
#[tokio::test(start_paused = true)]
async fn a_blocked_members_device_is_never_dialed_and_its_dial_is_refused() {
    let owner = TestAccount::create("s40-refuse-owner").await;
    let member = TestAccount::create("s40-refuse-member").await;
    let member_account = member.account_id();
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    blocks::set_blocked_for_test(&owner.app, &[member_account]);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // Ten reconcile passes, each of which would dial the member unblocked.
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(
        !owner_runtime
            .ensure_session_with(room_id, member_account)
            .await,
        "a targeted dial reached a blocked member"
    );
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        0,
        "the owner dialed a member it blocked"
    );

    let remote = endpoint_addr_from_id(owner.endpoint_id()).expect("a valid endpoint id");
    let link = network
        .dialer(member.endpoint_id())
        .dial(remote, ROOM_SCOPED_SESSION_ALPN)
        .await
        .expect("the member dials the owner");
    let refused =
        scoped_session_initiate(&member.app, link, room_id, &member.device, test_now_ms()).await;
    let error = refused.err();
    assert!(
        matches!(
            error,
            Some(ScopedSessionError::ClosedByPeer {
                code,
                retry_after_ms: None,
            }) if code == RoomScopedCloseCode::UNAUTHORIZED.code()
        ),
        "expected the handshake refusal a stranger gets, got {error:?}"
    );
    assert!(owner_runtime.connected_peers(room_id).await.is_empty());

    let _ = owner_runtime.shutdown().await;
}

/// Plan slice S40: a block that lands ends the live session with the
/// blocked member's device at once, and neither side gets one back while it
/// stands -- the member's redial is refused -- and an unblock lets the next
/// pass dial the member again.
#[tokio::test(start_paused = true)]
async fn a_block_ends_the_live_session_and_an_unblock_restores_it() {
    let owner = TestAccount::create("s40-live-owner").await;
    let member = TestAccount::create("s40-live-member").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let (room_id, _) = join_space(&owner, &member, test_now_ms());

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    wait_for_connected_peer(&owner_runtime, room_id, member_account).await;

    blocks::set_blocked_for_test(&owner.app, &[member_account]);
    wait_for_no_session_with(&owner_runtime, room_id, member_account).await;
    // Past the member's redial, which the owner refuses, and many passes.
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(
        !owner_runtime
            .connected_peers(room_id)
            .await
            .contains(&member_account),
        "the owner holds a session with a member it blocked"
    );
    assert!(
        !member_runtime
            .connected_peers(room_id)
            .await
            .contains(&owner_account),
        "the blocked member holds a session with the owner"
    );

    blocks::set_blocked_for_test(&owner.app, &[]);
    wait_for_connected_peer(&owner_runtime, room_id, member_account).await;

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// Plan slice S40: a block is local, so a Space converges around it -- a
/// message the blocked member writes reaches the member that blocked it
/// through the owner, and the other way round -- while the two hold no
/// session with each other.
#[tokio::test(start_paused = true)]
async fn a_space_still_converges_around_a_blocked_member() {
    let owner = TestAccount::create("s40-converge-owner").await;
    let blocker = TestAccount::create("s40-converge-blocker").await;
    let blocked = TestAccount::create("s40-converge-blocked").await;
    let blocked_account = blocked.account_id();
    let (room_id, channel_id) = join_space_with_members(&owner, &[&blocker, &blocked], 1_000);
    blocks::set_blocked_for_test(&blocker.app, &[blocked_account]);

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = [&owner, &blocker, &blocked]
        .into_iter()
        .map(|account| {
            ScopedRoomSessionRuntime::spawn(
                Arc::clone(&account.app),
                account.identity,
                Arc::clone(&account.device),
                network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
                network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                    as Arc<dyn ScopedListener>,
            )
        })
        .collect();

    for (author, text, at_ms) in [
        (&blocked, "from the blocked member", 5_000),
        (&blocker, "from the blocker", 5_100),
    ] {
        wait_for(|| can_write(author, room_id, channel_id)).await;
        let rooms = author.app.scoped_rooms();
        rooms
            .ensure_writer_lane(&author.device, room_id, channel_id, at_ms)
            .expect("open the author's writer lane");
        rooms
            .send_text(&author.device, room_id, channel_id, text, at_ms + 10)
            .expect("send a message");
    }
    wait_for(|| has_message_text(&blocker, room_id, channel_id, "from the blocked member")).await;
    wait_for(|| has_message_text(&blocked, room_id, channel_id, "from the blocker")).await;
    assert!(
        !runtimes[1]
            .connected_peers(room_id)
            .await
            .contains(&blocked_account),
        "the blocker holds a session with the member it blocked"
    );

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// Plan slice S40: an invite whose issuer the invitee blocked is refused
/// before anything is dialed.
#[tokio::test(start_paused = true)]
async fn an_invite_from_a_blocked_issuer_is_refused_before_any_dial() {
    let owner = TestAccount::create("s40-invite-owner").await;
    let invitee = TestAccount::create("s40-invite-invitee").await;
    let (_room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee.account_id(), test_now_ms());

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&owner.app),
        Arc::clone(&owner.device),
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    blocks::set_blocked_for_test(&invitee.app, &[owner.account_id()]);

    let error = invitee_runtime
        .redeem_invite(ticket)
        .await
        .expect_err("redeeming a blocked issuer's invite must fail");
    assert!(
        matches!(error, ScopedInviteRedemptionError::IssuerBlocked),
        "expected IssuerBlocked, got {error:?}"
    );
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        0,
        "the blocked issuer was dialed"
    );

    let _ = invitee_runtime.shutdown().await;
}

/// Plan slice S40: an issuer that blocked the invitee refuses its join
/// exchange right after the handshake, and never admits it.
#[tokio::test(start_paused = true)]
async fn an_issuer_that_blocked_the_invitee_refuses_its_join() {
    let owner = TestAccount::create("s40-joiner-owner").await;
    let invitee = TestAccount::create("s40-joiner-invitee").await;
    let invitee_account = invitee.account_id();
    let (room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, test_now_ms());
    blocks::set_blocked_for_test(&owner.app, &[invitee_account]);

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let redeemed = invitee_runtime.redeem_invite(ticket).await;
    assert!(
        redeemed.is_err(),
        "a blocked joiner's redemption succeeded: {redeemed:?}"
    );
    let owner_state =
        governance::state(&owner.app, room_id).expect("the owner reads its Space's governance");
    assert!(
        !owner_state.is_member(invitee_account),
        "the owner admitted a joiner it blocked"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = invitee_runtime.shutdown().await;
}

/// SYNC-ROBUST: a listener that counts every link it accepts, so a test can
/// tell which side of a pair dialed.
struct CountingListener {
    inner: Arc<dyn ScopedListener>,
    accepted: Arc<AtomicUsize>,
}

impl ScopedListener for CountingListener {
    fn accept(&self) -> ScopedLinkFuture<'_, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async move {
            let link = self.inner.accept().await?;
            self.accepted.fetch_add(1, Ordering::SeqCst);
            Ok(link)
        })
    }
}

/// SYNC-ROBUST: a dialer that counts every dial it is asked for, whether or
/// not anything answers.
struct CountingDialer {
    inner: Arc<dyn ScopedDialer>,
    dials: Arc<AtomicUsize>,
}

impl ScopedDialer for CountingDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        self.inner.dial(remote, alpn)
    }
}

/// A dialer whose first dial never answers, as one to an endpoint nothing
/// listens at does; every later dial goes through `inner`. An attempt tries a
/// peer's endpoints in a random order, so which endpoint that first dial names
/// is left to chance -- the attempt that makes it is held up all the same.
struct HangFirstDialer {
    inner: Arc<dyn ScopedDialer>,
    dials: AtomicUsize,
}

impl ScopedDialer for HangFirstDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        if self.dials.fetch_add(1, Ordering::SeqCst) == 0 {
            let never = std::future::pending::<Result<Arc<dyn ScopedLink>, ScopedLinkError>>();
            return Box::pin(never);
        }
        self.inner.dial(remote, alpn)
    }
}

/// `account`'s own runtime over `network`, dialing through `dialer`, with a
/// listener that counts what it accepts in `accepted`.
fn counted_runtime(
    network: &MemoryNetwork,
    account: &TestAccount,
    dialer: Arc<dyn ScopedDialer>,
    accepted: &Arc<AtomicUsize>,
) -> ScopedRoomSessionRuntime {
    let listener = CountingListener {
        inner: network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
            as Arc<dyn ScopedListener>,
        accepted: Arc::clone(accepted),
    };
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        dialer,
        Arc::new(listener) as Arc<dyn ScopedListener>,
    )
}

/// SYNC-ROBUST (research recommendation 3): the node's dial budget holds at
/// most three dials at once, spends a burst of its outbound target, then
/// refills one dial a second, never banking more than the burst; a room new
/// to it brings its own burst, and an attempt dialing past its hold -- most
/// likely an unreachable peer -- no longer holds a dial.
#[tokio::test(start_paused = true)]
async fn dial_budget_holds_three_dials_at_once_and_refills_one_a_second() {
    let start = tokio::time::Instant::now();
    let mut budget = session_runtime::DialBudget::new(5, start);
    for in_flight in 0..3 {
        assert!(
            budget.take(start, in_flight),
            "dial {in_flight} of the burst"
        );
    }
    assert!(!budget.take(start, 3), "a fourth dial at once");
    assert!(budget.take(start, 0), "the burst's fourth dial");
    assert!(budget.take(start, 0), "the burst's fifth dial");
    assert!(!budget.take(start, 0), "the burst is spent");
    assert!(!budget.take(start + Duration::from_millis(999), 0));
    let refilled = start + Duration::from_secs(1);
    assert!(budget.take(refilled, 0), "one dial a second");
    assert!(!budget.take(refilled, 0));
    let idle = refilled + Duration::from_secs(60);
    for dial in 0..5 {
        assert!(budget.take(idle, 0), "the refilled burst's dial {dial}");
    }
    assert!(
        !budget.take(idle, 0),
        "the bucket banks no more than its burst"
    );
    budget.fit(10);
    for dial in 0..5 {
        assert!(budget.take(idle, 0), "the second room's dial {dial}");
    }
    assert!(!budget.take(idle, 0), "both rooms' bursts are spent");
    let started = [idle, idle, idle - Duration::from_secs(5)];
    assert_eq!(
        session_runtime::holding_dials(idle, &started),
        2,
        "an attempt past its hold holds no dial"
    );
}

/// SYNC-ROBUST (research recommendation 3): however many members a device
/// cannot reach, it dials them within its dial budget -- a burst of its
/// outbound target, then about one a second -- where each reconcile pass
/// used to dial up to its whole outbound target again, every second. Eight
/// members, none of them listening, and ten seconds of passes.
#[tokio::test(start_paused = true)]
async fn dials_stay_within_the_node_budget() {
    const MEMBERS: usize = 8;
    const WATCHED: Duration = Duration::from_secs(10);
    let owner = TestAccount::create("sr-a2-budget-owner").await;
    let mut members = Vec::with_capacity(MEMBERS);
    for index in 0..MEMBERS {
        members.push(TestAccount::create(&format!("sr-a2-budget-member-{index}")).await);
    }
    let member_refs: Vec<&TestAccount> = members.iter().collect();
    let _ = join_space_with_members(&owner, &member_refs, test_now_ms());

    let network = MemoryNetwork::new();
    let dials = Arc::new(AtomicUsize::new(0));
    let dialer = CountingDialer {
        inner: network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        dials: Arc::clone(&dials),
    };
    let accepted = Arc::new(AtomicUsize::new(0));
    let owner_runtime = counted_runtime(&network, &owner, Arc::new(dialer), &accepted);

    tokio::time::sleep(WATCHED).await;
    let dialed = dials.load(Ordering::SeqCst);
    let target = session_runtime::ScopedSessionFanout::default().outbound_target_per_room;
    // The burst, one token a second, and one for the pass at the window's
    // edge.
    let budget = target + usize::try_from(WATCHED.as_secs()).expect("a small count") + 1;
    assert!(
        dialed >= target,
        "the owner dialed its unreachable members only {dialed} times"
    );
    assert!(
        dialed <= budget,
        "the owner dialed {dialed} times in {WATCHED:?}, past its budget of {budget}"
    );

    let _ = owner_runtime.shutdown().await;
}

/// SYNC-ROBUST (research recommendation 3): a peer that cannot be reached is
/// redialed with exponential backoff and full jitter -- about eight dials in
/// two minutes -- where the old fixed schedule redialed it every second or
/// so, some seventy times.
#[tokio::test(start_paused = true)]
async fn an_unreachable_peer_is_redialed_with_growing_backoff() {
    const WATCHED: Duration = Duration::from_secs(120);
    let owner = TestAccount::create("sr-a2-backoff-owner").await;
    let member = TestAccount::create("sr-a2-backoff-member").await;
    let _ = join_space(&owner, &member, test_now_ms());

    let network = MemoryNetwork::new();
    let dials = Arc::new(AtomicUsize::new(0));
    let dialer = CountingDialer {
        inner: network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        dials: Arc::clone(&dials),
    };
    let accepted = Arc::new(AtomicUsize::new(0));
    let owner_runtime = counted_runtime(&network, &owner, Arc::new(dialer), &accepted);

    tokio::time::sleep(WATCHED).await;
    let dialed = dials.load(Ordering::SeqCst);
    assert!(
        dialed >= 3,
        "the owner stopped redialing after {dialed} dials"
    );
    assert!(
        dialed <= 16,
        "the owner redialed an unreachable peer {dialed} times in {WATCHED:?}"
    );

    let _ = owner_runtime.shutdown().await;
}

/// A peer with two active devices, the first dial an attempt makes never
/// answering: the attempt's twenty seconds are not used up on it. An endpoint
/// that is not an attempt's last is capped at five, so the attempt goes on to
/// the other device and the session forms well inside the deadline -- where
/// an attempt without the cap hangs on that dial for all twenty. The second
/// device is authorized in the member's governance alone, at a valid
/// endpoint nothing listens at, and the attempt shuffles its two endpoints:
/// whichever order it takes, the hung dial costs the cap and the session
/// forms through the device that answers, in that attempt or the retry.
#[tokio::test(start_paused = true)]
#[ignore = "fixture: authorize_new_device does not yet make the second device active in the owner's view"]
async fn an_unreachable_first_endpoint_does_not_eat_the_peers_dial_deadline() {
    /// Past a cap and a retry, well short of the twenty seconds a hung dial
    /// burns.
    const ESTABLISHED_WITHIN: Duration = Duration::from_secs(15);
    let owner = TestAccount::create("n7-cap-owner").await;
    let member = TestAccount::create("n7-cap-member").await;
    let second = iroh::SecretKey::from_bytes(&[0x5a; 32]).public();
    authorize_new_device(&member, IrohEndpointId::from_bytes(*second.as_bytes()));
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    let endpoints = owner
        .app
        .scoped_rooms()
        .peer_active_endpoint_ids(room_id, member.account_id())
        .expect("the owner reads the member's devices");
    assert_eq!(endpoints.len(), 2, "the member has two active devices");

    let network = MemoryNetwork::new();
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::new(AtomicUsize::new(0)),
    );
    let dialer = HangFirstDialer {
        inner: network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        dials: AtomicUsize::new(0),
    };
    let accepted = Arc::new(AtomicUsize::new(0));
    let owner_runtime = counted_runtime(&network, &owner, Arc::new(dialer), &accepted);

    tokio::time::timeout(
        ESTABLISHED_WITHIN,
        wait_for_connected_peer(&owner_runtime, room_id, member.account_id()),
    )
    .await
    .expect("the owner never reached the member through its other device in time");

    let _ = owner_runtime.shutdown().await;
}

/// SYNC-ROBUST (research recommendation 3): one session per pair, and after
/// a drop only the side whose dial wins the pair -- the lower account id --
/// redials at once; the other waits, so the two do not dial each other
/// again. Both run full runtimes, each wanting an outbound session with the
/// other; every link each accepts is counted.
#[tokio::test(start_paused = true)]
async fn a_dropped_session_is_redialed_first_by_the_side_whose_dial_wins() {
    let owner = TestAccount::create("sr-a2-redial-owner").await;
    let member = TestAccount::create("sr-a2-redial-member").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let (room_id, _) = join_space(&owner, &member, test_now_ms());

    let network = MemoryNetwork::new();
    let owner_accepted = Arc::new(AtomicUsize::new(0));
    let member_accepted = Arc::new(AtomicUsize::new(0));
    let owner_dialer = network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>;
    let owner_runtime = counted_runtime(&network, &owner, owner_dialer, &owner_accepted);
    let member_dialer = network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>;
    let member_runtime = counted_runtime(&network, &member, member_dialer, &member_accepted);
    wait_for_connected_peer(&owner_runtime, room_id, member_account).await;
    wait_for_connected_peer(&member_runtime, room_id, owner_account).await;
    // A double dial of the first passes settles.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let accepted = || {
        (
            owner_accepted.load(Ordering::SeqCst),
            member_accepted.load(Ordering::SeqCst),
        )
    };
    let before = accepted();

    // The partition closes the link at once; the heal lets new dials through.
    network.partition(owner.endpoint_id(), member.endpoint_id());
    network.heal(owner.endpoint_id(), member.endpoint_id());
    wait_for(|| {
        let now = accepted();
        now.0 + now.1 > before.0 + before.1
    })
    .await;
    wait_for_connected_peer(&owner_runtime, room_id, member_account).await;
    wait_for_connected_peer(&member_runtime, room_id, owner_account).await;
    let after = accepted();
    let owner_gained = after.0 - before.0;
    let member_gained = after.1 - before.1;
    // The winner's dial is accepted by the other side.
    let (winner_accepted, other_accepted) = if owner_account < member_account {
        (owner_gained, member_gained)
    } else {
        (member_gained, owner_gained)
    };
    assert!(
        other_accepted >= 1,
        "the side whose dial wins the pair did not redial first"
    );
    assert_eq!(
        winner_accepted, 0,
        "the side whose dial does not win the pair redialed at once"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// SYNC-ROBUST (research recommendation 1): a slow reader and a burst end no
/// session. The member reads at 4 KiB/s over 64 KiB stream windows while the
/// owner sends 200 messages at 50 a second: pushes back up, are announced
/// instead or expire, and replies that take many seconds to write are
/// written all the same, so every message reaches the member over the one
/// session, with no link dialed after the first. A writer that bounded each
/// frame's write by ten seconds, and closed on it, redialed here.
#[tokio::test(start_paused = true)]
async fn sustained_overload_keeps_every_session_open() {
    crate::scoped_room::test_support::bounded_session(exercise_sustained_overload()).await;
}

async fn exercise_sustained_overload() {
    const MESSAGES: usize = 200;
    const DELIVERY_BOUND: Duration = Duration::from_secs(900);
    let owner = TestAccount::create("sr-a2-overload-owner").await;
    let member = TestAccount::create("sr-a2-overload-member").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], test_now_ms());

    let network = MemoryNetwork::with_stream_window(64 * 1024);
    network.throttle_reads(member.endpoint_id(), 4 * 1024);
    let unused = Arc::new(AtomicUsize::new(0));
    let owner_dialer = network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>;
    let owner_runtime = counted_runtime(&network, &owner, owner_dialer, &unused);
    let member_dialer = network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>;
    let member_runtime = counted_runtime(&network, &member, member_dialer, &unused);
    wait_for_connected_peer(&owner_runtime, room_id, member_account).await;
    wait_for_connected_peer(&member_runtime, room_id, owner_account).await;
    // A double dial of the first passes settles.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (dialed_before, _) = network.link_counts();

    let mut sent = Vec::with_capacity(MESSAGES);
    for index in 0..MESSAGES {
        let text = format!("burst {index}");
        let message = owner
            .app
            .scoped_rooms()
            .send_text(&owner.device, room_id, channel_id, &text, test_now_ms())
            .expect("the owner sends text");
        sent.push(message.operation_id);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let owner_membership = governance::state(&owner.app, room_id)
        .expect("read the owner's governance")
        .channel_lane_basis(channel_id, owner_account)
        .expect("the owner holds access to its own channel");
    let owner_lane = derive_room_scope_id(&authoring::writer_scope(
        room_id,
        channel_id,
        owner_account,
        owner_membership,
    ))
    .expect("derive the owner's writer lane scope id");
    let deadline = tokio::time::Instant::now() + DELIVERY_BOUND;
    loop {
        let missing = sent
            .iter()
            .filter(|operation_id| {
                member
                    .app
                    .store()
                    .room_scoped_durable_operation(owner_lane, **operation_id)
                    .ok()
                    .flatten()
                    .is_none()
            })
            .count();
        if missing == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{missing} of {MESSAGES} messages never reached the slow member within \
             {DELIVERY_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (dialed_after, _) = network.link_counts();
    assert_eq!(
        dialed_after, dialed_before,
        "a session closed under the load and was dialed again"
    );
    assert!(
        owner_runtime
            .connected_peers(room_id)
            .await
            .contains(&member_account),
        "the owner's session with the slow member ended"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

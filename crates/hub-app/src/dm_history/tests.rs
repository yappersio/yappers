use std::sync::Arc;

use hub_core::{
    direct_message::DirectMessageText,
    dm_history::{DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt},
    governance::GovernanceRefs,
    ids::{AccountId, DeliveryId, IrohEndpointId, PacketId},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    LocalMessageDirection, VaultPassword, VaultRecord,
};
use hub_net::{
    EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, IrohEndpoint, IrohSecretKey,
};
use hub_store::{ArchivedMessageOrigin, CopiedArchiveMessage, InitialIdentity, LocalIdentity};
use hub_viewbase::validate_complete_governance;

use super::*;
use crate::{HubApp, sync::AccountDocumentDescriptor};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct Fixture {
    _dirs: [tempfile::TempDir; 2],
    router: iroh::protocol::Router,
    apps: [Arc<HubApp>; 2],
    devices: [Arc<DeviceKeyBundle>; 2],
    identities: [LocalIdentity; 2],
    endpoints: [IrohEndpoint; 2],
    account: AccountId,
    peer: AccountId,
}
impl Fixture {
    async fn new() -> Self {
        Self::serving(|handler| handler).await
    }
    /// The fixture whose sibling (device 1) serves DM history through `serve`'s handler.
    async fn serving<H: HubProtocolHandler>(serve: impl FnOnce(DmHistoryHandler) -> H) -> Self {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let apps = [
            Arc::new(HubApp::open(Some(dirs[0].path())).unwrap()),
            Arc::new(HubApp::open(Some(dirs[1].path())).unwrap()),
        ];
        let devices = [
            Arc::new(DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap()),
            Arc::new(DeviceKeyBundle::generate(1, &mut Entropy(30)).unwrap()),
        ];
        let secrets = [
            IrohSecretKey::from_bytes(&[60; 32]),
            IrohSecretKey::from_bytes(&[61; 32]),
        ];
        let endpoints = [
            EndpointConfig::new(secrets[0].clone(), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap(),
            EndpointConfig::new(secrets[1].clone(), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap(),
        ];
        let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let operations = (0..2)
            .map(|i| {
                root.authorize_device(
                    &devices[i],
                    IrohEndpointId::from_bytes(*endpoints[i].id().as_bytes()),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let complete = validate_complete_governance(account, &operations).unwrap();
        let frontier = complete.reduction().governance_heads.clone();
        for i in 0..2 {
            let password = VaultPassword::new("dm-history-session-test");
            let mut entropy = Entropy(80 + i as u8);
            let root_vault =
                VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
            let device_vault = VaultRecord::seal_device_password(
                account,
                &devices[i],
                &IrohEndpointSecret::from_bytes([60 + i as u8; 32]),
                &password,
                &mut entropy,
            )
            .unwrap();
            apps[i]
                .store()
                .install_initial_identity(
                    &InitialIdentity::new(root_vault, device_vault, operations[i].clone()).unwrap(),
                )
                .unwrap();
            apps[i]
                .store()
                .governance()
                .merge_closure(&operations, &frontier)
                .unwrap();
            let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
            apps[i]
                .rebuild_account(account, &[descriptor.body])
                .unwrap();
            apps[i].rebuild_account_view(account).unwrap();
        }
        let identities = [
            apps[0].store().local_identity().unwrap().unwrap(),
            apps[1].store().local_identity().unwrap().unwrap(),
        ];
        let router = HubRouterBuilder::new(endpoints[1].clone())
            .accept_handler(
                HubProtocol::DmHistory,
                serve(DmHistoryHandler::new(
                    Arc::clone(&apps[1]),
                    identities[1],
                    Arc::clone(&devices[1]),
                    DmHistorySessionConfig::production(),
                )),
            )
            .unwrap()
            .spawn()
            .unwrap();
        Self {
            _dirs: dirs,
            router,
            apps,
            devices,
            identities,
            endpoints,
            account,
            peer: AccountId::from_bytes([99; 32]),
        }
    }
    fn message(&self, index: usize, marker: u8, direction: LocalMessageDirection) -> DeliveryId {
        let author = if direction == LocalMessageDirection::Outgoing {
            self.account
        } else {
            self.peer
        };
        let target = hub_store::dm_id_fixtures::bound_id(author, marker);
        self.apps[index]
            .store()
            .message_archive()
            .admit_copied(
                &self.devices[index],
                self.account,
                CopiedArchiveMessage {
                    sibling_device_id: self.devices[index].device_id(),
                    sibling_device_generation: 1,
                    peer_account_id: self.peer,
                    direction,
                    delivery_id: target,
                    packet_id: PacketId::from_bytes([marker; 32]),
                    created_at_ms: 1_000 + u64::from(marker),
                    content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &hub_core::direct_message::DirectMessage::encode_text(
                        "history test message",
                        None,
                        hub_store::dm_id_fixtures::fixture_salt(marker),
                    )
                    .unwrap(),
                },
                2_000,
                &mut Entropy(marker),
            )
            .unwrap();
        target
    }
    async fn sync(&self) -> DmHistorySyncReport {
        self.try_sync().await.unwrap()
    }
    async fn try_sync(&self) -> Result<DmHistorySyncReport, DmHistoryError> {
        self.try_sync_with_config(DmHistorySessionConfig::production())
            .await
    }
    async fn try_sync_with_config(
        &self,
        config: DmHistorySessionConfig,
    ) -> Result<DmHistorySyncReport, DmHistoryError> {
        let report = sync_dm_history_peer(
            &self.apps[0],
            &self.endpoints[0],
            self.identities[0],
            Arc::clone(&self.devices[0]),
            self.devices[1].device_id(),
            1,
            self.router.endpoint().addr(),
            config,
        )
        .await;
        self.sessions_returned().await;
        report
    }
    /// Waits until neither device holds a session's reservation: a dialer can return while the
    /// session it dialed still records and holds its reservation of the dialer.
    async fn sessions_returned(&self) {
        for app in &self.apps {
            app.dm_history_sessions.wait_idle().await;
        }
    }
}

/// Spec test 16: a friend copy on the requester's first device reaches its sibling over
/// `/hub/dm-history/1` with its origin and is stored as a friend copy there too.
#[tokio::test]
async fn a_friend_copy_reaches_the_sibling_with_its_origin() {
    let fixture = Fixture::new().await;
    let delivery = hub_store::dm_id_fixtures::bound_id(fixture.peer, 0x93);
    let body = hub_core::direct_message::DirectMessage::encode_text(
        "shared from a friend",
        None,
        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
    )
    .unwrap();
    fixture.apps[0]
        .store()
        .message_archive()
        .admit_friend_copy(
            &fixture.devices[0],
            fixture.account,
            CopiedArchiveMessage {
                sibling_device_id: fixture.devices[0].device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer,
                direction: LocalMessageDirection::Incoming,
                delivery_id: delivery,
                packet_id: PacketId::from_bytes([0x93; 32]),
                created_at_ms: 2_500,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    delivery,
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &body,
                ),
            },
            3_000,
            &mut Entropy(0x93),
        )
        .unwrap();
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, delivery)
            .unwrap()
            .unwrap()
            .origin(),
        ArchivedMessageOrigin::FriendCopy
    );

    let report = fixture.sync().await;
    assert!(report.converged);
    let sibling = fixture.apps[1]
        .store()
        .message_archive()
        .message(fixture.account, delivery)
        .unwrap()
        .expect("the sibling received the friend copy");
    assert_eq!(sibling.origin(), ArchivedMessageOrigin::FriendCopy);
    fixture.router.shutdown().await.unwrap();
}

/// A friend's share page may not edit this account's own outgoing message. Its edit would be
/// attributed to this account and could hide the real text under a far-future edit time.
#[tokio::test]
async fn a_friend_page_cannot_edit_the_accounts_own_message() {
    let fixture = Fixture::new().await;
    let delivery = hub_store::dm_id_fixtures::bound_id(fixture.account, 0x95);
    let body = hub_core::direct_message::DirectMessage::encode_text(
        "the account's own text",
        None,
        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
    )
    .unwrap();
    fixture.apps[0]
        .store()
        .message_archive()
        .admit_friend_copy(
            &fixture.devices[0],
            fixture.account,
            CopiedArchiveMessage {
                sibling_device_id: fixture.devices[0].device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: delivery,
                packet_id: PacketId::from_bytes([0x95; 32]),
                created_at_ms: 2_500,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    delivery,
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &body,
                ),
            },
            3_000,
            &mut Entropy(0x95),
        )
        .unwrap();
    let issued_at_ms = 10_000;
    let grant = fixture.devices[0]
        .sign_dm_history_share_grant(hub_core::dm_history_share::DmHistoryShareGrantUnsigned {
            version: hub_core::wire::WireVersion::new(),
            grant_id: [0x95; 16],
            owner_account_id: fixture.peer,
            signer_device_id: fixture.devices[0].device_id(),
            signer_device_generation: fixture.devices[0].generation(),
            requester_account_id: fixture.account,
            requester_device_id: fixture.devices[0].device_id(),
            requester_device_generation: fixture.devices[0].generation(),
            since_ms: 0,
            until_ms: issued_at_ms,
            issued_at_ms,
            expires_at_ms: issued_at_ms + hub_core::limits::DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
            ext: Default::default(),
        })
        .unwrap();
    let entry = hub_core::dm_history::DmHistoryEntry::encode(
        1,
        fixture.account,
        &hub_core::dm_history::DecodedDmHistoryEntry::Edit(DmHistoryEdit {
            target: delivery,
            edit_delivery_id: DeliveryId::from_bytes([0x96; 16]),
            edit_packet_id: PacketId::from_bytes([0x96; 32]),
            edited_at_ms: u64::MAX,
            text: DirectMessageText::new("forged by the friend".to_owned()).unwrap(),
            ext: DmHistoryEditExt {
                direction: Some(hub_core::wire::ActivityDirection::RECEIVED),
                ..Default::default()
            },
        }),
    )
    .unwrap();
    assert!(
        !admission::apply_friend_entry(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0],
            &grant,
            &entry,
        )
        .await
        .unwrap()
    );
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .edit(fixture.account, delivery)
            .unwrap()
            .is_none(),
        "the friend's edit of the account's own message was stored"
    );
    fixture.router.shutdown().await.unwrap();
}

/// A grant from the friend (`fixture.peer`) to this account for `[since_ms, until_ms]`.
fn friend_grant(
    fixture: &Fixture,
    since_ms: u64,
    until_ms: u64,
) -> hub_core::dm_history_share::SignedDmHistoryShareGrant {
    fixture.devices[0]
        .sign_dm_history_share_grant(hub_core::dm_history_share::DmHistoryShareGrantUnsigned {
            version: hub_core::wire::WireVersion::new(),
            grant_id: [0x97; 16],
            owner_account_id: fixture.peer,
            signer_device_id: fixture.devices[0].device_id(),
            signer_device_generation: fixture.devices[0].generation(),
            requester_account_id: fixture.account,
            requester_device_id: fixture.devices[0].device_id(),
            requester_device_generation: fixture.devices[0].generation(),
            since_ms,
            until_ms,
            issued_at_ms: until_ms,
            expires_at_ms: until_ms + hub_core::limits::DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
            ext: Default::default(),
        })
        .unwrap()
}

async fn apply_friend(
    fixture: &Fixture,
    grant: &hub_core::dm_history_share::SignedDmHistoryShareGrant,
    decoded: &hub_core::dm_history::DecodedDmHistoryEntry,
) -> bool {
    let entry = hub_core::dm_history::DmHistoryEntry::encode(1, fixture.account, decoded).unwrap();
    admission::apply_friend_entry(
        &fixture.apps[0],
        fixture.identities[0],
        &fixture.devices[0],
        grant,
        &entry,
    )
    .await
    .unwrap()
}

fn friend_reaction(
    target: DeliveryId,
    reactor: AccountId,
    marker: u8,
) -> hub_core::dm_history::DecodedDmHistoryEntry {
    hub_core::dm_history::DecodedDmHistoryEntry::Reaction(hub_core::dm_history::DmHistoryReaction {
        target,
        reaction_delivery_id: DeliveryId::from_bytes([marker; 16]),
        reactor,
        emojis: vec![
            hub_core::channel_reaction::ChannelReactionEmoji::new("\u{1f44d}".to_owned()).unwrap(),
        ]
        .try_into()
        .unwrap(),
        revision: 1,
        reacted_at_ms: 9_000,
        ext: Default::default(),
    })
}

/// A friend's share page may not write a reaction, poll vote or poll end as this account on a
/// message this device holds as delivered: it would be attributed to the account and sync to
/// the account's other devices as the account's own.
#[tokio::test]
async fn a_friend_page_cannot_act_as_the_account_on_a_delivered_message() {
    let fixture = Fixture::new().await;
    let outgoing = fixture.message(0, 0x97, LocalMessageDirection::Outgoing);
    let incoming = fixture.message(0, 0x98, LocalMessageDirection::Incoming);
    let grant = friend_grant(&fixture, 0, 10_000);
    for target in [outgoing, incoming] {
        assert!(
            !apply_friend(
                &fixture,
                &grant,
                &friend_reaction(target, fixture.account, 0xa1)
            )
            .await,
            "a forged reaction as the account was admitted"
        );
        assert!(
            fixture.apps[0]
                .store()
                .message_archive()
                .reactions(fixture.account, fixture.peer, target)
                .unwrap()
                .is_empty()
        );
        let vote = hub_core::dm_history::DecodedDmHistoryEntry::PollVote(
            hub_core::dm_history::DmHistoryPollVote {
                target,
                vote_delivery_id: DeliveryId::from_bytes([0xa2; 16]),
                voter: fixture.account,
                choices: 1,
                voted_at_ms: 9_000,
                ext: Default::default(),
            },
        );
        assert!(!apply_friend(&fixture, &grant, &vote).await);
        let end = hub_core::dm_history::DecodedDmHistoryEntry::PollEnd(
            hub_core::dm_history::DmHistoryPollEnd {
                target,
                end_delivery_id: DeliveryId::from_bytes([0xa3; 16]),
                author: fixture.account,
                ended_at_ms: 9_000,
                ext: Default::default(),
            },
        );
        assert!(!apply_friend(&fixture, &grant, &end).await);
    }
    fixture.router.shutdown().await.unwrap();
}

/// A friend's own reaction counts only on a message inside the grant's range, as the page's
/// messages do.
#[tokio::test]
async fn a_friend_page_cannot_reach_a_message_outside_its_grant() {
    let fixture = Fixture::new().await;
    // Created at 1_153, before the grant's range.
    let incoming = fixture.message(0, 0x99, LocalMessageDirection::Incoming);
    let grant = friend_grant(&fixture, 5_000, 10_000);
    assert!(
        !apply_friend(
            &fixture,
            &grant,
            &friend_reaction(incoming, fixture.peer, 0xa4)
        )
        .await,
        "a reaction on a message outside the grant was admitted"
    );
    // Inside the range the same reaction counts.
    let inside = friend_grant(&fixture, 0, 10_000);
    assert!(
        apply_friend(
            &fixture,
            &inside,
            &friend_reaction(incoming, fixture.peer, 0xa4)
        )
        .await
    );
    fixture.router.shutdown().await.unwrap();
}

/// Restore keeps working: the account's own reaction on a message it holds only as this
/// friend's copy (history it lost) is still taken from the page.
#[tokio::test]
async fn a_friend_page_restores_the_accounts_reaction_on_a_friend_copy() {
    let fixture = Fixture::new().await;
    let delivery = hub_store::dm_id_fixtures::bound_id(fixture.peer, 0x9a);
    let body = hub_core::direct_message::DirectMessage::encode_text(
        "the friend's message",
        None,
        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
    )
    .unwrap();
    fixture.apps[0]
        .store()
        .message_archive()
        .admit_friend_copy(
            &fixture.devices[0],
            fixture.account,
            CopiedArchiveMessage {
                sibling_device_id: fixture.devices[0].device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer,
                direction: LocalMessageDirection::Incoming,
                delivery_id: delivery,
                packet_id: PacketId::from_bytes([0x9a; 32]),
                created_at_ms: 2_500,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    delivery,
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &body,
                ),
            },
            3_000,
            &mut Entropy(0x9a),
        )
        .unwrap();
    let grant = friend_grant(&fixture, 0, 10_000);
    assert!(
        apply_friend(
            &fixture,
            &grant,
            &friend_reaction(delivery, fixture.account, 0xa5)
        )
        .await
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .reactions(fixture.account, fixture.peer, delivery)
            .unwrap()
            .len(),
        1
    );
    fixture.router.shutdown().await.unwrap();
}

/// An origin value this build does not know is still a copy, never a delivered message.
#[tokio::test]
async fn an_unknown_friend_origin_is_stored_as_a_copy() {
    let fixture = Fixture::new().await;
    let context = fixture.apps[0]
        .authorize_sync_peer(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
        )
        .unwrap();
    let delivery = hub_store::dm_id_fixtures::bound_id(fixture.account, 0x94);
    let entry = hub_core::dm_history::DmHistoryEntry::encode(
        1,
        fixture.peer,
        &hub_core::dm_history::DecodedDmHistoryEntry::Message(
            hub_core::dm_history::DmHistoryMessage {
                direction: hub_core::wire::ActivityDirection::SENT,
                delivery_id: delivery,
                packet_id: PacketId::from_bytes([0x94; 32]),
                created_at_ms: 2_500,
                content_type: hub_core::wire::ContentType::new(
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                )
                .unwrap(),
                body: hub_core::bounded::BoundedBytes::new(
                    hub_core::direct_message::DirectMessage::encode_text(
                        "an origin this build does not know",
                        None,
                        hub_store::dm_id_fixtures::fixture_salt(0x94),
                    )
                    .unwrap(),
                )
                .unwrap(),
                ext: hub_core::dm_history_share::DmHistoryMessageExt {
                    origin: Some(999),
                    ..Default::default()
                },
            },
        ),
    )
    .unwrap();
    assert!(
        admission::apply_entry(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0],
            admission::CopySource::Session(&context),
            &entry,
        )
        .await
        .unwrap()
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, delivery)
            .unwrap()
            .unwrap()
            .origin(),
        ArchivedMessageOrigin::FriendCopy
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn sibling_receives_sent_copy_live_and_resumes_durable_cursor() {
    let fixture = Fixture::new().await;
    let sent = fixture.message(0, 101, LocalMessageDirection::Outgoing);
    let incoming = fixture.message(1, 102, LocalMessageDirection::Incoming);
    let report = fixture.sync().await;
    assert!(report.converged);
    for i in 0..2 {
        let page = fixture.apps[i]
            .message_history()
            .page(&fixture.devices[i], fixture.account, fixture.peer, None, 10)
            .unwrap();
        assert!(
            page.messages
                .iter()
                .any(|message| message.delivery_id == sent
                    && message.direction == LocalMessageDirection::Outgoing)
        );
        assert!(
            page.messages
                .iter()
                .any(|message| message.delivery_id == incoming
                    && message.direction == LocalMessageDirection::Incoming)
        );
    }
    let before = fixture.apps[0]
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .1;
    let report = fixture.sync().await;
    assert!(report.converged);
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_log()
            .unwrap()
            .1,
        before
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn offline_sibling_backfills_multiple_pages_with_its_own_sealing_key() {
    let fixture = Fixture::new().await;
    for marker in 1..=70 {
        fixture.message(1, marker, LocalMessageDirection::Outgoing);
    }
    let report = fixture.sync().await;
    assert!(report.pages_received >= 2);
    assert_eq!(report.imported_entries, 70);
    assert_eq!(
        fixture.apps[0]
            .message_history()
            .page(
                &fixture.devices[0],
                fixture.account,
                fixture.peer,
                None,
                100
            )
            .unwrap()
            .messages
            .len(),
        70
    );
    fixture.router.shutdown().await.unwrap();
}

#[test]
fn tie_break_refusals_end_inbound_sessions_quietly_with_their_close_reason() {
    assert!(inbound_outcome(Ok(DmHistorySyncReport::default())).is_ok());
    assert!(inbound_outcome(Err(DmHistoryError::Busy)).is_ok());
    assert!(inbound_outcome(Err(DmHistoryError::Cancelled)).is_ok());
    assert_eq!(
        DmHistoryError::Busy.tie_break_close(),
        Some(&b"dm history busy"[..])
    );
    assert_eq!(
        DmHistoryError::Cancelled.tie_break_close(),
        Some(&b"dm history superseded"[..])
    );
    // Every other end stays an error the router logs.
    for error in [
        DmHistoryError::InvalidPage("page of another log"),
        DmHistoryError::Timeout,
        DmHistoryError::Identity,
        DmHistoryError::Budget,
        DmHistoryError::Writer,
    ] {
        assert!(error.tie_break_close().is_none());
        assert!(inbound_outcome(Err(error)).is_err());
    }
}

/// The sibling's DM history handler, reporting the outcome of each session it served.
#[derive(Debug)]
struct ReportingHandler {
    inner: DmHistoryHandler,
    served: tokio::sync::mpsc::UnboundedSender<Result<DmHistorySyncReport, DmHistoryError>>,
}

impl HubProtocolHandler for ReportingHandler {
    async fn accept(
        &self,
        connection: hub_net::HubConnection,
    ) -> Result<(), hub_net::ProtocolAcceptError> {
        let served = self.inner.serve(connection).await;
        let accepted = match &served {
            Ok(_) => Ok(()),
            Err(error) => Err(hub_net::ProtocolAcceptError::from_err(
                std::io::Error::other(error.to_string()),
            )),
        };
        let _ = self.served.send(served);
        accepted
    }
}

/// The only route, from `front` on IPv6 loopback, to the IPv4 loopback sibling at `target`: an
/// IPv6 loopback dialer and the sibling cannot open a direct path around it. In each direction a datagram that follows a
/// quiet spell is held back and the ones right behind it overtake it, as on a slower path or a
/// lost first try: a stream end then lands after the close sent right behind it.
async fn overtaking_hop(
    front: tokio::net::UdpSocket,
    target: std::net::SocketAddr,
) -> std::net::SocketAddr {
    const QUIET: std::time::Duration = std::time::Duration::from_millis(40);
    const HOLD: std::time::Duration = std::time::Duration::from_millis(30);
    let front = Arc::new(front);
    let back = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let address = front.local_addr().unwrap();
    let dialer = Arc::new(std::sync::Mutex::new(None));
    let relay =
        |from: Arc<tokio::net::UdpSocket>, to: Arc<tokio::net::UdpSocket>, toward_sibling: bool| {
            let dialer = Arc::clone(&dialer);
            async move {
                let mut buffer = vec![0_u8; 65_536];
                let mut last = None::<std::time::Instant>;
                while let Ok((length, source)) = from.recv_from(&mut buffer).await {
                    let destination = if toward_sibling {
                        *dialer.lock().unwrap() = Some(source);
                        target
                    } else {
                        match *dialer.lock().unwrap() {
                            Some(dialer) => dialer,
                            None => continue,
                        }
                    };
                    let now = std::time::Instant::now();
                    let quiet = last.is_none_or(|at| now - at >= QUIET);
                    last = Some(now);
                    let datagram = buffer[..length].to_vec();
                    let to = Arc::clone(&to);
                    if quiet {
                        tokio::spawn(async move {
                            tokio::time::sleep(HOLD).await;
                            let _ = to.send_to(&datagram, destination).await;
                        });
                    } else {
                        let _ = to.send_to(&datagram, destination).await;
                    }
                }
            }
        };
    tokio::spawn(relay(Arc::clone(&front), Arc::clone(&back), true));
    tokio::spawn(relay(back, front, false));
    address
}

/// Whichever side admits its page last, both sides of a converged session end cleanly: that side
/// reads the sibling's stream end at once, and its own stream end must reach the sibling, which
/// waits for it, before the connection goes; a close sent with it can overtake it on the way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_side_that_finishes_last_lets_its_stream_end_reach_the_sibling() {
    let (served, mut outcomes) = tokio::sync::mpsc::unbounded_channel();
    let fixture = Fixture::serving(|inner| ReportingHandler { inner, served }).await;
    let Ok(front) = tokio::net::UdpSocket::bind("[::1]:0").await else {
        eprintln!("skipped: this host has no IPv6 loopback");
        return;
    };
    let sibling = fixture.router.endpoint().addr();
    let hop = overtaking_hop(front, *sibling.ip_addrs().next().unwrap()).await;
    let destination = hub_net::IrohEndpointAddr::new(sibling.id).with_ip_addr(hop);
    // Device 0's own key on IPv6 loopback only: its sibling's IPv4 socket is out of its reach.
    let endpoint = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .secret_key(IrohSecretKey::from_bytes(&[60; 32]))
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .clear_ip_transports()
        .bind_addr((std::net::Ipv6Addr::LOCALHOST, 0))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let mut marker = 0_u8;
    for round in 0..4 {
        // The holder serves a full page; its sibling admits it and finishes last.
        let holder = 1 - round % 2;
        for _ in 0..40 {
            marker += 1;
            fixture.message(holder, marker, LocalMessageDirection::Outgoing);
        }
        let dialed = sync_dm_history_peer(
            &fixture.apps[0],
            &endpoint,
            fixture.identities[0],
            Arc::clone(&fixture.devices[0]),
            fixture.devices[1].device_id(),
            1,
            destination.clone(),
            DmHistorySessionConfig::production(),
        )
        .await;
        let served = tokio::time::timeout(std::time::Duration::from_secs(30), outcomes.recv())
            .await
            .expect("the sibling's session returned")
            .unwrap();
        assert!(
            matches!(&served, Ok(report) if report.converged),
            "round {round}: served {served:?}, dialed {dialed:?}"
        );
        assert!(
            matches!(&dialed, Ok(report) if report.converged),
            "round {round}: dialed {dialed:?}, served {served:?}"
        );
    }
    endpoint.close().await;
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn edit_delete_and_read_reach_registered_sibling() {
    let fixture = Fixture::new().await;
    let edited = fixture.message(1, 104, LocalMessageDirection::Outgoing);
    let deleted = fixture.message(1, 105, LocalMessageDirection::Outgoing);
    let read = fixture.message(1, 106, LocalMessageDirection::Incoming);
    let ahead = hub_core::time::unix_now_ms_saturating() + 6 * 60 * 1000;
    let edit = DmHistoryEdit {
        target: edited,
        edit_delivery_id: DeliveryId::from_bytes([107; 16]),
        edit_packet_id: PacketId::from_bytes([107; 32]),
        edited_at_ms: ahead,
        text: DirectMessageText::new("edited history".to_owned()).unwrap(),
        ext: DmHistoryEditExt {
            direction: Some(hub_core::wire::ActivityDirection::SENT),
            ..Default::default()
        },
    };
    fixture.apps[1]
        .store()
        .message_archive()
        .admit_copied_edit(
            &fixture.devices[1],
            fixture.account,
            fixture.peer,
            &edit,
            ahead,
            &mut Entropy(111),
        )
        .unwrap();
    fixture.apps[1]
        .store()
        .message_archive()
        .admit_copied_delete(
            fixture.account,
            fixture.peer,
            &DmHistoryDelete {
                target: deleted,
                direction: hub_core::wire::ActivityDirection::SENT,
                deleted_at_ms: 3_001,
                ext: Default::default(),
            },
            3_001,
        )
        .unwrap();
    let sequence = fixture.apps[1]
        .store()
        .message_archive()
        .message(fixture.account, read)
        .unwrap()
        .unwrap()
        .archive_seq();
    fixture.apps[1]
        .message_history()
        .mark_read_through(fixture.account, fixture.peer, sequence)
        .unwrap();
    fixture.sync().await;
    let page = fixture.apps[0]
        .message_history()
        .page(&fixture.devices[0], fixture.account, fixture.peer, None, 10)
        .unwrap();
    assert!(
        page.messages
            .iter()
            .any(|message| message.delivery_id == edited
                && message.text == "edited history"
                && message.edited_at_ms == Some(ahead))
    );
    assert!(
        !page
            .messages
            .iter()
            .any(|message| message.delivery_id == deleted)
    );
    assert_eq!(page.read_through_created_at_ms, Some(1_106));
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_pin_reaches_a_sibling_through_the_history_log() {
    let fixture = Fixture::new().await;
    let target = fixture.message(0, 150, LocalMessageDirection::Outgoing);
    fixture.message(1, 150, LocalMessageDirection::Outgoing);
    fixture.apps[0]
        .store()
        .message_archive()
        .apply_pin(
            fixture.account,
            fixture.peer,
            target,
            true,
            2_500,
            DeliveryId::from_bytes([151; 16]),
            fixture.account,
        )
        .unwrap();
    fixture.sync().await;
    let pin = fixture.apps[1]
        .store()
        .message_archive()
        .pin(fixture.account, fixture.peer, target)
        .unwrap()
        .expect("the pin reached the sibling through the history log");
    assert!(pin.pinned);
    assert_eq!(pin.changed_at_ms, 2_500);
    let page = fixture.apps[1]
        .message_history()
        .page(&fixture.devices[1], fixture.account, fixture.peer, None, 10)
        .unwrap();
    assert!(
        page.messages
            .iter()
            .find(|message| message.delivery_id == target)
            .unwrap()
            .pinned
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_peer_s_pin_reaches_a_sibling_through_the_history_log() {
    let fixture = Fixture::new().await;
    let target = fixture.message(0, 152, LocalMessageDirection::Outgoing);
    fixture.message(1, 152, LocalMessageDirection::Outgoing);
    let pin_delivery_id = DeliveryId::from_bytes([153; 16]);
    fixture.apps[0]
        .store()
        .message_archive()
        .apply_pin(
            fixture.account,
            fixture.peer,
            target,
            true,
            2_500,
            pin_delivery_id,
            fixture.peer,
        )
        .unwrap();
    fixture.sync().await;
    let pin = fixture.apps[1]
        .store()
        .message_archive()
        .pin(fixture.account, fixture.peer, target)
        .unwrap()
        .expect("the peer's pin reached the sibling through the history log");
    assert!(pin.pinned);
    assert_eq!(pin.actor, fixture.peer);
    assert_eq!(pin.pin_delivery_id, pin_delivery_id);

    let unpin_delivery_id = DeliveryId::from_bytes([154; 16]);
    fixture.apps[0]
        .store()
        .message_archive()
        .apply_pin(
            fixture.account,
            fixture.peer,
            target,
            false,
            3_000,
            unpin_delivery_id,
            fixture.peer,
        )
        .unwrap();
    fixture.sync().await;
    let pin = fixture.apps[1]
        .store()
        .message_archive()
        .pin(fixture.account, fixture.peer, target)
        .unwrap()
        .expect("the peer's unpin reached the sibling through the history log");
    assert!(!pin.pinned);
    assert_eq!(pin.actor, fixture.peer);
    assert_eq!(pin.pin_delivery_id, unpin_delivery_id);
    let page = fixture.apps[1]
        .message_history()
        .page(&fixture.devices[1], fixture.account, fixture.peer, None, 10)
        .unwrap();
    assert!(
        !page
            .messages
            .iter()
            .find(|message| message.delivery_id == target)
            .unwrap()
            .pinned
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_refused_entry_is_parked_and_the_page_advances_past_it() {
    let fixture = Fixture::new().await;
    let first = fixture.message(1, 110, LocalMessageDirection::Outgoing);
    let conflict = fixture.message(1, 111, LocalMessageDirection::Outgoing);
    fixture.apps[0]
        .store()
        .message_archive()
        .admit_copied(
            &fixture.devices[0],
            fixture.account,
            CopiedArchiveMessage {
                sibling_device_id: fixture.devices[0].device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: conflict,
                packet_id: PacketId::from_bytes([111; 32]),
                created_at_ms: 1_111,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    conflict,
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "conflicting local body",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                ),
            },
            2_000,
            &mut Entropy(112),
        )
        .unwrap();
    // The remote has already consumed this receiver's earlier log; only its new page is pulled.
    let (local_log, local_head) = fixture.apps[0]
        .store()
        .message_archive()
        .history_log()
        .unwrap();
    fixture.apps[1]
        .store()
        .message_archive()
        .record_history_cursor(
            fixture.account,
            fixture.devices[0].device_id(),
            1,
            local_log,
            local_head,
        )
        .unwrap();
    // Code review app-sync-dm #3: the conflicting copy is parked, not the page failed; the
    // other entry is archived and the cursor passes both.
    assert!(fixture.sync().await.converged);
    let (remote_log, remote_head) = fixture.apps[1]
        .store()
        .message_archive()
        .history_log()
        .unwrap();
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                remote_log
            )
            .unwrap(),
        remote_head
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .parked_unknown(
                hub_store::ParkedUnknownCategory::DirectMessageHistory,
                fixture.peer
            )
            .unwrap()
            .len(),
        1
    );
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, first)
            .unwrap()
            .is_some()
    );
    fixture.apps[1]
        .store()
        .message_archive()
        .admit_copied_delete(
            fixture.account,
            fixture.peer,
            &DmHistoryDelete {
                target: conflict,
                direction: hub_core::wire::ActivityDirection::SENT,
                deleted_at_ms: 4_000,
                ext: Default::default(),
            },
            4_000,
        )
        .unwrap();
    assert!(fixture.sync().await.converged);
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, first)
            .unwrap()
            .is_some()
    );
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, conflict)
            .unwrap()
            .is_none()
    );
    // Known reactions now enter the archive atomically. Direct admission does
    // not advance a page cursor, and replay does not replace the same winner.
    let context = fixture.apps[0]
        .authorize_sync_peer(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
        )
        .unwrap();
    let cursor = fixture.apps[0]
        .store()
        .message_archive()
        .history_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            remote_log,
        )
        .unwrap();
    let reaction = hub_core::dm_history::DmHistoryEntry::encode(
        cursor + 1,
        fixture.peer,
        &hub_core::dm_history::DecodedDmHistoryEntry::Reaction(
            hub_core::dm_history::DmHistoryReaction {
                target: first,
                reaction_delivery_id: DeliveryId::from_bytes([119; 16]),
                reactor: fixture.peer,
                emojis: vec![
                    hub_core::channel_reaction::ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
                ]
                .try_into()
                .unwrap(),
                revision: 1,
                reacted_at_ms: 4000,
                ext: Default::default(),
            },
        ),
    )
    .unwrap();
    assert!(matches!(
        admission::apply_entry(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0],
            admission::CopySource::Session(&context),
            &reaction
        )
        .await,
        Ok(true)
    ));
    assert!(
        !admission::apply_entry(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0],
            admission::CopySource::Session(&context),
            &reaction
        )
        .await
        .unwrap()
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                remote_log
            )
            .unwrap(),
        cursor
    );
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, first)
            .unwrap()
            .is_some()
    );
    fixture.router.shutdown().await.unwrap();
}

/// F3: a peer's edit that reaches this device only on a sibling's history page, dated past this
/// device's clock skew, is parked below this build's format, so the owned replay admits it
/// once it is due.
#[tokio::test]
async fn a_peers_edit_not_due_yet_is_replayed_when_due_without_restart() {
    let fixture = Fixture::new().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let replay = tokio::spawn(super::parked::run_owned(
        Arc::clone(&fixture.apps[0]),
        fixture.identities[0],
        Arc::clone(&fixture.devices[0]),
        cancel.clone(),
    ));
    let received = fixture.message(1, 120, LocalMessageDirection::Incoming);
    let edited_at_ms =
        hub_core::time::unix_now_ms().unwrap() + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 3_000;
    let edit = DmHistoryEdit {
        target: received,
        edit_delivery_id: DeliveryId::from_bytes([121; 16]),
        edit_packet_id: PacketId::from_bytes([121; 32]),
        edited_at_ms,
        text: DirectMessageText::new("edited ahead".to_owned()).unwrap(),
        ext: DmHistoryEditExt {
            direction: Some(hub_core::wire::ActivityDirection::RECEIVED),
            ..Default::default()
        },
    };
    // The sibling admitted it by its own clock, three seconds ahead of this device's.
    fixture.apps[1]
        .store()
        .message_archive()
        .admit_copied_edit(
            &fixture.devices[1],
            fixture.account,
            fixture.peer,
            &edit,
            edited_at_ms,
            &mut Entropy(122),
        )
        .unwrap();
    assert!(fixture.sync().await.converged);
    let edited = || {
        fixture.apps[0]
            .store()
            .message_archive()
            .edit(fixture.account, received)
            .unwrap()
    };
    assert!(edited().is_none());
    let replayable = fixture.apps[0]
        .store()
        .parked_history_page(hub_core::FORMAT_LEVEL, None)
        .unwrap();
    assert_eq!(replayable.rows.len(), 1);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while edited().is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(edited().unwrap().edited_at_ms(), edited_at_ms);
    cancel.cancel();
    replay.await.unwrap();
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_row_the_server_cannot_open_is_left_out_of_its_page() {
    let fixture = Fixture::new().await;
    // A row on the serving side sealed under the other device's key: it cannot open it.
    let unreadable = hub_store::dm_id_fixtures::bound_id(fixture.account, 131);
    fixture.apps[1]
        .store()
        .message_archive()
        .admit_copied(
            &fixture.devices[0],
            fixture.account,
            CopiedArchiveMessage {
                sibling_device_id: fixture.devices[0].device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: unreadable,
                packet_id: PacketId::from_bytes([131; 32]),
                created_at_ms: 1_131,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    unreadable,
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "sealed for another device",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                ),
            },
            2_000,
            &mut Entropy(131),
        )
        .unwrap();
    let readable = fixture.message(1, 132, LocalMessageDirection::Outgoing);
    assert!(fixture.sync().await.converged);
    let archive = fixture.apps[0].store().message_archive();
    assert!(
        archive
            .message(fixture.account, readable)
            .unwrap()
            .is_some()
    );
    assert!(
        archive
            .message(fixture.account, unreadable)
            .unwrap()
            .is_none()
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn local_clear_keeps_sibling_history_and_rejects_a_full_repull() {
    let fixture = Fixture::new().await;
    fixture.message(1, 115, LocalMessageDirection::Outgoing);
    fixture.message(1, 116, LocalMessageDirection::Incoming);
    fixture.sync().await;
    for index in 0..2 {
        assert_eq!(
            fixture.apps[index]
                .message_history()
                .page(
                    &fixture.devices[index],
                    fixture.account,
                    fixture.peer,
                    None,
                    10
                )
                .unwrap()
                .messages
                .len(),
            2
        );
    }
    let before = fixture.apps[0]
        .store()
        .message_archive()
        .history_log()
        .unwrap();
    assert_eq!(
        fixture.apps[0]
            .message_history()
            .clear_conversation(fixture.account, fixture.peer)
            .unwrap(),
        2
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_log()
            .unwrap(),
        before
    );
    // A stale cursor forces a complete sibling pull, as after a history-log replacement.
    fixture.apps[0]
        .store()
        .message_archive()
        .record_history_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            [0x91; 16],
            0,
        )
        .unwrap();
    let report = fixture.sync().await;
    assert!(report.imported_entries >= 2);
    assert!(
        fixture.apps[0]
            .message_history()
            .page(&fixture.devices[0], fixture.account, fixture.peer, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
    assert_eq!(
        fixture.apps[1]
            .message_history()
            .page(&fixture.devices[1], fixture.account, fixture.peer, None, 10)
            .unwrap()
            .messages
            .len(),
        2
    );
    fixture.router.shutdown().await.unwrap();
}

type PageHook = Box<dyn FnOnce(&HubApp) + Send>;
static PAGE_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::BTreeMap<usize, PageHook>>,
> = std::sync::OnceLock::new();
pub(super) fn before_admit_page(app: &HubApp, received: u32) {
    if received != 1 {
        return;
    }
    let hook = PAGE_HOOKS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .remove(&(app as *const HubApp as usize));
    if let Some(hook) = hook {
        hook(app);
    }
}

#[tokio::test]
async fn revoked_sibling_is_refused_mid_backfill_without_advancing_second_page() {
    let fixture = Fixture::new().await;
    for marker in 1..=70 {
        fixture.message(1, marker, LocalMessageDirection::Outgoing);
    }
    let device = fixture.devices[1].device_id();
    PAGE_HOOKS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(
            fixture.apps[0].as_ref() as *const HubApp as usize,
            Box::new(move |app| {
                let root = AccountMnemonic::import(MNEMONIC)
                    .unwrap()
                    .derive_root_signing_key()
                    .unwrap();
                let current = app.current_manifest_authority(root.account_id()).unwrap();
                let frontier = current
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec();
                let revoked = root
                    .revoke_device(
                        device,
                        1,
                        0,
                        None,
                        GovernanceRefs::new(frontier.clone()).unwrap(),
                        1,
                    )
                    .unwrap();
                app.store()
                    .governance()
                    .append(&revoked, &frontier)
                    .unwrap();
                let descriptor =
                    AccountDocumentDescriptor::account_core(root.account_id()).unwrap();
                app.rebuild_account(root.account_id(), &[descriptor.body])
                    .unwrap();
            }),
        );
    assert!(matches!(
        fixture.try_sync().await,
        Err(DmHistoryError::Authority(_))
    ));
    let (log_id, _) = fixture.apps[1]
        .store()
        .message_archive()
        .history_log()
        .unwrap();
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(fixture.account, fixture.devices[1].device_id(), 1, log_id)
            .unwrap(),
        64
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn runtime_startup_pulls_offline_history_and_resumes_after_restart() {
    let fixture = Fixture::new().await;
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let route = fixture.apps[1]
        .refresh_local_device_route(
            fixture.identities[1],
            &fixture.endpoints[1],
            &fixture.devices[1],
            now,
        )
        .unwrap();
    let current = fixture.apps[0]
        .current_manifest_authority(fixture.account)
        .unwrap();
    fixture.apps[0]
        .store()
        .device_routes()
        .admit(
            &current.governance().authority_snapshot().unwrap(),
            &route,
            now,
        )
        .unwrap();
    let Fixture {
        _dirs: dirs,
        router,
        apps: [mut receiver, source],
        devices,
        identities,
        endpoints,
        account,
        peer,
    } = fixture;
    for marker in [120_u8, 121] {
        source
            .store()
            .message_archive()
            .admit_copied(
                &devices[1],
                account,
                CopiedArchiveMessage {
                    sibling_device_id: devices[1].device_id(),
                    sibling_device_generation: 1,
                    peer_account_id: peer,
                    direction: LocalMessageDirection::Outgoing,
                    delivery_id: hub_store::dm_id_fixtures::bound_id_with_salt(
                        account,
                        [marker; 16],
                    ),
                    packet_id: PacketId::from_bytes([marker; 32]),
                    created_at_ms: 1_000 + u64::from(marker),
                    content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &hub_store::dm_id_fixtures::salted(
                        hub_store::dm_id_fixtures::bound_id_with_salt(account, [marker; 16]),
                        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                        &hub_core::direct_message::DirectMessage::encode_text(
                            "offline runtime message",
                            None,
                            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                        )
                        .unwrap(),
                    ),
                },
                2_000,
                &mut Entropy(marker),
            )
            .unwrap();
        let runtime = DmHistoryRuntime::spawn(
            Arc::clone(&receiver),
            endpoints[0].clone(),
            identities[0],
            Arc::clone(&devices[0]),
            DmHistorySessionConfig::production(),
        );
        let mut status = runtime.subscribe();
        let target = hub_store::dm_id_fixtures::bound_id(account, marker);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if receiver
                    .store()
                    .message_archive()
                    .message(account, target)
                    .unwrap()
                    .is_some()
                    && status.borrow().peers.iter().any(|peer| {
                        peer.cursor == peer.head
                            && peer.head > 0
                            && !peer.syncing
                            && peer.error.is_none()
                    })
                {
                    break;
                }
                status.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        runtime.shutdown().await.unwrap();
        if marker == 120 {
            drop(receiver);
            receiver = Arc::new(HubApp::open(Some(dirs[0].path())).unwrap());
            let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
            receiver
                .rebuild_account(account, &[descriptor.body])
                .unwrap();
            receiver.rebuild_account_view(account).unwrap();
        }
    }
    assert!(
        receiver
            .store()
            .message_archive()
            .message(account, hub_store::dm_id_fixtures::bound_id(account, 120))
            .unwrap()
            .is_some()
    );
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn simultaneous_cross_dials_converge_and_higher_device_can_nudge_again() {
    let fixture = Fixture::new().await;
    let router_a = HubRouterBuilder::new(fixture.endpoints[0].clone())
        .accept_handler(
            HubProtocol::DmHistory,
            DmHistoryHandler::new(
                Arc::clone(&fixture.apps[0]),
                fixture.identities[0],
                Arc::clone(&fixture.devices[0]),
                DmHistorySessionConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let first = fixture.message(0, 122, LocalMessageDirection::Outgoing);
    let second = fixture.message(1, 123, LocalMessageDirection::Outgoing);
    let (a, b) = tokio::join!(
        sync_dm_history_peer(
            &fixture.apps[0],
            &fixture.endpoints[0],
            fixture.identities[0],
            Arc::clone(&fixture.devices[0]),
            fixture.devices[1].device_id(),
            1,
            fixture.router.endpoint().addr(),
            DmHistorySessionConfig::production()
        ),
        sync_dm_history_peer(
            &fixture.apps[1],
            &fixture.endpoints[1],
            fixture.identities[1],
            Arc::clone(&fixture.devices[1]),
            fixture.devices[0].device_id(),
            1,
            router_a.endpoint().addr(),
            DmHistorySessionConfig::production()
        ),
    );
    assert!(a.is_ok() || b.is_ok(), "cross-dials: {a:?}, {b:?}");
    fixture.sessions_returned().await;
    for app in &fixture.apps {
        assert!(
            app.store()
                .message_archive()
                .message(fixture.account, first)
                .unwrap()
                .is_some()
        );
        assert!(
            app.store()
                .message_archive()
                .message(fixture.account, second)
                .unwrap()
                .is_some()
        );
    }
    let higher = usize::from(fixture.devices[1].device_id() > fixture.devices[0].device_id());
    let lower = 1 - higher;
    let later = fixture.message(higher, 124, LocalMessageDirection::Outgoing);
    let destination = if lower == 0 {
        router_a.endpoint().addr()
    } else {
        fixture.router.endpoint().addr()
    };
    // The losing cross-dial's connection can reach its peer's handler after both devices went
    // idle: admission sees a served connection only once it reserves. Until that session
    // returns, the tie-break refuses the nudge as busy, as it would in production, where the
    // runtime dials again later. Only that refusal is retried, within the bound `wait_idle`
    // gives a session to return.
    let busy = std::str::from_utf8(DmHistoryError::Busy.tie_break_close().unwrap()).unwrap();
    let refused = |error: &DmHistoryError| {
        matches!(error, DmHistoryError::Busy) || format!("{error:?}").contains(busy)
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let report = loop {
        let nudge = sync_dm_history_peer(
            &fixture.apps[higher],
            &fixture.endpoints[higher],
            fixture.identities[higher],
            Arc::clone(&fixture.devices[higher]),
            fixture.devices[lower].device_id(),
            1,
            destination.clone(),
            DmHistorySessionConfig::production(),
        )
        .await;
        match nudge {
            Ok(report) => break report,
            Err(error) if refused(&error) && tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(error) => panic!("the higher device's nudge: {error:?}"),
        }
    };
    assert!(report.converged);
    // The lower device records the nudge's message once it read its stream's end, which can be
    // after the nudge returned.
    fixture.sessions_returned().await;
    assert!(
        fixture.apps[lower]
            .store()
            .message_archive()
            .message(fixture.account, later)
            .unwrap()
            .is_some()
    );
    router_a.shutdown().await.unwrap();
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn one_page_budget_resumes_from_durable_cursor_in_next_session() {
    let fixture = Fixture::new().await;
    for marker in 1..=70 {
        fixture.message(1, marker, LocalMessageDirection::Outgoing);
    }
    let config = DmHistorySessionConfig {
        max_pages: 1,
        ..Default::default()
    };
    let progress = match fixture.try_sync_with_config(config).await {
        Err(DmHistoryError::BudgetExhausted(progress)) => progress,
        result => panic!("expected bounded progress, got {result:?}"),
    };
    assert_eq!(progress.cursor, 64);
    assert_eq!(progress.head, 70);
    assert!(!progress.converged);
    let resumed = fixture.try_sync_with_config(config).await.unwrap();
    assert_eq!(resumed.imported_entries, 6);
    assert!(resumed.converged);
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn sending_only_budget_reports_remote_acknowledgement_before_continuing() {
    let fixture = Fixture::new().await;
    for marker in 1..=70 {
        fixture.message(0, marker, LocalMessageDirection::Outgoing);
    }
    let config = DmHistorySessionConfig {
        max_pages: 1,
        ..Default::default()
    };
    let progress = match fixture.try_sync_with_config(config).await {
        Err(DmHistoryError::BudgetExhausted(progress)) => progress,
        result => panic!("expected remotely acknowledged progress, got {result:?}"),
    };
    assert_eq!(progress.cursor, 0);
    assert_eq!(progress.acknowledged_sent_pages, 1);
    let resumed = fixture.try_sync_with_config(config).await.unwrap();
    assert!(resumed.converged);
    assert_eq!(
        fixture.apps[1]
            .message_history()
            .page(
                &fixture.devices[1],
                fixture.account,
                fixture.peer,
                None,
                100
            )
            .unwrap()
            .messages
            .len(),
        70
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn unsendable_page_budget_without_ack_does_not_claim_progress() {
    let fixture = Fixture::new().await;
    for marker in 1..=70 {
        fixture.message(0, marker, LocalMessageDirection::Outgoing);
    }
    let config = DmHistorySessionConfig {
        max_session_bytes: 512,
        ..Default::default()
    };
    assert!(matches!(
        fixture.try_sync_with_config(config).await,
        Err(DmHistoryError::Budget)
    ));
    assert!(
        fixture.apps[1]
            .message_history()
            .page(
                &fixture.devices[1],
                fixture.account,
                fixture.peer,
                None,
                100
            )
            .unwrap()
            .messages
            .is_empty()
    );
    fixture.router.shutdown().await.unwrap();
}

fn enqueue_pending_dm(
    fixture: &crate::friend_private_decision::lifecycle_tests::AcceptedFixture,
    marker: u8,
) -> hub_store::OutboxDelivery {
    // A1: the send's id is the one this salt binds; a sibling's copy reads the salt back.
    hub_store::dm_id_fixtures::bound_id(fixture.local.account_id(), marker);
    fixture
        .app
        .friend_packet_authoring()
        .enqueue(
            fixture.local.device(0),
            fixture
                .app
                .current_manifest_authority(fixture.local.account_id())
                .unwrap(),
            fixture.peer.account_id(),
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "pending copied delete test",
                None,
                hub_store::dm_id_fixtures::fixture_salt(marker),
            )
            .unwrap(),
            3_000,
            &mut Entropy(marker),
        )
        .unwrap()
}

fn delete_on_sibling(
    fixture: &crate::friend_private_decision::lifecycle_tests::AcceptedFixture,
    pending: &hub_store::OutboxDelivery,
) -> (
    tempfile::TempDir,
    Arc<HubApp>,
    hub_core::dm_history::DmHistoryEntry,
) {
    let (directory, sibling) = fixture.install_second_device_app();
    let envelope = &pending.envelope;
    sibling
        .store()
        .message_archive()
        .admit_copied(
            &fixture.local.device(1),
            fixture.local.account_id(),
            CopiedArchiveMessage {
                sibling_device_id: fixture.local.device(0).device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer.account_id(),
                direction: LocalMessageDirection::Outgoing,
                delivery_id: envelope.delivery_id,
                packet_id: envelope.packet_id,
                created_at_ms: envelope.created_at_ms,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    envelope.delivery_id,
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "pending copied delete test",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                ),
            },
            3_500,
            &mut Entropy(200),
        )
        .unwrap();
    sibling
        .message_history()
        .prepare_delete_draft(
            fixture.local.account_id(),
            fixture.peer.account_id(),
            envelope.delivery_id,
        )
        .unwrap();
    sibling
        .store()
        .message_archive()
        .admit_copied_delete(
            fixture.local.account_id(),
            fixture.peer.account_id(),
            &DmHistoryDelete {
                target: envelope.delivery_id,
                direction: hub_core::wire::ActivityDirection::SENT,
                deleted_at_ms: 4_000,
                ext: Default::default(),
            },
            4_000,
        )
        .unwrap();
    let page = sibling
        .store()
        .message_archive()
        .history_page(
            fixture.local.account_id(),
            0,
            64,
            hub_core::limits::DM_HISTORY_PAGE_BODY_BYTES,
        )
        .unwrap();
    let entry = page
        .entries
        .iter()
        .find(|entry| matches!(entry, hub_store::MessageArchiveHistoryEntry::Delete { .. }))
        .unwrap();
    let wire = sibling
        .message_history()
        .history_entry(&fixture.local.device(1), entry)
        .unwrap();
    (directory, sibling, wire)
}

async fn apply_sibling_delete(
    fixture: &crate::friend_private_decision::lifecycle_tests::AcceptedFixture,
    wire: &hub_core::dm_history::DmHistoryEntry,
) -> Result<bool, DmHistoryError> {
    let context = fixture
        .app
        .authorize_sync_peer(
            fixture.local.account_id(),
            fixture.local.device(1).device_id(),
            1,
            fixture.local.endpoint_id(1),
        )
        .unwrap();
    admission::apply_entry(
        &fixture.app,
        fixture.app.store().local_identity().unwrap().unwrap(),
        &fixture.local.device(0),
        admission::CopySource::Session(&context),
        wire,
    )
    .await
}

#[tokio::test]
async fn sibling_delete_cancels_the_original_devices_real_pending_dm() {
    let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
    let pending = enqueue_pending_dm(&fixture, 210);
    let (_directory, _sibling, wire) = delete_on_sibling(&fixture, &pending);
    send_delete_from_authenticated_sibling(&fixture, &_sibling, &wire).await;
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(pending.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Cancelled
    );
    assert!(
        fixture
            .app
            .store()
            .message_archive()
            .message(fixture.local.account_id(), pending.envelope.delivery_id)
            .unwrap()
            .is_none()
    );
    assert!(!apply_sibling_delete(&fixture, &wire).await.unwrap());
}

#[tokio::test]
async fn sibling_delete_replay_finishes_cancellation_after_tombstone_was_committed() {
    let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
    let pending = enqueue_pending_dm(&fixture, 211);
    let (_directory, _sibling, wire) = delete_on_sibling(&fixture, &pending);
    let hub_core::dm_history::DecodedDmHistoryEntry::Delete(body) = wire.decode().unwrap() else {
        panic!("delete history entry");
    };
    fixture
        .app
        .store()
        .message_archive()
        .admit_copied_delete(
            fixture.local.account_id(),
            fixture.peer.account_id(),
            &body,
            4_000,
        )
        .unwrap();
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(pending.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Pending
    );
    assert!(apply_sibling_delete(&fixture, &wire).await.unwrap());
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(pending.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Cancelled
    );
}

#[tokio::test]
async fn sibling_delete_preserves_terminal_wrong_route_and_incoming_outboxes() {
    let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
    let pending = enqueue_pending_dm(&fixture, 212);
    let (_directory, _sibling, mut wire) = delete_on_sibling(&fixture, &pending);
    wire.peer = AccountId::from_bytes([250; 32]);
    assert!(matches!(
        apply_sibling_delete(&fixture, &wire).await,
        Err(DmHistoryError::Outbox(
            hub_store::OutboxStoreError::EnvelopeMismatch
        ))
    ));
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(pending.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Pending
    );
    wire.peer = fixture.peer.account_id();
    let terminal = fixture
        .app
        .store()
        .outbox()
        .cancel(pending.envelope.delivery_id, 4_001)
        .unwrap();
    apply_sibling_delete(&fixture, &wire).await.unwrap();
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(pending.envelope.delivery_id)
            .unwrap(),
        Some(terminal)
    );
    let unrelated = enqueue_pending_dm(&fixture, 213);
    let mut incoming_id = [214; 16];
    incoming_id[0] = 1;
    let incoming =
        hub_store::dm_id_fixtures::bound_id_with_salt(fixture.peer.account_id(), incoming_id);
    fixture
        .app
        .store()
        .message_archive()
        .admit_copied(
            &fixture.local.device(0),
            fixture.local.account_id(),
            CopiedArchiveMessage {
                sibling_device_id: fixture.local.device(1).device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer.account_id(),
                direction: LocalMessageDirection::Incoming,
                delivery_id: incoming,
                packet_id: PacketId::from_bytes([214; 32]),
                created_at_ms: 4_500,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    incoming,
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "incoming sibling delete test",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                ),
            },
            4_500,
            &mut Entropy(214),
        )
        .unwrap();
    let incoming_delete = hub_core::dm_history::DmHistoryEntry::encode(
        2,
        fixture.peer.account_id(),
        &hub_core::dm_history::DecodedDmHistoryEntry::Delete(DmHistoryDelete {
            target: incoming,
            direction: hub_core::wire::ActivityDirection::RECEIVED,
            deleted_at_ms: 5_000,
            ext: Default::default(),
        }),
    )
    .unwrap();
    apply_sibling_delete(&fixture, &incoming_delete)
        .await
        .unwrap();
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(unrelated.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Pending
    );
}

async fn send_delete_from_authenticated_sibling(
    fixture: &crate::friend_private_decision::lifecycle_tests::AcceptedFixture,
    sibling: &Arc<HubApp>,
    wire: &hub_core::dm_history::DmHistoryEntry,
) {
    use hub_core::{
        bounded::BoundedVec,
        dm_history::{DmHistoryHello, DmHistoryPage, DmHistoryWant},
        message::MessageType,
        wire::WireVersion,
    };
    use hub_net::{HubDialer, read_frame, write_wire_body};
    let sender_endpoint = EndpointConfig::new(
        fixture.local.endpoint_secrets[1].clone(),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let author_endpoint = EndpointConfig::new(
        fixture.local.endpoint_secrets[0].clone(),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let router = HubRouterBuilder::new(author_endpoint.clone())
        .accept_handler(
            HubProtocol::DmHistory,
            DmHistoryHandler::new(
                Arc::clone(&fixture.app),
                fixture.app.store().local_identity().unwrap().unwrap(),
                fixture.local.device(0),
                DmHistorySessionConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let connection = HubDialer::new(HubProtocol::DmHistory)
        .connect(&sender_endpoint, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let deadline = std::time::Duration::from_secs(10);
    let (log_id, head_seq) = sibling.store().message_archive().history_log().unwrap();
    write_wire_body(
        stream.send_mut(),
        &DmHistoryHello {
            version: WireVersion::new(),
            log_id,
            head_seq,
            ext: Default::default(),
        },
        deadline,
    )
    .await
    .unwrap();
    let hello: DmHistoryHello =
        read_frame(stream.recv_mut(), &[MessageType::DmHistoryHello], deadline)
            .await
            .unwrap()
            .decode()
            .unwrap();
    write_wire_body(
        stream.send_mut(),
        &DmHistoryWant {
            version: WireVersion::new(),
            log_id: hello.log_id,
            after_seq: hello.head_seq,
            max_entries: 64,
            ext: Default::default(),
        },
        deadline,
    )
    .await
    .unwrap();
    let mut answered = false;
    let mut received = false;
    while !(answered && received) {
        let frame = read_frame(
            stream.recv_mut(),
            &[MessageType::DmHistoryWant, MessageType::DmHistoryPage],
            deadline,
        )
        .await
        .unwrap();
        match frame.header().message_type() {
            MessageType::DmHistoryWant => {
                let want: DmHistoryWant = frame.decode().unwrap();
                assert_eq!(want.after_seq, 0);
                write_wire_body(
                    stream.send_mut(),
                    &DmHistoryPage {
                        version: WireVersion::new(),
                        log_id,
                        entries: BoundedVec::new(vec![wire.clone()]).unwrap(),
                        next_seq: head_seq,
                        head_seq,
                        ext: Default::default(),
                    },
                    deadline,
                )
                .await
                .unwrap();
                answered = true;
            }
            MessageType::DmHistoryPage => {
                received = true;
            }
            _ => unreachable!("bounded history frame"),
        }
    }
    stream.finish_request().unwrap();
    stream.recv_mut().read_to_end(0).await.unwrap();
    router.shutdown().await.unwrap();
}

/// A copied reactor set of one emoji (`present`) or the empty set. The fixture's revision is its
/// `time`, so a later `time` supersedes an earlier one.
fn copied_reaction(
    target: DeliveryId,
    reactor: AccountId,
    source: u8,
    time: u64,
    present: bool,
) -> hub_core::dm_history::DmHistoryReaction {
    hub_core::dm_history::DmHistoryReaction {
        target,
        reactor,
        reaction_delivery_id: DeliveryId::from_bytes([source; 16]),
        emojis: if present {
            vec![hub_core::channel_reaction::ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
        } else {
            Vec::new()
        }
        .try_into()
        .unwrap(),
        revision: time,
        reacted_at_ms: time,
        ext: Default::default(),
    }
}
#[tokio::test]
async fn reaction_winner_reaches_real_sibling_with_local_sealing_and_durable_cursor() {
    let fixture = Fixture::new().await;
    let target = fixture.message(1, 117, LocalMessageDirection::Outgoing);
    let added = copied_reaction(target, fixture.peer, 118, 4000, true);
    assert!(
        fixture.apps[1]
            .store()
            .message_archive()
            .admit_copied_reaction(
                &fixture.devices[1],
                fixture.account,
                fixture.peer,
                &added,
                5000,
                &mut Entropy(121)
            )
            .unwrap()
    );
    let remote_log = fixture.apps[1]
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .0;
    assert!(fixture.sync().await.converged);
    let cursor = fixture.apps[0]
        .store()
        .message_archive()
        .history_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            remote_log,
        )
        .unwrap();
    assert!(cursor > 0);
    let page = fixture.apps[0]
        .store()
        .message_archive()
        .history_page(fixture.account, 0, 64, usize::MAX)
        .unwrap();
    let reaction = page
        .entries
        .iter()
        .find_map(|entry| {
            if let hub_store::MessageArchiveHistoryEntry::Reaction { reaction, .. } = entry {
                Some(reaction)
            } else {
                None
            }
        })
        .unwrap();
    assert!(
        !reaction
            .open(&fixture.devices[0])
            .unwrap()
            .emojis
            .is_empty()
    );
    assert!(reaction.open(&fixture.devices[1]).is_err());
    let opened = fixture.apps[0]
        .message_history()
        .page(&fixture.devices[0], fixture.account, fixture.peer, None, 64)
        .unwrap();
    let target_message = opened
        .messages
        .iter()
        .find(|message| message.delivery_id == target)
        .unwrap();
    assert_eq!(
        target_message.reactions,
        vec![crate::ConversationReaction {
            emoji: "👍".to_owned(),
            reactors: vec![fixture.peer],
        }]
    );

    assert!(fixture.sync().await.converged);
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                remote_log
            )
            .unwrap(),
        cursor
    );
    let removed = copied_reaction(target, fixture.peer, 119, 4001, false);
    assert!(
        fixture.apps[1]
            .store()
            .message_archive()
            .admit_copied_reaction(
                &fixture.devices[1],
                fixture.account,
                fixture.peer,
                &removed,
                5001,
                &mut Entropy(122)
            )
            .unwrap()
    );
    assert!(fixture.sync().await.converged);
    let next = fixture.apps[0]
        .store()
        .message_archive()
        .history_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            remote_log,
        )
        .unwrap();
    assert!(next > cursor);
    let page = fixture.apps[0]
        .store()
        .message_archive()
        .history_page(fixture.account, 0, 64, usize::MAX)
        .unwrap();
    let reactions = page
        .entries
        .iter()
        .filter_map(|entry| {
            if let hub_store::MessageArchiveHistoryEntry::Reaction { reaction, .. } = entry {
                Some(reaction)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(reactions.len(), 1);
    assert!(
        reactions[0]
            .open(&fixture.devices[0])
            .unwrap()
            .emojis
            .is_empty()
    );
    let opened = fixture.apps[0]
        .message_history()
        .page(&fixture.devices[0], fixture.account, fixture.peer, None, 64)
        .unwrap();
    assert!(
        opened
            .messages
            .iter()
            .find(|message| message.delivery_id == target)
            .unwrap()
            .reactions
            .is_empty(),
        "the real sibling removal updates the opened conversation DTO"
    );

    let context = fixture.apps[0]
        .authorize_sync_peer(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
        )
        .unwrap();
    let outsider = AccountId::from_bytes([98; 32]);
    assert_ne!(outsider, fixture.account);
    assert_ne!(outsider, fixture.peer);
    let invalid = hub_core::dm_history::DmHistoryEntry::encode(
        next + 1,
        fixture.peer,
        &hub_core::dm_history::DecodedDmHistoryEntry::Reaction(copied_reaction(
            target, outsider, 120, 4002, true,
        )),
    )
    .unwrap();
    assert!(matches!(
        admission::apply_entry(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0],
            admission::CopySource::Session(&context),
            &invalid
        )
        .await,
        Err(DmHistoryError::InvalidPage(_))
    ));
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                remote_log
            )
            .unwrap(),
        next
    );
    fixture.router.shutdown().await.unwrap();
}
#[tokio::test]
async fn reaction_ciphertext_failure_during_real_sync_preserves_cursor_and_committed_original() {
    let fixture = Fixture::new().await;
    let target = fixture.message(1, 117, LocalMessageDirection::Outgoing);
    assert!(fixture.sync().await.converged);
    let remote_log = fixture.apps[1]
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .0;
    let cursor = fixture.apps[0]
        .store()
        .message_archive()
        .history_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            remote_log,
        )
        .unwrap();
    let old = copied_reaction(target, fixture.peer, 118, 4000, true);
    // Deliberately seed this repository with another device's sealed row. The
    // receiver's current authorized device must refuse it before consuming a page.
    fixture.apps[0]
        .store()
        .message_archive()
        .admit_copied_reaction(
            &fixture.devices[1],
            fixture.account,
            fixture.peer,
            &old,
            5000,
            &mut Entropy(121),
        )
        .unwrap();
    let newer = copied_reaction(target, fixture.peer, 119, 4001, false);
    fixture.apps[1]
        .store()
        .message_archive()
        .admit_copied_reaction(
            &fixture.devices[1],
            fixture.account,
            fixture.peer,
            &newer,
            5001,
            &mut Entropy(122),
        )
        .unwrap();
    assert!(fixture.try_sync().await.is_err());
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                remote_log
            )
            .unwrap(),
        cursor
    );
    let page = fixture.apps[0]
        .store()
        .message_archive()
        .history_page(fixture.account, 0, 64, usize::MAX)
        .unwrap();
    let reaction = page
        .entries
        .iter()
        .find_map(|entry| {
            if let hub_store::MessageArchiveHistoryEntry::Reaction { reaction, .. } = entry {
                Some(reaction)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(reaction.delivery_id(), old.reaction_delivery_id);
    assert!(reaction.open(&fixture.devices[0]).is_err());
    assert!(
        !reaction
            .open(&fixture.devices[1])
            .unwrap()
            .emojis
            .is_empty()
    );
    fixture.router.shutdown().await.unwrap();
}

async fn send_unknown_history_page(
    fixture: &Fixture,
    entry: hub_core::dm_history::DmHistoryEntry,
    log_id: [u8; 16],
) {
    use hub_core::{
        bounded::BoundedVec,
        dm_history::{DmHistoryHello, DmHistoryPage, DmHistoryWant},
        message::MessageType,
        wire::WireVersion,
    };
    use hub_net::{HubDialer, read_frame, write_wire_body};
    let router = HubRouterBuilder::new(fixture.endpoints[0].clone())
        .accept_handler(
            HubProtocol::DmHistory,
            DmHistoryHandler::new(
                Arc::clone(&fixture.apps[0]),
                fixture.identities[0],
                Arc::clone(&fixture.devices[0]),
                DmHistorySessionConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let connection = HubDialer::new(HubProtocol::DmHistory)
        .connect(&fixture.endpoints[1], router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let deadline = std::time::Duration::from_secs(10);
    write_wire_body(
        stream.send_mut(),
        &DmHistoryHello {
            version: WireVersion::new(),
            log_id,
            head_seq: entry.seq,
            ext: Default::default(),
        },
        deadline,
    )
    .await
    .unwrap();
    let hello: DmHistoryHello =
        read_frame(stream.recv_mut(), &[MessageType::DmHistoryHello], deadline)
            .await
            .unwrap()
            .decode()
            .unwrap();
    write_wire_body(
        stream.send_mut(),
        &DmHistoryWant {
            version: WireVersion::new(),
            log_id: hello.log_id,
            after_seq: hello.head_seq,
            max_entries: 64,
            ext: Default::default(),
        },
        deadline,
    )
    .await
    .unwrap();
    let mut answered = false;
    let mut received = false;
    while !(answered && received) {
        let frame = read_frame(
            stream.recv_mut(),
            &[MessageType::DmHistoryWant, MessageType::DmHistoryPage],
            deadline,
        )
        .await
        .unwrap();
        match frame.header().message_type() {
            MessageType::DmHistoryWant => {
                let want: DmHistoryWant = frame.decode().unwrap();
                assert_eq!(want.after_seq, 0);
                write_wire_body(
                    stream.send_mut(),
                    &DmHistoryPage {
                        version: WireVersion::new(),
                        log_id,
                        entries: BoundedVec::new(vec![entry.clone()]).unwrap(),
                        next_seq: entry.seq,
                        head_seq: entry.seq,
                        ext: Default::default(),
                    },
                    deadline,
                )
                .await
                .unwrap();
                answered = true;
            }
            MessageType::DmHistoryPage => received = true,
            _ => unreachable!(),
        }
    }
    stream.finish_request().unwrap();
    stream.recv_mut().read_to_end(0).await.unwrap();
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_history_page_parks_sealed_bytes_and_replays_once_its_kind_is_known() {
    use hub_core::{
        bounded::BoundedBytes,
        dm_history::{DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryEntryKind},
    };
    use hub_crypto::local_history::{LocalHistoryScope, SealedLocalHistory};
    use hub_store::{ParkedUnknownCategory, PreparedParkedHistory};
    let fixture = Fixture::new().await;
    let log = [211; 16];
    let unknown = DmHistoryEntry {
        seq: 1,
        peer: fixture.peer,
        kind: postcard::from_bytes::<DmHistoryEntryKind>(&[9]).unwrap(),
        payload: BoundedBytes::new(b"future-history-payload-exact".to_vec()).unwrap(),
    };
    send_unknown_history_page(&fixture, unknown.clone(), log).await;
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(fixture.account, fixture.devices[1].device_id(), 1, log)
            .unwrap(),
        1
    );
    let rows = fixture.apps[0]
        .store()
        .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].format_level, hub_core::FORMAT_LEVEL);
    assert!(
        !rows[0]
            .bytes
            .windows(unknown.payload.as_slice().len())
            .any(|bytes| bytes == unknown.payload.as_slice())
    );
    let sealed = SealedLocalHistory::decode(&rows[0].bytes).unwrap();
    assert_eq!(sealed.open(&fixture.devices[0]).unwrap(), unknown);
    assert!(sealed.open(&fixture.devices[1]).is_err());
    // Simulate the real level seam: the now-known kind six was encrypted by a
    // reader one level below this build. No new kind or wire id is invented.
    let target = fixture.message(0, 117, LocalMessageDirection::Outgoing);
    let known = DmHistoryEntry::encode(
        2,
        fixture.peer,
        &DecodedDmHistoryEntry::Reaction(copied_reaction(target, fixture.peer, 118, 4000, true)),
    )
    .unwrap();
    let scope = LocalHistoryScope {
        account: fixture.account,
        local_device: fixture.devices[0].device_id(),
        local_generation: 1,
        sibling_device: fixture.devices[1].device_id(),
        sibling_generation: 1,
        sibling_endpoint: IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
        log_id: log,
        seq: 2,
        peer: fixture.peer,
    };
    let prepared = PreparedParkedHistory::new(
        &fixture.devices[0],
        scope,
        &known,
        5000,
        hub_core::FORMAT_LEVEL.saturating_sub(1),
        &mut Entropy(221),
    )
    .unwrap();
    let legacy_unknown = DmHistoryEntry {
        seq: 3,
        ..unknown.clone()
    };
    let prepared_unknown = PreparedParkedHistory::new(
        &fixture.devices[0],
        LocalHistoryScope { seq: 3, ..scope },
        &legacy_unknown,
        5001,
        hub_core::FORMAT_LEVEL.saturating_sub(1),
        &mut Entropy(222),
    )
    .unwrap();
    fixture.apps[0]
        .store()
        .park_history_and_record_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            log,
            3,
            &fixture.identities[0],
            &fixture.apps[0]
                .validated_sync_frontier(
                    &fixture.apps[0]
                        .authorize_sync_peer(
                            fixture.account,
                            fixture.devices[1].device_id(),
                            1,
                            IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
                        )
                        .unwrap(),
                )
                .unwrap(),
            vec![prepared, prepared_unknown],
        )
        .unwrap();
    let mut expected_remaining = fixture.apps[0]
        .store()
        .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
        .unwrap()
        .into_iter()
        .filter(|row| SealedLocalHistory::decode(&row.bytes).unwrap().scope().seq != 2)
        .collect::<Vec<_>>();
    for row in &mut expected_remaining {
        row.format_level = hub_core::FORMAT_LEVEL;
    }
    let Fixture {
        _dirs: dirs,
        router,
        apps,
        devices,
        identities,
        account,
        peer,
        ..
    } = fixture;
    router.shutdown().await.unwrap();
    drop(apps);
    let receiver = Arc::new(HubApp::open(Some(dirs[0].path())).unwrap());
    let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
    receiver
        .rebuild_account(account, &[descriptor.body])
        .unwrap();
    receiver.rebuild_account_view(account).unwrap();
    super::parked::replay_parked_history(&receiver, identities[0], &devices[0])
        .await
        .unwrap();
    let remaining = receiver
        .store()
        .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, peer)
        .unwrap();
    assert_eq!(
        remaining, expected_remaining,
        "current and older unknown ciphertexts remain byte-for-byte; only the older format is raised"
    );
    assert_eq!(
        receiver
            .store()
            .message_archive()
            .history_cursor(account, devices[1].device_id(), 1, log)
            .unwrap(),
        3
    );
    let opened = receiver
        .message_history()
        .page(&devices[0], account, peer, None, 64)
        .unwrap();
    assert_eq!(
        opened
            .messages
            .iter()
            .find(|m| m.delivery_id == target)
            .unwrap()
            .reactions,
        vec![crate::ConversationReaction {
            emoji: "👍".to_owned(),
            reactors: vec![peer]
        }]
    );
    let head = receiver.store().message_archive().history_log().unwrap();
    super::parked::replay_parked_history(&receiver, identities[0], &devices[0])
        .await
        .unwrap();
    assert_eq!(
        receiver.store().message_archive().history_log().unwrap(),
        head,
        "settled known entry never replays twice"
    );
    assert_eq!(
        receiver
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, peer)
            .unwrap(),
        expected_remaining
    );
}

/// P-FORWARD-COMPAT: a sibling's copy of a message whose hyphenated content
/// type this build does not know is refused at admission, parked as an
/// unknown row past the page cursor, and is a normal message once the build
/// knows the type -- simulated the way the parked-row tests here do, by
/// re-sealing the same logical row under a lower format.
#[tokio::test]
async fn unknown_sibling_message_type_parks_and_replays_once_the_build_knows_it() {
    use hub_core::{
        bounded::BoundedBytes,
        direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
        dm_history::{DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryMessage},
        wire::{ActivityDirection, ContentType},
    };
    use hub_crypto::local_history::SealedLocalHistory;
    use hub_store::{ParkedUnknownCategory, PreparedParkedHistory};
    let fixture = Fixture::new().await;
    let log = [0x9c; 16];
    let delivery = hub_store::dm_id_fixtures::bound_id(fixture.peer, 0x9c);
    let message = |content_type: &str, body: Vec<u8>| {
        DmHistoryEntry::encode(
            1,
            fixture.peer,
            &DecodedDmHistoryEntry::Message(DmHistoryMessage {
                direction: ActivityDirection::RECEIVED,
                delivery_id: delivery,
                packet_id: PacketId::from_bytes([0x9c; 32]),
                created_at_ms: 2_500,
                content_type: ContentType::new(content_type.to_owned()).unwrap(),
                body: BoundedBytes::new(body).unwrap(),
                ext: Default::default(),
            }),
        )
        .unwrap()
    };
    let unknown = message(
        "application/vnd.hub.direct-message.poll.v1",
        b"a newer kind".to_vec(),
    );
    send_unknown_history_page(&fixture, unknown, log).await;
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(fixture.account, fixture.devices[1].device_id(), 1, log)
            .unwrap(),
        1,
        "the cursor moves past the unknown row"
    );
    let rows = fixture.apps[0]
        .store()
        .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].format_level, hub_core::FORMAT_LEVEL);
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, delivery)
            .unwrap()
            .is_none(),
        "an unknown message type is not archived as a message yet"
    );

    // The older sibling kept the sealed row. The build that knows the type
    // re-seals the same logical row under a lower format, the seam the
    // parked-row tests use; it now archives as a normal message.
    let sealed = SealedLocalHistory::decode(&rows[0].bytes).unwrap();
    let scope = sealed.scope();
    fixture.apps[0]
        .store()
        .remove_parked_unknown(&rows[0].key)
        .unwrap();
    let known = message(
        DIRECT_MESSAGE_CONTENT_TYPE,
        DirectMessage::encode_text(
            "a newer kind",
            None,
            hub_store::dm_id_fixtures::fixture_salt(0x9c),
        )
        .unwrap(),
    );
    let prepared = PreparedParkedHistory::new(
        &fixture.devices[0],
        scope,
        &known,
        5_000,
        hub_core::FORMAT_LEVEL.saturating_sub(1),
        &mut Entropy(0x9d),
    )
    .unwrap();
    let context = fixture.apps[0]
        .authorize_sync_peer(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
        )
        .unwrap();
    let frontier = fixture.apps[0].validated_sync_frontier(&context).unwrap();
    fixture.apps[0]
        .store()
        .park_history_and_record_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            log,
            1,
            &fixture.identities[0],
            &frontier,
            vec![prepared],
        )
        .unwrap();
    super::parked::replay_parked_history(
        &fixture.apps[0],
        fixture.identities[0],
        &fixture.devices[0],
    )
    .await
    .unwrap();
    let page = fixture.apps[0]
        .message_history()
        .page(&fixture.devices[0], fixture.account, fixture.peer, None, 10)
        .unwrap();
    let message = page
        .messages
        .iter()
        .find(|message| message.delivery_id == delivery)
        .expect("the parked row is a normal message now");
    assert_eq!(message.text, "a newer kind");
    assert!(!message.unreadable);
    assert!(
        fixture.apps[0]
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
            .unwrap()
            .is_empty(),
        "the replayed row is gone"
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn parked_history_refused_source_and_changed_device_preserve_original_and_cursor() {
    use hub_core::dm_history::{DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryRead};
    use hub_crypto::local_history::LocalHistoryScope;
    use hub_store::{ParkedUnknownCategory, PreparedParkedHistory};
    let fixture = Fixture::new().await;
    let log = [222; 16];
    let entry = DmHistoryEntry::encode(
        1,
        fixture.peer,
        &DecodedDmHistoryEntry::Read(DmHistoryRead {
            through_created_at_ms: 1000,
            ext: Default::default(),
        }),
    )
    .unwrap();
    let scope = LocalHistoryScope {
        account: fixture.account,
        local_device: fixture.devices[0].device_id(),
        local_generation: 1,
        sibling_device: fixture.devices[1].device_id(),
        sibling_generation: 2,
        sibling_endpoint: IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
        log_id: log,
        seq: 1,
        peer: fixture.peer,
    };
    let prepared = PreparedParkedHistory::new(
        &fixture.devices[0],
        scope,
        &entry,
        5000,
        hub_core::FORMAT_LEVEL.saturating_sub(1),
        &mut Entropy(222),
    )
    .unwrap();
    fixture.apps[0]
        .store()
        .park_history_and_record_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            2,
            log,
            1,
            &fixture.identities[0],
            &fixture.apps[0]
                .validated_sync_frontier(
                    &fixture.apps[0]
                        .authorize_sync_peer(
                            fixture.account,
                            fixture.devices[1].device_id(),
                            1,
                            IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
                        )
                        .unwrap(),
                )
                .unwrap(),
            vec![prepared],
        )
        .unwrap();
    let rows = fixture.apps[0]
        .store()
        .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
        .unwrap();
    assert!(
        super::parked::replay_parked_history(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0]
        )
        .await
        .is_ok()
    );
    assert!(
        super::parked::replay_parked_history(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[1]
        )
        .await
        .is_err()
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
            .unwrap(),
        rows
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(fixture.account, fixture.devices[1].device_id(), 2, log)
            .unwrap(),
        1
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_log()
            .unwrap()
            .1,
        0
    );
    fixture.router.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn parked_history_owned_replay_cancellation_joins_held_delete_lock_without_settling_original()
{
    use hub_core::dm_history::{DecodedDmHistoryEntry, DmHistoryEntry};
    use hub_crypto::local_history::LocalHistoryScope;
    use hub_store::{ParkedUnknownCategory, PreparedParkedHistory};
    let fixture = Fixture::new().await;
    let target = fixture.message(0, 117, LocalMessageDirection::Outgoing);
    let log = [223; 16];
    let entry = DmHistoryEntry::encode(
        1,
        fixture.peer,
        &DecodedDmHistoryEntry::Delete(DmHistoryDelete {
            target,
            direction: hub_core::wire::ActivityDirection::SENT,
            deleted_at_ms: 4000,
            ext: Default::default(),
        }),
    )
    .unwrap();
    let scope = LocalHistoryScope {
        account: fixture.account,
        local_device: fixture.devices[0].device_id(),
        local_generation: 1,
        sibling_device: fixture.devices[1].device_id(),
        sibling_generation: 1,
        sibling_endpoint: IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
        log_id: log,
        seq: 1,
        peer: fixture.peer,
    };
    let prepared = PreparedParkedHistory::new(
        &fixture.devices[0],
        scope,
        &entry,
        5000,
        hub_core::FORMAT_LEVEL.saturating_sub(1),
        &mut Entropy(223),
    )
    .unwrap();
    fixture.apps[0]
        .store()
        .park_history_and_record_cursor(
            fixture.account,
            fixture.devices[1].device_id(),
            1,
            log,
            1,
            &fixture.identities[0],
            &fixture.apps[0]
                .validated_sync_frontier(
                    &fixture.apps[0]
                        .authorize_sync_peer(
                            fixture.account,
                            fixture.devices[1].device_id(),
                            1,
                            IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
                        )
                        .unwrap(),
                )
                .unwrap(),
            vec![prepared],
        )
        .unwrap();
    let original = fixture.apps[0]
        .store()
        .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
        .unwrap();
    let delivery_lock = fixture.apps[0].delivery_lock(target).unwrap();
    let held = delivery_lock.lock().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let ready = Arc::new(tokio::sync::Notify::new());
    let worker = {
        let app = Arc::clone(&fixture.apps[0]);
        let device = Arc::clone(&fixture.devices[0]);
        let identity = fixture.identities[0];
        let stopped = cancel.clone();
        let ready = Arc::clone(&ready);
        tokio::spawn(async move {
            super::parked::replay_with_cancel(&app, identity, &device, stopped, Some(ready)).await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), ready.notified())
        .await
        .unwrap();
    cancel.cancel();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(10), worker)
            .await
            .unwrap()
            .unwrap(),
        Err(DmHistoryError::Cancelled)
    ));
    assert_eq!(
        fixture.apps[0]
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
            .unwrap(),
        original
    );
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, target)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        fixture.apps[0]
            .store()
            .message_archive()
            .history_cursor(fixture.account, fixture.devices[1].device_id(), 1, log)
            .unwrap(),
        1
    );
    drop(held);
    super::parked::replay_parked_history(
        &fixture.apps[0],
        fixture.identities[0],
        &fixture.devices[0],
    )
    .await
    .unwrap();
    assert!(
        fixture.apps[0]
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
            .unwrap()
            .is_empty()
    );
    assert!(
        fixture.apps[0]
            .store()
            .message_archive()
            .message(fixture.account, target)
            .unwrap()
            .is_none()
    );
    fixture.router.shutdown().await.unwrap();
}

// Preparation and App revalidation succeed; a real independent mutation then
// wins before the final Store writer. No page/ciphertext/cursor is consumed.
#[tokio::test]
async fn parked_unknown_final_writer_rejects_real_revocation_or_identity_replacement() {
    use hub_core::{
        bounded::BoundedBytes,
        dm_history::{DmHistoryEntry, DmHistoryEntryKind},
    };
    use hub_crypto::local_history::LocalHistoryScope;
    use hub_store::{MessageArchiveStoreError, ParkedUnknownCategory, PreparedParkedHistory};
    for mutation in 0..2 {
        let fixture = Fixture::new().await;
        let target = fixture.message(0, 117, LocalMessageDirection::Outgoing);
        let context = fixture.apps[0]
            .authorize_sync_peer(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
            )
            .unwrap();
        let guard = fixture.apps[0].validated_sync_frontier(&context).unwrap();
        let log = [224; 16];
        let scope = LocalHistoryScope {
            account: fixture.account,
            local_device: fixture.devices[0].device_id(),
            local_generation: 1,
            sibling_device: fixture.devices[1].device_id(),
            sibling_generation: 1,
            sibling_endpoint: IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
            log_id: log,
            seq: 1,
            peer: fixture.peer,
        };
        let entry = DmHistoryEntry {
            seq: 1,
            peer: fixture.peer,
            kind: postcard::from_bytes::<DmHistoryEntryKind>(&[9]).unwrap(),
            payload: BoundedBytes::new(b"exact unknown prior original".to_vec()).unwrap(),
        };
        let old = PreparedParkedHistory::new(
            &fixture.devices[0],
            scope,
            &entry,
            5000,
            hub_core::FORMAT_LEVEL.saturating_sub(1),
            &mut Entropy(224),
        )
        .unwrap();
        fixture.apps[0]
            .store()
            .park_history_and_record_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                log,
                1,
                &fixture.identities[0],
                &guard,
                vec![old],
            )
            .unwrap();
        let originals = fixture.apps[0]
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
            .unwrap();
        let entry = DmHistoryEntry { seq: 2, ..entry };
        let next = PreparedParkedHistory::new(
            &fixture.devices[0],
            LocalHistoryScope { seq: 2, ..scope },
            &entry,
            5001,
            hub_core::FORMAT_LEVEL,
            &mut Entropy(225),
        )
        .unwrap();
        authorization::revalidate(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0],
            &context,
        )
        .unwrap();
        let guard = fixture.apps[0].validated_sync_frontier(&context).unwrap();
        let marker_path = fixture._dirs[0].path().join("identity.current");
        let original_marker = std::fs::read(&marker_path).unwrap();
        if mutation == 0 {
            let root = AccountMnemonic::import(MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let frontier = fixture.apps[0]
                .store()
                .governance()
                .frontier(fixture.account)
                .unwrap();
            let revoked = root
                .revoke_device(
                    fixture.devices[1].device_id(),
                    1,
                    0,
                    None,
                    GovernanceRefs::new(frontier.clone()).unwrap(),
                    1,
                )
                .unwrap();
            fixture.apps[0]
                .store()
                .governance()
                .append(&revoked, &frontier)
                .unwrap();
        } else {
            // Another real installed same-account device marker replaces this
            // one after preparation. No fabricated selector or marker encoding:
            // its own opened bytes, sealed under this folder's key (ADR 0067).
            let replacement = hub_store::read_identity_file_for_test(
                &fixture._dirs[1].path().join("identity.current"),
            );
            assert_ne!(
                replacement,
                hub_store::read_identity_file_for_test(&marker_path)
            );
            hub_store::write_identity_file_for_test(&marker_path, &replacement);
        }
        assert!(matches!(
            fixture.apps[0].store().park_history_and_record_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                log,
                2,
                &fixture.identities[0],
                &guard,
                vec![next]
            ),
            Err(MessageArchiveStoreError::PreparedStateChanged)
        ));
        assert_eq!(
            fixture.apps[0]
                .store()
                .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
                .unwrap(),
            originals
        );
        assert_eq!(
            fixture.apps[0]
                .store()
                .message_archive()
                .history_cursor(fixture.account, fixture.devices[1].device_id(), 1, log)
                .unwrap(),
            1
        );
        assert!(
            fixture.apps[0]
                .store()
                .message_archive()
                .message(fixture.account, target)
                .unwrap()
                .is_some(),
            "known rows committed before the page remain replayable"
        );
        if mutation == 1 {
            std::fs::write(marker_path, original_marker).unwrap();
        }
        fixture.router.shutdown().await.unwrap();
    }
}

/// Real signed sibling provenance is independently corroborated per retained row.
#[tokio::test]
async fn parked_history_revoked_or_corrupt_oldest_does_not_block_current_sibling_after_restart() {
    use hub_core::dm_history::{DecodedDmHistoryEntry, DmHistoryEntry};
    use hub_crypto::local_history::LocalHistoryScope;
    use hub_store::{ParkedUnknownCategory, PreparedParkedHistory};
    for corrupt in [false, true] {
        let fixture = Fixture::new().await;
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let sibling = DeviceKeyBundle::generate(1, &mut Entropy(150)).unwrap();
        let endpoint = IrohEndpointSecret::from_bytes([62; 32]).endpoint_id();
        let frontier = fixture.apps[0]
            .store()
            .governance()
            .frontier(fixture.account)
            .unwrap();
        let authorized = root
            .authorize_device(
                &sibling,
                endpoint,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                1,
            )
            .unwrap();
        fixture.apps[0]
            .store()
            .governance()
            .append(&authorized, &frontier)
            .unwrap();
        let descriptor = AccountDocumentDescriptor::account_core(fixture.account).unwrap();
        fixture.apps[0]
            .rebuild_account(fixture.account, &[descriptor.body])
            .unwrap();
        fixture.apps[0]
            .rebuild_account_view(fixture.account)
            .unwrap();
        assert_ne!(sibling.device_id(), fixture.devices[1].device_id());
        let target = fixture.message(0, 119, LocalMessageDirection::Outgoing);
        let old_log = [230; 16];
        let current_log = [231; 16];
        for (source, source_endpoint, log, at, marker) in [
            (
                fixture.devices[1].device_id(),
                IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes()),
                old_log,
                5000,
                120,
            ),
            (sibling.device_id(), endpoint, current_log, 5001, 121),
        ] {
            let entry = DmHistoryEntry::encode(
                1,
                fixture.peer,
                &DecodedDmHistoryEntry::Reaction(copied_reaction(
                    target,
                    fixture.peer,
                    marker,
                    4000 + u64::from(marker),
                    true,
                )),
            )
            .unwrap();
            let prepared = PreparedParkedHistory::new(
                &fixture.devices[0],
                LocalHistoryScope {
                    account: fixture.account,
                    local_device: fixture.devices[0].device_id(),
                    local_generation: 1,
                    sibling_device: source,
                    sibling_generation: 1,
                    sibling_endpoint: source_endpoint,
                    log_id: log,
                    seq: 1,
                    peer: fixture.peer,
                },
                &entry,
                at,
                hub_core::FORMAT_LEVEL.saturating_sub(1),
                &mut Entropy(marker),
            )
            .unwrap();
            let context = fixture.apps[0]
                .authorize_sync_peer(fixture.account, source, 1, source_endpoint)
                .unwrap();
            fixture.apps[0]
                .store()
                .park_history_and_record_cursor(
                    fixture.account,
                    source,
                    1,
                    log,
                    1,
                    &fixture.identities[0],
                    &fixture.apps[0].validated_sync_frontier(&context).unwrap(),
                    vec![prepared],
                )
                .unwrap();
        }
        let mut originals = fixture.apps[0]
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
            .unwrap();
        assert_eq!(originals.len(), 2);
        assert_eq!(originals[0].key.parked_at_ms, 5000);
        if !corrupt {
            let frontier = fixture.apps[0]
                .store()
                .governance()
                .frontier(fixture.account)
                .unwrap();
            let revoked = root
                .revoke_device(
                    fixture.devices[1].device_id(),
                    1,
                    0,
                    None,
                    GovernanceRefs::new(frontier.clone()).unwrap(),
                    2,
                )
                .unwrap();
            fixture.apps[0]
                .store()
                .governance()
                .append(&revoked, &frontier)
                .unwrap();
        }
        let Fixture {
            _dirs: dirs,
            router,
            apps,
            devices,
            identities,
            account,
            peer,
            ..
        } = fixture;
        router.shutdown().await.unwrap();
        drop(apps);
        if corrupt {
            // Keep the complete bounded wrapper/scope and damage only AEAD.
            *originals[0].bytes.last_mut().unwrap() ^= 1;
            let row = &originals[0];
            let key = [
                vec![2],
                peer.as_bytes().to_vec(),
                row.key.parked_at_ms.to_be_bytes().to_vec(),
                row.key.item.to_vec(),
            ]
            .concat();
            let value = [row.format_level.to_be_bytes().to_vec(), row.bytes.clone()].concat();
            let database =
                hub_store::open_database_file(dirs[0].path().join("hub.redb"), false).unwrap();
            let write = database.begin_write().unwrap();
            write
                .open_table(redb::TableDefinition::<&[u8], &[u8]>::new("parked_unknown"))
                .unwrap()
                .insert(key.as_slice(), value.as_slice())
                .unwrap();
            write.commit().unwrap();
            drop(database);
        }
        for _restart in 0..2 {
            let app = Arc::new(HubApp::open(Some(dirs[0].path())).unwrap());
            let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
            app.rebuild_account(account, &[descriptor.body]).unwrap();
            app.rebuild_account_view(account).unwrap();
            super::parked::replay_parked_history(&app, identities[0], &devices[0])
                .await
                .unwrap();
            assert_eq!(
                app.store()
                    .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, peer)
                    .unwrap(),
                vec![originals[0].clone()],
                "refused/corrupt original and its format survive; independent current row settles"
            );
            for (source, log) in [
                (devices[1].device_id(), old_log),
                (sibling.device_id(), current_log),
            ] {
                assert_eq!(
                    app.store()
                        .message_archive()
                        .history_cursor(account, source, 1, log)
                        .unwrap(),
                    1
                );
            }
            let opened = app
                .message_history()
                .page(&devices[0], account, peer, None, 64)
                .unwrap();
            assert_eq!(
                opened
                    .messages
                    .iter()
                    .find(|m| m.delivery_id == target)
                    .unwrap()
                    .reactions,
                vec![crate::ConversationReaction {
                    emoji: "👍".to_owned(),
                    reactors: vec![peer]
                }]
            );
            let head = app.store().message_archive().history_log().unwrap();
            super::parked::replay_parked_history(&app, identities[0], &devices[0])
                .await
                .unwrap();
            assert_eq!(
                app.store().message_archive().history_log().unwrap(),
                head,
                "the later valid sibling row is applied only once"
            );
        }
    }
}

#[tokio::test]
async fn parked_history_committed_change_notifies_even_when_source_changes_before_settlement() {
    use hub_core::dm_history::{DecodedDmHistoryEntry, DmHistoryEntry};
    use hub_crypto::local_history::LocalHistoryScope;
    use hub_store::{ParkedUnknownCategory, PreparedParkedHistory};
    for change_source in [false, true] {
        let fixture = Fixture::new().await;
        let target = fixture.message(0, 122, LocalMessageDirection::Outgoing);
        let log = [232; 16];
        let endpoint = IrohEndpointId::from_bytes(*fixture.endpoints[1].id().as_bytes());
        let entry = DmHistoryEntry::encode(
            1,
            fixture.peer,
            &DecodedDmHistoryEntry::Reaction(copied_reaction(
                target,
                fixture.peer,
                123,
                4000,
                true,
            )),
        )
        .unwrap();
        let prepared = PreparedParkedHistory::new(
            &fixture.devices[0],
            LocalHistoryScope {
                account: fixture.account,
                local_device: fixture.devices[0].device_id(),
                local_generation: 1,
                sibling_device: fixture.devices[1].device_id(),
                sibling_generation: 1,
                sibling_endpoint: endpoint,
                log_id: log,
                seq: 1,
                peer: fixture.peer,
            },
            &entry,
            5000,
            hub_core::FORMAT_LEVEL.saturating_sub(1),
            &mut Entropy(233),
        )
        .unwrap();
        let context = fixture.apps[0]
            .authorize_sync_peer(fixture.account, fixture.devices[1].device_id(), 1, endpoint)
            .unwrap();
        fixture.apps[0]
            .store()
            .park_history_and_record_cursor(
                fixture.account,
                fixture.devices[1].device_id(),
                1,
                log,
                1,
                &fixture.identities[0],
                &fixture.apps[0].validated_sync_frontier(&context).unwrap(),
                vec![prepared],
            )
            .unwrap();
        let originals = fixture.apps[0]
            .store()
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
            .unwrap();
        let before = fixture.apps[0]
            .state_invalidations
            .current_sequence()
            .unwrap();
        let mut notices = fixture.apps[0].subscribe_state_invalidations();
        let account = fixture.account;
        let sibling = fixture.devices[1].device_id();
        let after_apply = Arc::new(move |app: &HubApp| {
            if change_source {
                let root = AccountMnemonic::import(MNEMONIC)
                    .unwrap()
                    .derive_root_signing_key()
                    .unwrap();
                let frontier = app.store().governance().frontier(account).unwrap();
                let revoked = root
                    .revoke_device(
                        sibling,
                        1,
                        0,
                        None,
                        GovernanceRefs::new(frontier.clone()).unwrap(),
                        1,
                    )
                    .unwrap();
                app.store()
                    .governance()
                    .append(&revoked, &frontier)
                    .unwrap();
            }
        });
        super::parked::replay_with_after_apply_hook(
            &fixture.apps[0],
            fixture.identities[0],
            &fixture.devices[0],
            after_apply,
        )
        .await
        .unwrap();
        let history = notices
            .try_recv()
            .expect("durably changed data wakes history before source/CAS checks");
        assert_eq!(history.account_id, account);
        assert_eq!(history.sequence, before + 1);
        assert_eq!(
            history.scopes.as_slice(),
            &[crate::StateInvalidationScope::DmHistory]
        );
        let conversation = notices
            .try_recv()
            .expect("exact conversation and activity wake after commit");
        assert_eq!(conversation.account_id, account);
        assert_eq!(conversation.sequence, before + 2);
        assert_eq!(
            conversation.scopes.as_slice(),
            &[
                crate::StateInvalidationScope::Conversation {
                    peer_account_id: fixture.peer
                },
                crate::StateInvalidationScope::Activity,
            ]
        );
        assert!(
            matches!(
                notices.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "full settlement success does not emit the moved nudge twice"
        );
        assert_eq!(
            fixture.apps[0].state_invalidations.current_sequence(),
            Some(before + 2)
        );
        assert_eq!(
            fixture.apps[0]
                .store()
                .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, fixture.peer)
                .unwrap(),
            if change_source { originals } else { Vec::new() }
        );
        assert_eq!(
            fixture.apps[0]
                .store()
                .message_archive()
                .history_cursor(account, sibling, 1, log)
                .unwrap(),
            1
        );
        let opened = fixture.apps[0]
            .message_history()
            .page(&fixture.devices[0], account, fixture.peer, None, 64)
            .unwrap();
        assert_eq!(
            opened
                .messages
                .iter()
                .find(|message| message.delivery_id == target)
                .unwrap()
                .reactions,
            vec![crate::ConversationReaction {
                emoji: "👍".to_owned(),
                reactors: vec![fixture.peer]
            }]
        );
        fixture.router.shutdown().await.unwrap();
    }
}

/// LOW-5 (TH-32): an inbound session's authority checks run within the protocol's work permits.
/// While other answers hold them all, the sibling's dial waits; once one is free its session runs
/// and converges.
#[tokio::test]
async fn an_inbound_session_waits_for_the_work_permits() {
    let fixture = Fixture::new().await;
    let sent = fixture.message(0, 111, LocalMessageDirection::Outgoing);
    let held = fixture.apps[1]
        .responder_work
        .hold_all_for_test(crate::responder_work::ResponderProtocol::DmHistory);
    let report = {
        let sync = fixture.try_sync();
        tokio::pin!(sync);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), &mut sync)
                .await
                .is_err(),
            "the session waits for a work permit"
        );
        drop(held);
        tokio::time::timeout(std::time::Duration::from_secs(10), sync)
            .await
            .expect("the session runs once a permit is free")
            .unwrap()
    };
    assert!(report.converged);
    assert!(
        fixture.apps[1]
            .message_history()
            .page(&fixture.devices[1], fixture.account, fixture.peer, None, 10)
            .unwrap()
            .messages
            .iter()
            .any(|message| message.delivery_id == sent)
    );
    fixture.router.shutdown().await.unwrap();
}

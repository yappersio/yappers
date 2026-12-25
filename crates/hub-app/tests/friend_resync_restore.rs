#![cfg(windows)]
//! Test round 2026-10-15 #32/#43: a device of an account that never saw the account's
//! friendship (restored from words, or offline from its siblings) asks that friend again.
//! The friend answers the request as a re-sync acceptance carrying the account's own older
//! events, online and through the mailbox; the device is accepted with no sibling or backup,
//! across restarts; the siblings' divergent documents converge, and the
//! relationship audit stays clean after every step.

#[path = "support/pairing_match.rs"]
mod pairing_match;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

#[path = "support/current_mailbox.rs"]
mod current_mailbox;

use hub_app::{
    AccountNetworkSupervisor, HubApp, InitialVaultProtector, PendingDevicePairing,
    StateInvalidation, StateInvalidationScope,
};
use hub_core::{
    friend::FriendDisplayName, ids::AccountId, pairing_code::decode_pairing_qr, wire::ContactState,
};
use hub_net::EndpointMode;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};

const BOUND: Duration = Duration::from_secs(60);
static HINTS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Device {
    name: &'static str,
    app: Arc<HubApp>,
    network: Option<AccountNetworkSupervisor>,
    events: Receiver<StateInvalidation>,
    path: PathBuf,
    _directory: tempfile::TempDir,
}

impl Device {
    fn open(name: &'static str, service: &hub_mailbox::hosting::HostedService) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        let app = Arc::new(HubApp::open(Some(&path)).unwrap());
        app.configure_mailbox_catalog(current_mailbox::catalog(service))
            .unwrap();
        let events = app.subscribe_state_invalidations();
        Self {
            name,
            app,
            network: None,
            events,
            path,
            _directory: directory,
        }
    }

    async fn start(&mut self) {
        self.network = Some(
            AccountNetworkSupervisor::start(Arc::clone(&self.app), EndpointMode::LocalOnly)
                .await
                .unwrap_or_else(|error| panic!("{}: network start: {error:?}", self.name)),
        );
    }

    async fn stop(&mut self) {
        if let Some(network) = self.network.take() {
            network.shutdown().await.unwrap();
        }
    }

    /// Closes and reopens the app on the same store, as an app restart does.
    async fn restart(&mut self) {
        self.stop().await;
        let catalog = self.app.mailbox_catalog().unwrap().as_ref().clone();
        let closed = Arc::downgrade(&self.app);
        let scratch = tempfile::tempdir().unwrap();
        self.app = Arc::new(HubApp::open(Some(scratch.path())).unwrap());
        let started = Instant::now();
        while closed.strong_count() != 0 {
            assert!(
                started.elapsed() < BOUND,
                "{}: app did not close",
                self.name
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // The closed app's last drop may still be giving the folder's lock back.
        self.app = loop {
            match HubApp::open(Some(&self.path)) {
                Ok(app) => break Arc::new(app),
                Err(hub_store::StoreError::DataDirLocked(_)) if started.elapsed() < BOUND => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(error) => panic!("{}: {error}", self.name),
            }
        };
        self.app.configure_mailbox_catalog(catalog).unwrap();
        self.events = self.app.subscribe_state_invalidations();
        self.audit();
        self.start().await;
    }

    async fn drive(&mut self) {
        let mut refresh = false;
        loop {
            match self.events.try_recv() {
                Ok(event) => {
                    refresh |= event
                        .scopes
                        .as_slice()
                        .contains(&StateInvalidationScope::NetworkRoutes)
                }
                Err(TryRecvError::Lagged(_)) => refresh = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        if refresh && let Some(network) = self.network.as_mut() {
            Box::pin(network.refresh_after_mutation()).await.unwrap();
        }
    }

    fn network(&mut self) -> &mut AccountNetworkSupervisor {
        self.network.as_mut().expect("network started")
    }

    fn account(&self) -> AccountId {
        self.app
            .store()
            .local_identity()
            .unwrap()
            .expect("identity")
            .account_id()
    }

    fn contact(&self, peer: AccountId) -> Option<ContactState> {
        self.app
            .store()
            .account_views()
            .materialize_current_checkpoint(self.account())
            .ok()
            .flatten()?
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
            .map(|contact| contact.state)
    }

    /// The records of this device's relationship document with `peer`.
    fn document_contents(
        &self,
        peer: AccountId,
    ) -> Vec<hub_core::relationship_publication::RelationshipDocumentRecord> {
        let body = hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: self.account(),
            peer_account: peer,
            generation: 1,
        };
        let descriptor = hub_store::RelationshipDocumentDescriptor::new(body.clone()).unwrap();
        self.app
            .store()
            .documents()
            .get_relationship(&descriptor)
            .unwrap()
            .map_or_else(Vec::new, |snapshot| {
                hub_viewbase::RelationshipDocument::load(body, &snapshot.bytes)
                    .unwrap()
                    .records()
                    .unwrap()
            })
    }

    fn document_records(&self, peer: AccountId) -> usize {
        self.document_contents(peer).len()
    }

    fn active_devices(&self) -> usize {
        self.app
            .current_manifest_authority(self.account())
            .map(|authority| authority.manifest().id_body.active_devices.len())
            .unwrap_or(0)
    }

    fn audit(&self) {
        if let Err(error) = self.app.store().audit_relationships_for_tests() {
            panic!("{}: relationship audit failed: {error}", self.name);
        }
    }

    fn sync_failure(&self) -> String {
        self.network
            .as_ref()
            .and_then(|network| network.account_sync_snapshot())
            .map_or_else(String::new, |snapshot| {
                format!(
                    "{:?}/{:?}",
                    snapshot.report.last_device_sync_failure,
                    snapshot.report.last_local_state_failure
                )
            })
    }
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

async fn until(
    devices: &mut [&mut Device],
    what: &str,
    mut done: impl FnMut(&[&mut Device]) -> bool,
    describe: impl Fn(&[&mut Device]) -> String,
) {
    let started = Instant::now();
    loop {
        for device in devices.iter_mut() {
            Box::pin(device.drive()).await;
        }
        if done(devices) {
            break;
        }
        assert!(
            started.elapsed() < BOUND,
            "{what} did not happen within {} s: {}",
            BOUND.as_secs(),
            describe(devices)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("{what}: {} ms", started.elapsed().as_millis());
}

async fn pair(approver: &mut Device, joiner: &mut Device) {
    let pending = Box::pin(PendingDevicePairing::start(
        Arc::clone(&joiner.app),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    ))
    .await
    .unwrap();
    let qr = decode_pairing_qr(pending.pairing_code().expect("forward pairing code")).unwrap();
    let joining = tokio::spawn(Box::pin(pairing_match::complete_matching(pending)));
    Box::pin(
        approver
            .network()
            .approve_pairing(&qr, &pairing_match::MatchGate),
    )
    .await
    .unwrap();
    joining.await.unwrap().unwrap();
    joiner.start().await;
}

async fn request(from: &mut Device, to: &mut Device) {
    let invite = to
        .network()
        .prepare_friend_invite(now_ms())
        .await
        .unwrap()
        .friend_invite;
    let name = from.name;
    from.network()
        .request_friend_invite(
            invite,
            FriendDisplayName::new(name.to_owned()).unwrap(),
            None,
            now_ms(),
        )
        .await
        .unwrap();
}

// The scenario is split into phases so no single async poll frame exceeds the
// test thread's 2 MiB stack in debug builds; the phases share this state.
struct Scenario {
    mailbox_service: hub_mailbox::hosting::HostedService,
    _mailbox_directory: tempfile::TempDir,
    d1: Device,
    d2: Device,
    d3: Device,
    friend: Device,
    account: AccountId,
    friend_account: AccountId,
    old_history: usize,
    old_events: Vec<hub_core::relationship_publication::RelationshipDocumentRecord>,
}

struct Siblings {
    mailbox_service: hub_mailbox::hosting::HostedService,
    _mailbox_directory: tempfile::TempDir,
    d1: Device,
    d2: Device,
    d3: Device,
    account: AccountId,
}

async fn setup_friend_resync() -> Scenario {
    let siblings = setup_siblings().await;
    setup_friend(siblings).await
}

async fn setup_siblings() -> Siblings {
    let mailbox_directory = tempfile::tempdir().unwrap();
    let mailbox_service = current_mailbox::start(mailbox_directory.path()).await;

    // Account A on d1 and d2, and the friend M. d2 pairs before the friendship exists,
    // then goes offline, so it never hears of it: what a device restored from words
    // without a live sibling holds.
    let mut d1 = Device::open("d1", &mailbox_service);
    d1.app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    d1.start().await;
    let mut d2 = Device::open("d2", &mailbox_service);
    pair(&mut d1, &mut d2).await;
    let mut d3 = Device::open("d3", &mailbox_service);
    pair(&mut d1, &mut d3).await;
    until(
        &mut [&mut d1, &mut d2, &mut d3],
        "device list and mailbox setup on every sibling",
        |devices| {
            [&devices[0], &devices[1], &devices[2]]
                .iter()
                .all(|device| {
                    device.active_devices() == 3
                        && device
                            .app
                            .store()
                            .mailbox()
                            .discovery_publication_confirmed(device.account())
                            .unwrap()
                })
        },
        |devices| {
            devices
                .iter()
                .map(|device| {
                    format!(
                        "{}: devices={} mailbox={}",
                        device.name,
                        device.active_devices(),
                        device
                            .app
                            .store()
                            .mailbox()
                            .discovery_publication_confirmed(device.account())
                            .unwrap()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        },
    )
    .await;
    d2.stop().await;
    d3.stop().await;
    let account = d1.account();
    Siblings {
        mailbox_service,
        _mailbox_directory: mailbox_directory,
        d1,
        d2,
        d3,
        account,
    }
}

async fn setup_friend(siblings: Siblings) -> Scenario {
    let Siblings {
        mailbox_service,
        _mailbox_directory,
        mut d1,
        d2,
        d3,
        account,
    } = siblings;
    let mut friend = Device::open("friend", &mailbox_service);
    friend
        .app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    friend.start().await;
    let friend_account = friend.account();

    request(&mut d1, &mut friend).await;
    until(
        &mut [&mut friend],
        "request on the friend",
        |devices| devices[0].contact(account) == Some(ContactState::PENDING),
        |devices| format!("{:?}", devices[0].contact(account)),
    )
    .await;
    // A request of an account that is no friend yet stays a request.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(friend.contact(account), Some(ContactState::PENDING));
    let request_id = friend
        .app
        .store()
        .account_views()
        .materialize_current_checkpoint(friend_account)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == account)
        .and_then(|contact| contact.request_id)
        .unwrap();
    friend
        .network()
        .accept_friend(request_id, now_ms())
        .await
        .unwrap();
    until(
        &mut [&mut d1],
        "accepted on d1",
        |devices| devices[0].contact(friend_account) == Some(ContactState::ACCEPTED),
        |devices| format!("{:?}", devices[0].contact(friend_account)),
    )
    .await;
    let old_records = d1.document_contents(friend_account);
    let old_history = old_records.len();
    let old_events = old_records.into_iter().filter(|record|
        record.record_kind == hub_core::relationship_publication::RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
    ).collect::<Vec<_>>();
    assert!(!old_events.is_empty());
    d1.stop().await;

    Scenario {
        mailbox_service,
        _mailbox_directory,
        d1,
        d2,
        d3,
        friend,
        account,
        friend_account,
        old_history,
        old_events,
    }
}

async fn online_resync(scenario: &mut Scenario) {
    let Scenario {
        d1,
        d2,
        friend,
        account,
        friend_account,
        old_history,
        old_events,
        ..
    } = scenario;
    let account = *account;
    let friend_account = *friend_account;
    let old_history = *old_history;
    let old_events = old_events.as_slice();

    // d2 alone asks the friend again, with no sibling online and no backup. The friend still
    // holds the account as accepted and answers with a re-sync acceptance carrying the
    // account's own older events; no request UI on either side.
    d2.start().await;
    assert_eq!(d2.contact(friend_account), None);
    request(&mut *d2, &mut *friend).await;
    until(
        &mut [&mut *d2, &mut *friend],
        "accepted on d2, no sibling (online)",
        |devices| {
            // Its request and the answer. The friend's earlier acceptance belongs to the request
            // d1 sent and comes back with d1 below.
            devices[0].contact(friend_account) == Some(ContactState::ACCEPTED)
                && devices[0].document_records(friend_account) >= 2
        },
        |devices| {
            format!(
                "d2={:?} records={}",
                devices[0].contact(friend_account),
                devices[0].document_records(friend_account)
            )
        },
    )
    .await;
    assert_eq!(friend.contact(account), Some(ContactState::ACCEPTED));
    d2.audit();
    friend.audit();
    d1.start().await;
    // The contact projection follows the converged records asynchronously (slower under load).
    until(&mut [&mut *d1, &mut *d2, &mut *friend],
        "siblings converged",
        |devices| {
            let first = devices[0].document_contents(friend_account);
            first.len() >= old_history + 2
                && first == devices[1].document_contents(friend_account)
                && old_events.iter().all(|record| first.contains(record))
                && devices[0].contact(friend_account) == Some(ContactState::ACCEPTED)
                && devices[1].contact(friend_account) == Some(ContactState::ACCEPTED)
        },
        |devices| {
            format!(
                "d1={:?} d2={:?} records={}/{} old={old_history} retained={}/{} d1_sync={} d2_sync={}",
                devices[0].contact(friend_account), devices[1].contact(friend_account),
                devices[0].document_records(friend_account),
                devices[1].document_records(friend_account),
                old_events.iter().all(|r| devices[0].document_contents(friend_account).contains(r)),
                old_events.iter().all(|r| devices[1].document_contents(friend_account).contains(r)),
                devices[0].sync_failure(),
                devices[1].sync_failure()
            )
        },
    )
    .await;
    assert_eq!(d1.contact(friend_account), Some(ContactState::ACCEPTED));
    d1.restart().await;
    d2.restart().await;
    assert_eq!(d2.contact(friend_account), Some(ContactState::ACCEPTED));
}

async fn offline_resync(scenario: &mut Scenario) {
    let Scenario {
        mailbox_service,
        d1,
        d2,
        d3,
        friend,
        account,
        friend_account,
        ..
    } = scenario;
    let account = *account;
    let friend_account = *friend_account;

    // Offline both ways: d3, also unaware, asks while the friend is offline and goes
    // offline itself; the friend restarts and answers into the mailbox; d3 restarts and is
    // accepted with the old history, still with no sibling online.
    d1.stop().await;
    d2.stop().await;
    d3.start().await;
    until(
        &mut [&mut *d3, &mut *friend],
        "mailbox discovery confirmed before offline first contact",
        |devices| {
            devices.iter().all(|device| {
                device
                    .app
                    .store()
                    .mailbox()
                    .discovery_publication_confirmed(device.account())
                    .unwrap()
            })
        },
        |_| String::new(),
    )
    .await;
    let invite = friend
        .network()
        .prepare_friend_invite(now_ms())
        .await
        .unwrap()
        .friend_invite;
    friend.stop().await;
    assert_eq!(d3.contact(friend_account), None);
    let placed = d3
        .network()
        .request_friend_invite(
            invite,
            FriendDisplayName::new("d3".to_owned()).unwrap(),
            None,
            now_ms(),
        )
        .await
        .unwrap();
    until(&mut [&mut *d3], "the exact request reached the friend's mailbox", |devices| {
        devices[0].app.store().mailbox().request_intent(account, *placed.delivery.request_id.as_bytes())
            .unwrap().is_some_and(|intent| intent.destinations.as_slice().iter().any(|destination|
                destination.decode().unwrap().state ==
                    hub_core::mailbox::storage_types::client_request::RequestDeliveryState::COMMITTED))
    }, |_| format!("placement={:?}", placed.delivery.path)).await;
    let frozen = d3
        .app
        .store()
        .mailbox()
        .request_intent(account, *placed.delivery.request_id.as_bytes())
        .unwrap()
        .unwrap();
    d3.stop().await;
    // R waits in the friend's mailbox while another pairing advances its author's governance.
    d1.start().await;
    let mut d4 = Device::open("d4", &*mailbox_service);
    pair(&mut *d1, &mut d4).await;
    // As the app does after every network refresh: the pairing's last change may come after the
    // first call, and the invite of before it is never confirmed.
    let started = Instant::now();
    loop {
        d1.network().prepare_friend_invite(now_ms()).await.unwrap();
        for _ in 0..20 {
            Box::pin(d1.drive()).await;
            Box::pin(d4.drive()).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if d1
            .app
            .store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
        {
            break;
        }
        assert!(
            started.elapsed() < BOUND,
            "the paired authority was not published before its devices go offline"
        );
    }
    let current = d1
        .app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap()
        .row()
        .own_authority
        .decode()
        .unwrap();
    assert!(
        current.seal_key
            == frozen
                .request
                .decode()
                .unwrap()
                .mailbox()
                .unwrap()
                .authority
                .decode()
                .unwrap()
                .seal_key,
        "pairing must leave the request's latest authority key usable"
    );
    d4.stop().await;
    d1.stop().await;
    let unchanged = d3
        .app
        .store()
        .mailbox()
        .request_intent(account, *placed.delivery.request_id.as_bytes())
        .unwrap()
        .unwrap();
    assert!(unchanged.request == frozen.request);
    friend.restart().await;
    until(&mut [&mut *friend],
        "re-sync answer authored by the friend (mailbox)",
        |devices| devices[0].document_contents(account).iter().any(|record| {
            if record.record_kind != hub_core::relationship_publication::RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
                return false;
            }
            let event: hub_core::relationship::SignedRelationshipEvent =
                hub_core::codec::decode_canonical_body(record.value.as_slice()).unwrap();
            event.unsigned.id_body.event_kind == hub_core::wire::RelationshipEventKind::CONTACT_ACCEPTED
                && hub_core::codec::decode_canonical_body::<hub_core::relationship::RelationshipContactAccepted>(
                    event.unsigned.id_body.event_body.as_slice()).unwrap().request_id == placed.delivery.request_id
        }),
        |devices| format!("friend records={}", devices[0].document_records(account)),
    )
    .await;
    assert_eq!(
        friend
            .app
            .store()
            .mailbox()
            .load_control_authority(friend_account, account)
            .unwrap()
            .unwrap()
            .manifest()
            .unwrap()
            .id_body
            .active_devices
            .len(),
        4
    );
    let answer_keys = friend
        .app
        .store()
        .outbox()
        .pending_account_page(friend_account, None, 64)
        .unwrap()
        .0
        .into_iter()
        .filter(|row| {
            row.envelope.to_account == account
                && row.envelope.kind == hub_core::wire::PacketKind::FRIEND_DECISION
                && row.envelope.created_at_ms >= frozen.request.decode().unwrap().created_at
        })
        .map(|row| hub_store::mailbox::send_intent::SendKey {
            account: friend_account,
            logical_id: row.envelope.delivery_id,
            revision: row.envelope.delivery_revision,
            kind: hub_core::mailbox::copy::InnerKind::PACKET,
        })
        .collect::<Vec<_>>();
    assert!(
        !answer_keys.is_empty(),
        "the offline answer has a durable transport intent"
    );
    until(
        &mut [&mut *friend],
        "the re-sync answer reached the mailbox before the friend went offline",
        |devices| {
            answer_keys.iter().all(|key| {
                devices[0]
                    .app
                    .store()
                    .mailbox()
                    .send_observation(*key)
                    .unwrap()
                    .is_some_and(|state| state.ever_committed)
            })
        },
        |devices| {
            format!(
                "answer custody={:?}",
                answer_keys
                    .iter()
                    .map(|key| devices[0]
                        .app
                        .store()
                        .mailbox()
                        .send_observation(*key)
                        .unwrap())
                    .collect::<Vec<_>>()
            )
        },
    )
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    friend.stop().await;
    d3.restart().await;
    until(
        &mut [&mut *d3, &mut *friend],
        "accepted on d3 (both offline, mailbox, restarts)",
        |devices| {
            devices[0].contact(friend_account) == Some(ContactState::ACCEPTED)
                && devices[0].document_records(friend_account) >= 2
        },
        |devices| {
            format!(
                "d3={:?} records={} devices={}",
                devices[0].contact(friend_account),
                devices[0].document_records(friend_account),
                devices[0].active_devices()
            )
        },
    )
    .await;
    d3.audit();
    d3.restart().await;
    assert_eq!(d3.contact(friend_account), Some(ContactState::ACCEPTED));
    d3.audit();
    friend.restart().await;
    assert_eq!(friend.contact(account), Some(ContactState::ACCEPTED));
    friend.audit();
}

async fn teardown(scenario: Scenario) {
    let Scenario {
        mailbox_service,
        mut d1,
        mut d2,
        mut d3,
        mut friend,
        ..
    } = scenario;
    for device in [&mut d1, &mut d2, &mut d3, &mut friend] {
        device.stop().await;
    }
    mailbox_service.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_to_an_existing_friend_resyncs_both_sides_online_offline_and_after_restart() {
    let _hints = HINTS_LOCK.lock().await;
    if let Ok(filter) = std::env::var("FRIEND_RESYNC_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    tokio::time::timeout(Duration::from_secs(600), async {
        let mut scenario = setup_friend_resync().await;
        online_resync(&mut scenario).await;
        offline_resync(&mut scenario).await;
        teardown(scenario).await;
    })
    .await
    .expect("friend re-sync must not hang");
}

/// Swarm rank 9 (2026-12-05): a device restored from a backup file holds the friendship's
/// accepted request R0. Its re-sync request to the friend (who already knows the device) must
/// renew nothing: naming R0 as superseded would close the friendship on both sides, so the
/// friend lists a pending request, never answers it as a re-sync, refuses the device's hints,
/// and the restored device's first DM waits for minutes. The friend stays a friend, answers
/// the request and admits the DM promptly.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_restored_devices_resync_request_keeps_the_friendship_and_its_first_dm_lands() {
    use hub_core::{
        account_state_export::ExportPreferences,
        bounded::BoundedString,
        direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
        wire::ContentType,
    };
    use hub_crypto::{OsEntropy, VaultRecordKind};
    if let Ok(filter) = std::env::var("FRIEND_RESYNC_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    let _hints = HINTS_LOCK.lock().await;
    let directory = tempfile::tempdir().unwrap();
    let service = current_mailbox::start(directory.path()).await;
    // The lost device, and the device the restore makes: a device of the account that never
    // saw the friendship (paired before it), which the friend therefore already knows.
    let mut source = Device::open("lost-device", &service);
    source
        .app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    source.start().await;
    let mut restored = Device::open("restored-device", &service);
    pair(&mut source, &mut restored).await;
    restored.stop().await;
    let owner = source.account();
    let mut friend = Device::open("friend", &service);
    friend
        .app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    friend.start().await;
    let peer = friend.account();
    request(&mut source, &mut friend).await;
    until(
        &mut [&mut friend],
        "initial request",
        |devices| devices[0].contact(owner) == Some(ContactState::PENDING),
        |_| String::new(),
    )
    .await;
    let request_id = friend
        .app
        .store()
        .account_views()
        .materialize_current_checkpoint(peer)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == owner)
        .unwrap()
        .request_id
        .unwrap();
    friend
        .network()
        .accept_friend(request_id, now_ms())
        .await
        .unwrap();
    until(
        &mut [&mut source, &mut friend],
        "initial acceptance",
        |devices| devices[0].contact(peer) == Some(ContactState::ACCEPTED),
        |_| String::new(),
    )
    .await;
    let root = source
        .app
        .store()
        .vault()
        .unlock_root_windows(hub_store::VaultKey::new(owner, VaultRecordKind::Root))
        .unwrap();
    let backup = source
        .app
        .export_account_state(
            Some(&root),
            ExportPreferences {
                language: BoundedString::new("en".into()).unwrap(),
                theme: BoundedString::new("dark".into()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: None,
                nicknames: Default::default(),
                spaces: Default::default(),
                desktop_documents: Default::default(),
                ext: Default::default(),
            },
            &mut OsEntropy,
        )
        .unwrap();
    source.stop().await;
    let snapshot: hub_core::account_state_export::AccountStateExport =
        hub_core::codec::decode_canonical_body(&root.open_account_backup(backup.bytes()).unwrap())
            .unwrap();
    let contact = snapshot
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap()
        .clone();
    let adopted = restored
        .app
        .adopt_account_backup(Some(&root), backup.bytes())
        .unwrap();
    assert_eq!(adopted.contacts, 1);
    restored
        .app
        .finish_account_backup_adoption(adopted.ciphertext_hash)
        .unwrap();
    assert_eq!(restored.contact(peer), Some(ContactState::ACCEPTED));
    hub_net::swarm_hooks::set_endpoint_hints(vec![
        service.endpoint_addr(),
        friend.network().endpoint_addr().unwrap(),
    ])
    .unwrap();
    // As the import does: read requests, signed by the root, for the friend's backed-up
    // endpoints, which hand back the friend's discovery.
    let claimant = restored
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .iroh_endpoint_id();
    let recovery_reads: Vec<_> = snapshot
        .contact_reachability
        .as_slice()
        .iter()
        .filter(|routes| routes.account_id == peer)
        .flat_map(|routes| routes.endpoints.as_slice().iter().take(2).copied())
        .map(|endpoint| {
            let mut request_id = [0; 16];
            let mut nonce = [0; 32];
            hub_crypto::EntropySource::fill(&mut OsEntropy, &mut request_id).unwrap();
            hub_crypto::EntropySource::fill(&mut OsEntropy, &mut nonce).unwrap();
            root.root()
                .sign_friend_recovery_read(hub_core::friend_recovery::RecoveryReadUnsigned {
                    version: hub_core::wire::WireVersion::new(),
                    request_id,
                    account_id: owner,
                    service_endpoint_id: endpoint,
                    claimant_endpoint_id: claimant,
                    nonce,
                    expected: None,
                    after: None,
                    limit: 512,
                    ext: hub_core::friend_recovery::RecoveryReadExt {
                        friend_discovery: Some(true),
                        expires_at_ms: Some(
                            now_ms() + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
                        ),
                        ..Default::default()
                    },
                })
                .unwrap()
        })
        .collect();
    assert!(
        !recovery_reads.is_empty(),
        "the backup holds the friend's endpoints"
    );
    // A device restored from its words keeps its backup's accepted friends on its recovery
    // list (`account_state_import/friends.rs`): its re-sync worker asks each one again at start,
    // for the friend still lacks this device's authority.
    restored
        .app
        .store()
        .put_pending_backup_friend(
            owner,
            &hub_store::PendingBackupFriend {
                contact,
                requests: hub_core::bounded::BoundedVec::new(recovery_reads).unwrap(),
                retry_at_ms: 0,
            },
        )
        .unwrap();
    let own_requests = |device: &Device| {
        device
            .document_contents(peer)
            .iter()
            .filter(|record| {
                record.record_kind
                    == hub_core::relationship_publication::RelationshipDocumentRecordKind::MAILBOX_REQUEST
            })
            .count()
    };
    let before = own_requests(&restored);
    restored.start().await;
    until(
        &mut [&mut restored, &mut friend],
        "the restored device's re-sync request authored",
        |devices| own_requests(&*devices[0]) > before,
        |devices| format!("restored={:?}", devices[0].contact(peer)),
    )
    .await;
    let started = Instant::now();
    let device = restored.app.unlock_local_device_windows().unwrap();
    let delivery = hub_app::enqueue_friend_packet_for_retry(
        &restored.app,
        device.signing_device(),
        owner,
        peer,
        ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        &DirectMessage::encode_text(
            "first after restore",
            None,
            hub_crypto::new_delivery_id_salt(&mut OsEntropy).unwrap(),
        )
        .unwrap(),
        now_ms(),
    )
    .unwrap();
    until(
        &mut [&mut restored, &mut friend],
        "the restored device's first DM admitted by the friend",
        |devices| {
            devices[1]
                .app
                .store()
                .inbox()
                .lookup_receipt(delivery.packet_id)
                .unwrap()
                .is_some()
        },
        |devices| {
            format!(
                "restored={:?} friend={:?}",
                devices[0].contact(peer),
                devices[1].contact(owner)
            )
        },
    )
    .await;
    eprintln!(
        "first DM after the restore admitted in {} ms",
        started.elapsed().as_millis()
    );
    // The DM just marked its peer's row for a refresh, and a view with such a row reads as `None`
    // until the next pass. Any other state than accepted is a lost friendship at once.
    until(
        &mut [&mut restored, &mut friend],
        "the friendship kept on both sides",
        |devices| {
            let states = [devices[0].contact(peer), devices[1].contact(owner)];
            for state in states.into_iter().flatten() {
                assert_eq!(state, ContactState::ACCEPTED);
            }
            states.iter().all(Option::is_some)
        },
        |devices| {
            format!(
                "restored={:?} friend={:?}",
                devices[0].contact(peer),
                devices[1].contact(owner)
            )
        },
    )
    .await;
    restored.audit();
    friend.audit();
    restored.stop().await;
    friend.stop().await;
    service.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_list_only_friend_waits_for_real_resync_after_restart() {
    use hub_core::{
        account_state_export::{
            ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportPreferences,
        },
        bounded::{BoundedString, BoundedVec},
        codec::{decode_canonical_body, encode_canonical_body},
    };
    use hub_crypto::{OsEntropy, VaultRecordKind};
    if let Ok(filter) = std::env::var("FRIEND_RESYNC_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    let _hints = HINTS_LOCK.lock().await;
    let directory = tempfile::tempdir().unwrap();
    let service = current_mailbox::start(directory.path()).await;
    let mut source = Device::open("backup-source", &service);
    source
        .app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    source.start().await;
    let mut target = Device::open("backup-target", &service);
    pair(&mut source, &mut target).await;
    target.stop().await;
    let owner = source.account();
    let mut included = Device::open("included-friend", &service);
    let mut listed = Device::open("listed-friend", &service);
    for friend in [&mut included, &mut listed] {
        friend
            .app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        friend.start().await;
        request(&mut source, friend).await;
        until(
            &mut [friend],
            "initial request",
            |devices| devices[0].contact(owner) == Some(ContactState::PENDING),
            |_| String::new(),
        )
        .await;
        let request_id = friend
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(friend.account())
            .unwrap()
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == owner)
            .unwrap()
            .request_id
            .unwrap();
        friend
            .network()
            .accept_friend(request_id, now_ms())
            .await
            .unwrap();
        let peer = friend.account();
        until(
            &mut [&mut source, friend],
            "initial acceptance",
            |devices| devices[0].contact(peer) == Some(ContactState::ACCEPTED),
            |_| String::new(),
        )
        .await;
    }
    let root = source
        .app
        .store()
        .vault()
        .unlock_root_windows(hub_store::VaultKey::new(owner, VaultRecordKind::Root))
        .unwrap();
    let backup = source
        .app
        .export_account_state(
            Some(&root),
            ExportPreferences {
                language: BoundedString::new("en".into()).unwrap(),
                theme: BoundedString::new("dark".into()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: None,
                nicknames: Default::default(),
                spaces: Default::default(),
                desktop_documents: Default::default(),
                ext: Default::default(),
            },
            &mut OsEntropy,
        )
        .unwrap();
    let mut snapshot: AccountStateExport =
        decode_canonical_body(&root.open_account_backup(backup.bytes()).unwrap()).unwrap();
    let peer = listed.account();
    snapshot.relationships = BoundedVec::new(
        snapshot
            .relationships
            .into_inner()
            .into_iter()
            .filter(|pair| pair.descriptor.peer_account != peer)
            .collect(),
    )
    .unwrap();
    let mut version = hub_core::account_backup::decode_account_backup(backup.bytes())
        .unwrap()
        .envelope
        .unsigned
        .metadata
        .backup_version;
    version.counter += 1;
    let bytes = root
        .seal_account_backup(
            version,
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &encode_canonical_body(&snapshot).unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    source.stop().await;
    let adopted = target
        .app
        .adopt_account_backup(Some(&root), &bytes)
        .unwrap();
    assert_eq!(
        (
            adopted.contacts,
            adopted.contacts_waiting,
            adopted.contacts_failed
        ),
        (1, 1, 0)
    );
    assert_eq!(
        target.contact(included.account()),
        Some(ContactState::ACCEPTED)
    );
    assert_ne!(target.contact(peer), Some(ContactState::ACCEPTED));
    assert!(
        target
            .app
            .project_account(owner, now_ms())
            .unwrap()
            .contacts
            .iter()
            .any(|contact| contact.account_id == peer
                && contact.state == hub_app::AccountContactState::Restoring
                && !contact.can_accept)
    );
    let repeated = target
        .app
        .export_account_state(Some(&root), snapshot.preferences.clone(), &mut OsEntropy)
        .unwrap();
    let repeated: AccountStateExport =
        decode_canonical_body(&root.open_account_backup(repeated.bytes()).unwrap()).unwrap();
    assert_eq!(
        repeated.contacts.len(),
        2,
        "a new backup keeps the waiting friend too"
    );
    assert_eq!(repeated.relationships.len(), 1);
    target
        .app
        .finish_account_backup_adoption(adopted.ciphertext_hash)
        .unwrap();
    // The file journal is gone; only the durable recovery intent survives this restart.
    hub_net::swarm_hooks::set_endpoint_hints(vec![
        service.endpoint_addr(),
        included.network().endpoint_addr().unwrap(),
        listed.network().endpoint_addr().unwrap(),
    ])
    .unwrap();
    target.restart().await;
    until(
        &mut [&mut target, &mut listed],
        "list-only friendship verified through resync",
        |devices| devices[0].contact(peer) == Some(ContactState::ACCEPTED),
        |devices| {
            format!(
                "target={:?}, pending={:?}",
                devices[0].contact(peer),
                devices[0]
                    .app
                    .store()
                    .pending_backup_friend(owner, peer)
                    .unwrap()
                    .map(|row| row.retry_at_ms)
            )
        },
    )
    .await;
    target.audit();
    listed.audit();
    assert!(target.document_records(peer) > 0);
    target.stop().await;
    listed.stop().await;
    included.stop().await;
    service.shutdown().await.unwrap();
}

/// A device that knows the friendship only through a re-sync answer removes the friend: the
/// friendship ends on both sides, and a sibling that knew it longer does not bring it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_removed_on_a_resynced_device_stays_removed() {
    let _hints = HINTS_LOCK.lock().await;
    if let Ok(filter) = std::env::var("FRIEND_RESYNC_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    let scenario = async {
        let mut scenario = setup_friend_resync().await;
        remove_on_resynced_device(&mut scenario).await;
        teardown(scenario).await;
    };
    Box::pin(tokio::time::timeout(Duration::from_secs(600), scenario))
        .await
        .expect("removing a re-synced friend must not hang");
}

async fn remove_on_resynced_device(scenario: &mut Scenario) {
    let Scenario {
        d1,
        d2,
        friend,
        account,
        friend_account,
        ..
    } = scenario;
    let (account, friend_account) = (*account, *friend_account);
    let states = |devices: &[&mut Device], peers: &[AccountId]| {
        devices
            .iter()
            .zip(peers)
            .map(|(device, peer)| {
                format!(
                    "{}={:?} records={}",
                    device.name,
                    device.contact(*peer),
                    device.document_records(*peer)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    d2.start().await;
    request(&mut *d2, &mut *friend).await;
    until(
        &mut [&mut *d2, &mut *friend],
        "accepted on d2",
        |devices| devices[0].contact(friend_account) == Some(ContactState::ACCEPTED),
        |devices| states(devices, &[friend_account, account]),
    )
    .await;
    let device = d2.app.unlock_local_device_platform_user().await.unwrap();
    d2.app
        .friend_private_decisions()
        .remove_friend(device.signing_device(), friend_account, now_ms())
        .unwrap();
    device.lock();
    until(
        &mut [&mut *d2, &mut *friend],
        "removed on the friend",
        |devices| {
            devices[0].contact(friend_account).is_none() && devices[1].contact(account).is_none()
        },
        |devices| states(devices, &[friend_account, account]),
    )
    .await;
    d1.start().await;
    // d1 still holds the acceptance; it learns of the end, and nobody takes the friend back.
    let removed = |devices: &[&mut Device]| {
        devices[0].contact(friend_account).is_none()
            && devices[1].contact(friend_account).is_none()
            && devices[2].contact(account).is_none()
    };
    let started = Instant::now();
    let mut quiet_since = None;
    while quiet_since.is_none_or(|since: Instant| since.elapsed() < Duration::from_secs(20)) {
        let devices = &mut [&mut *d1, &mut *d2, &mut *friend];
        for device in devices.iter_mut() {
            Box::pin(device.drive()).await;
        }
        let ended = removed(devices);
        if !ended {
            quiet_since = None;
        } else if quiet_since.is_none() {
            eprintln!("removed everywhere: {} ms", started.elapsed().as_millis());
            quiet_since = Some(Instant::now());
        }
        assert!(
            started.elapsed() < Duration::from_secs(180),
            "the removal did not settle: {}",
            states(devices, &[friend_account, friend_account, account])
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

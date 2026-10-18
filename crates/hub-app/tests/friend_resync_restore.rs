#![cfg(windows)]
//! Test round 2026-10-15 #32/#43: a device of an account that never saw the account's
//! friendship (restored from words, or offline from its siblings) asks that friend again.
//! The friend answers the request as a re-sync acceptance carrying the account's own older
//! events, online and through the mailbox; the device is accepted with the old history and
//! no sibling or backup, across restarts; the siblings' divergent documents converge, and the
//! relationship audit stays clean after every step.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use hub_app::{
    AccountNetworkSupervisor, DefaultMailboxRoute, HubApp, InitialVaultProtector,
    PendingDevicePairing,
};
use hub_core::{
    friend::FriendDisplayName, ids::AccountId, pairing_code::decode_pairing_qr, wire::ContactState,
};
use hub_net::EndpointMode;

const BOUND: Duration = Duration::from_secs(60);

struct Device {
    name: &'static str,
    app: Arc<HubApp>,
    network: Option<AccountNetworkSupervisor>,
    path: PathBuf,
    _directory: tempfile::TempDir,
}

impl Device {
    fn open(name: &'static str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        Self {
            name,
            app: Arc::new(HubApp::open(Some(&path)).unwrap()),
            network: None,
            path,
            _directory: directory,
        }
    }

    async fn start(&mut self, mailbox: &DefaultMailboxRoute) {
        self.network = Some(
            AccountNetworkSupervisor::start(
                Arc::clone(&self.app),
                EndpointMode::LocalOnly,
                mailbox.clone(),
            )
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
    async fn restart(&mut self, mailbox: &DefaultMailboxRoute) {
        self.stop().await;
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
        self.app = Arc::new(HubApp::open(Some(&self.path)).unwrap());
        self.audit();
        self.start(mailbox).await;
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
            .load_current_checkpoint(self.account())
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
    fn document_records(&self, peer: AccountId) -> usize {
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
            .map_or(0, |snapshot| {
                hub_viewbase::RelationshipDocument::load(body, &snapshot.bytes)
                    .unwrap()
                    .records()
                    .unwrap()
                    .len()
            })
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

async fn until(what: &str, mut done: impl FnMut() -> bool, describe: impl Fn() -> String) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < BOUND,
            "{what} did not happen within {} s: {}",
            BOUND.as_secs(),
            describe()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("{what}: {} ms", started.elapsed().as_millis());
}

async fn pair(approver: &mut Device, joiner: &mut Device, mailbox: &DefaultMailboxRoute) {
    let pending = PendingDevicePairing::start(
        Arc::clone(&joiner.app),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
    let joining = tokio::spawn(pending.complete());
    approver.network().approve_pairing(&qr).await.unwrap();
    joining.await.unwrap().unwrap();
    joiner.start(mailbox).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_to_an_existing_friend_resyncs_both_sides_online_offline_and_after_restart() {
    if let Ok(filter) = std::env::var("FRIEND_RESYNC_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    tokio::time::timeout(Duration::from_secs(600), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox_service = hub_mailbox::MailboxService::start(
            hub_mailbox::MailboxServiceConfig::load_or_create(
                Some(mailbox_directory.path()),
                EndpointMode::LocalOnly,
            )
            .unwrap(),
        )
        .await
        .unwrap();
        let mailbox =
            DefaultMailboxRoute::from_endpoint_addr(mailbox_service.endpoint_addr()).unwrap();

        // Account A on d1 and d2, and the friend M. d2 pairs before the friendship exists,
        // then goes offline, so it never hears of it: what a device restored from words
        // without a live sibling holds.
        let mut d1 = Device::open("d1");
        d1.app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        d1.start(&mailbox).await;
        let mut d2 = Device::open("d2");
        pair(&mut d1, &mut d2, &mailbox).await;
        let mut d3 = Device::open("d3");
        pair(&mut d1, &mut d3, &mailbox).await;
        until(
            "device list on every sibling",
            || {
                [&d1, &d2, &d3]
                    .iter()
                    .all(|device| device.active_devices() == 3)
            },
            String::new,
        )
        .await;
        d2.stop().await;
        d3.stop().await;
        let mut friend = Device::open("friend");
        friend
            .app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        friend.start(&mailbox).await;
        let friend_account = friend.account();
        let account = d1.account();

        request(&mut d1, &mut friend).await;
        until(
            "request on the friend",
            || friend.contact(account) == Some(ContactState::PENDING),
            || format!("{:?}", friend.contact(account)),
        )
        .await;
        // A request of an account that is no friend yet stays a request.
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(friend.contact(account), Some(ContactState::PENDING));
        let request_id = friend
            .app
            .store()
            .account_views()
            .load_current_checkpoint(friend_account)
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
            "accepted on d1",
            || d1.contact(friend_account) == Some(ContactState::ACCEPTED),
            || format!("{:?}", d1.contact(friend_account)),
        )
        .await;
        let old_history = d1.document_records(friend_account);
        d1.stop().await;

        // d2 alone asks the friend again, with no sibling online and no backup. The friend still
        // holds the account as accepted and answers with a re-sync acceptance carrying the
        // account's own older events; no request UI on either side.
        d2.start(&mailbox).await;
        assert_eq!(d2.contact(friend_account), None);
        request(&mut d2, &mut friend).await;
        until(
            "accepted on d2 with the old history, no sibling (online)",
            || {
                d2.contact(friend_account) == Some(ContactState::ACCEPTED)
                    && d2.document_records(friend_account) >= old_history + 2
            },
            || {
                format!(
                    "d2={:?} records={}",
                    d2.contact(friend_account),
                    d2.document_records(friend_account)
                )
            },
        )
        .await;
        assert_eq!(friend.contact(account), Some(ContactState::ACCEPTED));
        d2.audit();
        friend.audit();
        d1.start(&mailbox).await;
        // The contact projection follows the converged records asynchronously (slower under load).
        until(
            "siblings converged",
            || {
                d1.document_records(friend_account) >= old_history + 2
                    && d2.document_records(friend_account) == d1.document_records(friend_account)
                    && d1.contact(friend_account) == Some(ContactState::ACCEPTED)
            },
            || {
                format!(
                    "d2={:?} d1={} d2={} old={old_history} d1_sync={} d2_sync={}",
                    d2.contact(friend_account),
                    d1.document_records(friend_account),
                    d2.document_records(friend_account),
                    d1.sync_failure(),
                    d2.sync_failure()
                )
            },
        )
        .await;
        assert_eq!(d1.contact(friend_account), Some(ContactState::ACCEPTED));
        d1.restart(&mailbox).await;
        d2.restart(&mailbox).await;
        assert_eq!(d2.contact(friend_account), Some(ContactState::ACCEPTED));

        // Offline both ways: d3, also unaware, asks while the friend is offline and goes
        // offline itself; the friend restarts and answers into the mailbox; d3 restarts and is
        // accepted with the old history, still with no sibling online.
        let invite = friend
            .network()
            .prepare_friend_invite(now_ms())
            .await
            .unwrap()
            .friend_invite;
        d1.stop().await;
        d2.stop().await;
        friend.stop().await;
        d3.start(&mailbox).await;
        assert_eq!(d3.contact(friend_account), None);
        d3.network()
            .request_friend_invite(
                invite,
                FriendDisplayName::new("d3".to_owned()).unwrap(),
                None,
                now_ms(),
            )
            .await
            .unwrap();
        d3.stop().await;
        let answered = friend.document_records(account) + 2;
        friend.restart(&mailbox).await;
        until(
            "re-sync answer authored by the friend (mailbox)",
            || friend.document_records(account) >= answered,
            || format!("friend records={}", friend.document_records(account)),
        )
        .await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        friend.stop().await;
        d3.restart(&mailbox).await;
        until(
            "accepted on d3 with the old history (both offline, mailbox, restarts)",
            || {
                d3.contact(friend_account) == Some(ContactState::ACCEPTED)
                    && d3.document_records(friend_account) >= old_history + 2
            },
            || {
                format!(
                    "d3={:?} records={}",
                    d3.contact(friend_account),
                    d3.document_records(friend_account)
                )
            },
        )
        .await;
        d3.audit();
        d3.restart(&mailbox).await;
        assert_eq!(d3.contact(friend_account), Some(ContactState::ACCEPTED));
        d3.audit();
        friend.restart(&mailbox).await;
        assert_eq!(friend.contact(account), Some(ContactState::ACCEPTED));
        friend.audit();

        for device in [&mut d1, &mut d2, &mut d3, &mut friend] {
            device.stop().await;
        }
        mailbox_service.shutdown().await.unwrap();
    })
    .await
    .expect("friend re-sync must not hang");
}

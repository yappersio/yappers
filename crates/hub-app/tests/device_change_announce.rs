#![cfg(windows)]
//! #181: a friend learns an account's new device at once. Alice's account adds a device and
//! her first device goes offline at once, as after a restore; the new device alone announces
//! the account's new authority (its profile card, queued for every friend because the manifest
//! changed) and the friend takes it from that device, with no manual refresh and well before
//! the periodic authority refresh (60 s) could have brought it. The harness is a trimmed copy
//! of `friend_resync_restore`'s, per the convention of copying rather than sharing.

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
    ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate, StateInvalidation,
    StateInvalidationScope,
};
use hub_core::{
    bounded::BoundedString, friend::FriendDisplayName, ids::AccountId,
    pairing_code::decode_pairing_qr, wire::ContactState,
};
use hub_net::EndpointMode;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};

/// Setup steps: pairing and the first friendship over the local mailbox.
const SETUP_BOUND: Duration = Duration::from_secs(90);
/// The announcement: well under the 60 s periodic authority refresh.
const ANNOUNCE_BOUND: Duration = Duration::from_secs(30);

struct Device {
    name: &'static str,
    app: Arc<HubApp>,
    network: Option<AccountNetworkSupervisor>,
    events: Receiver<StateInvalidation>,
    _path: PathBuf,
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
            _path: path,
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
            .project_account(self.account(), now_ms())
            .ok()?
            .contacts
            .into_iter()
            .find(|contact| contact.account_id == peer)
            .map(|contact| match contact.state {
                hub_app::AccountContactState::Accepted => ContactState::ACCEPTED,
                hub_app::AccountContactState::Pending => ContactState::PENDING,
                _ => ContactState::IGNORED,
            })
    }

    fn contact_name(&self, peer: AccountId) -> Option<String> {
        self.app
            .project_account(self.account(), now_ms())
            .ok()?
            .contacts
            .into_iter()
            .find(|contact| contact.account_id == peer)
            .and_then(|contact| contact.profile)
            .map(|profile| profile.display_name)
    }

    fn active_devices(&self) -> usize {
        self.app
            .current_manifest_authority(self.account())
            .map(|authority| authority.manifest().id_body.active_devices.len())
            .unwrap_or(0)
    }

    fn set_name(&self, name: &str) {
        let device = self.app.unlock_local_device_windows().unwrap();
        self.app
            .profile_authoring()
            .set(
                device.signing_device(),
                ProfileUpdate {
                    display_name: BoundedString::new(name.to_owned()).unwrap(),
                    about: None,
                    status: None,
                    avatar: ProfileAvatarUpdate::Keep,
                    banner: ProfileBannerUpdate::Keep,
                    automated: None,
                },
                now_ms(),
            )
            .unwrap();
        device.lock();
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
    bound: Duration,
    mut done: impl FnMut(&[&mut Device]) -> bool,
    describe: impl Fn(&[&mut Device]) -> String,
) -> Duration {
    let started = Instant::now();
    loop {
        for device in devices.iter_mut() {
            Box::pin(device.drive()).await;
        }
        if done(devices) {
            break;
        }
        assert!(
            started.elapsed() < bound,
            "{what} did not happen within {} s: {}",
            bound.as_secs(),
            describe(devices)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("{what}: {} ms", started.elapsed().as_millis());
    started.elapsed()
}

async fn pair(approver: &mut Device, joiner: &mut Device) {
    let pending = PendingDevicePairing::start(
        Arc::clone(&joiner.app),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    let qr = decode_pairing_qr(pending.pairing_code().expect("forward pairing code")).unwrap();
    let joining = tokio::spawn(pairing_match::complete_matching(pending));
    approver
        .network()
        .approve_pairing(&qr, &pairing_match::MatchGate)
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_takes_a_new_device_s_announcement_at_once() {
    if let Ok(filter) = std::env::var("DEVICE_ANNOUNCE_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    tokio::time::timeout(Duration::from_secs(400), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox_service = current_mailbox::start(mailbox_directory.path()).await;

        let mut d1 = Device::open("Alice", &mailbox_service);
        d1.app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        d1.start().await;
        d1.set_name("Alice");
        let mut friend = Device::open("Friend", &mailbox_service);
        friend
            .app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        friend.start().await;
        let account = d1.account();
        let friend_account = friend.account();

        request(&mut d1, &mut friend).await;
        until(
            &mut [&mut friend],
            "request on the friend",
            SETUP_BOUND,
            |devices| devices[0].contact(account) == Some(ContactState::PENDING),
            |devices| format!("{:?}", devices[0].contact(account)),
        )
        .await;
        // #200: the request's name shows before any card.
        assert_eq!(friend.contact_name(account).as_deref(), Some("Alice"));
        let request_id = friend
            .app
            .project_account(friend_account, now_ms())
            .unwrap()
            .contacts
            .into_iter()
            .find(|contact| contact.account_id == account)
            .and_then(|contact| contact.request_id)
            .unwrap();
        friend
            .network()
            .accept_friend(request_id, now_ms())
            .await
            .unwrap();
        assert_eq!(
            friend.contact_name(account).as_deref(),
            Some("Alice"),
            "#200: the accepted friend keeps the request's name, never a placeholder"
        );
        until(
            &mut [&mut d1, &mut friend],
            "accepted on both sides",
            SETUP_BOUND,
            |devices| {
                devices[0].contact(friend_account) == Some(ContactState::ACCEPTED)
                    && devices[1].contact(account) == Some(ContactState::ACCEPTED)
            },
            |devices| {
                format!(
                    "{:?} {:?}",
                    devices[0].contact(friend_account),
                    devices[1].contact(account)
                )
            },
        )
        .await;

        // Alice's account adds a device; her first device goes offline as soon as the new one
        // runs, so only the new device can tell the friend about it.
        let mut d2 = Device::open("Alice-2", &mailbox_service);
        pair(&mut d1, &mut d2).await;
        until(
            &mut [&mut d1, &mut d2],
            "both of Alice's devices hold the new device list",
            SETUP_BOUND,
            |devices| devices.iter().all(|device| device.active_devices() == 2),
            |devices| {
                devices
                    .iter()
                    .map(|device| format!("{}={}", device.name, device.active_devices()))
                    .collect::<Vec<_>>()
                    .join(" ")
            },
        )
        .await;
        d1.stop().await;
        until(
            &mut [&mut d2],
            "the new device holds the friendship",
            SETUP_BOUND,
            |devices| devices[0].contact(friend_account) == Some(ContactState::ACCEPTED),
            |devices| format!("{:?}", devices[0].contact(friend_account)),
        )
        .await;
        // A name only the new device writes: its card is the announcement the friend must take.
        d2.set_name("Alice on her new phone");
        let elapsed = until(
            &mut [&mut d2, &mut friend],
            "the friend took the new device's announcement",
            ANNOUNCE_BOUND,
            |devices| devices[1].contact_name(account).as_deref() == Some("Alice on her new phone"),
            |devices| format!("friend shows {:?}", devices[1].contact_name(account)),
        )
        .await;
        assert!(elapsed < ANNOUNCE_BOUND);

        d2.stop().await;
        friend.stop().await;
    })
    .await
    .expect("the scenario finishes");
}

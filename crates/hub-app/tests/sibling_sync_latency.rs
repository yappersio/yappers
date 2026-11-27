#![cfg(windows)]
//! P-SIBLING-SYNC: every device of an account gets the account's data live. Three paired
//! devices of one account and a friend's account run the full account network on real local
//! endpoints with production intervals and are driven as the desktop drives them; a change on
//! one device shows on its online siblings within [`SIBLING_BOUND`], far below the 30 s
//! interval and the 300 s quiet-route resync, so only the event-driven wakes can meet it.
//!
//! The order replays the bot swarm's seed 3: the second device pairs and settles, then a third
//! pairs through the first, which leaves the second behind the account's manifest; before the
//! wakes, every change reached the second device only after its five-minute quiet resync.

#[path = "support/pairing_match.rs"]
mod pairing_match;

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use hub_app::{
    AccountNetworkSupervisor, HubApp, InitialVaultProtector, PendingDevicePairing,
    ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate, StateInvalidation,
    StateInvalidationScope, enqueue_friend_packet_for_retry,
};
use hub_core::{
    domain::ProfileDisplayName,
    friend::FriendDisplayName,
    ids::{AccountId, FriendRequestId},
    pairing_code::decode_pairing_qr,
    wire::ContactState,
};
use hub_net::EndpointMode;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};

/// How long a change may take to show on an online sibling.
const SIBLING_BOUND: Duration = Duration::from_secs(15);

struct Device {
    name: &'static str,
    app: Arc<HubApp>,
    network: Option<AccountNetworkSupervisor>,
    events: Receiver<StateInvalidation>,
    _directory: tempfile::TempDir,
}

impl Device {
    fn open(name: &'static str, service: &hub_mailbox::hosting::HostedService) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.configure_mailbox_catalog(current_mailbox::catalog(service))
            .unwrap();
        let events = app.subscribe_state_invalidations();
        Self {
            name,
            app,
            network: None,
            events,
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

    /// Refreshes the network whenever this device's invalidations ask for it, as the desktop's
    /// invalidation loop does.
    async fn drive(&mut self) {
        let mut refresh = false;
        loop {
            match self.events.try_recv() {
                Ok(event) => {
                    refresh |= event
                        .scopes
                        .as_slice()
                        .contains(&StateInvalidationScope::NetworkRoutes);
                }
                Err(TryRecvError::Lagged(_)) => refresh = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        if refresh
            && let Some(network) = self.network.as_mut()
            && let Err(error) = network.refresh_after_mutation().await
        {
            eprintln!("{}: network refresh failed: {error:?}", self.name);
        }
    }

    fn active_devices(&self) -> usize {
        self.app
            .current_manifest_authority(self.account())
            .map(|authority| authority.manifest().id_body.active_devices.len())
            .unwrap_or(0)
    }

    fn checkpoint(&self) -> Option<hub_core::account_view::AccountViewCheckpoint> {
        self.app
            .store()
            .account_views()
            .materialize_current_checkpoint(self.account())
            .ok()
            .flatten()
            .map(|checkpoint| (*checkpoint).clone())
    }

    fn display_name(&self) -> Option<String> {
        self.checkpoint()?
            .snapshot
            .id_body
            .profile
            .map(|profile| profile.display_name.as_str().to_owned())
    }

    fn contact(&self, peer: AccountId) -> Option<(ContactState, Option<FriendRequestId>)> {
        self.checkpoint()?
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
            .map(|contact| (contact.state, contact.request_id))
    }

    fn archived_dms(&self, peer: AccountId) -> usize {
        self.app
            .store()
            .message_archive()
            .page(self.account(), peer, None, 50)
            .map(|page| page.messages.len())
            .unwrap_or(0)
    }

    fn lists_joined_space(&self, room: hub_core::ids::RoomId) -> bool {
        self.app.scoped_rooms().list_spaces().is_ok_and(|spaces| {
            spaces
                .iter()
                .any(|space| space.room_id == room && space.is_member)
        })
    }
}

/// Drives every device until `done` holds, and returns how long that took; panics after
/// `bound`.
async fn until(
    devices: &mut [&mut Device],
    what: &str,
    bound: Duration,
    done: impl Fn(&[&mut Device]) -> bool,
) -> Duration {
    let started = Instant::now();
    let mut reported = started;
    loop {
        for device in devices.iter_mut() {
            device.drive().await;
        }
        if done(devices) {
            let took = started.elapsed();
            eprintln!("{what}: {} ms", took.as_millis());
            return took;
        }
        if reported.elapsed() >= Duration::from_secs(5) {
            reported = Instant::now();
            eprintln!(
                "{what}: still waiting after {} s: {}",
                started.elapsed().as_secs(),
                describe(devices)
            );
        }
        assert!(
            started.elapsed() < bound,
            "{what} did not show within {} s: {}",
            bound.as_secs(),
            describe(devices)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What each device shows, for a failure message.
fn describe(devices: &[&mut Device]) -> String {
    let friend = devices
        .iter()
        .find(|device| device.name == "friend")
        .map(|device| device.account());
    devices
        .iter()
        .map(|device| {
            format!(
                "{} devices={} name={:?} friend={:?}",
                device.name,
                device.active_devices(),
                device.display_name(),
                friend.and_then(|friend| device.contact(friend)),
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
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

/// Pairs `joiner` through `approver`'s running network, then starts the joiner's network.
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

#[path = "support/current_mailbox.rs"]
mod current_mailbox;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_on_one_device_shows_on_its_online_siblings_within_seconds() {
    // `SIBLING_SYNC_LOG=hub_app::account_sync_runtime=debug` shows every pass.
    if let Ok(filter) = std::env::var("SIBLING_SYNC_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    tokio::time::timeout(Duration::from_secs(300), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox_service = current_mailbox::start(mailbox_directory.path()).await;

        let mut d1 = Device::open("d1", &mailbox_service);
        d1.app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        d1.start().await;
        let mut friend = Device::open("friend", &mailbox_service);
        friend
            .app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        friend.start().await;
        let account = d1.account();
        let friend_account = friend.account();

        // The second device pairs and settles: its passes with the first find nothing new,
        // so its route goes quiet.
        let mut d2 = Device::open("d2", &mailbox_service);
        pair(&mut d1, &mut d2).await;
        let settle = Instant::now() + Duration::from_secs(5);
        while Instant::now() < settle {
            for device in [&mut d1, &mut d2, &mut friend] {
                device.drive().await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // A third device pairs through the first; the second is now behind the account's
        // manifest and must learn of it.
        let mut d3 = Device::open("d3", &mailbox_service);
        pair(&mut d1, &mut d3).await;
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            "device list on every sibling",
            SIBLING_BOUND,
            |devices| {
                devices[..3]
                    .iter()
                    .all(|device| device.active_devices() == 3)
            },
        )
        .await;

        // Account document: a profile change on the first device.
        let device = d1.app.unlock_local_device_windows().unwrap();
        d1.app
            .profile_authoring()
            .set(
                device.signing_device(),
                ProfileUpdate {
                    display_name: ProfileDisplayName::new("Changed On D1".to_owned()).unwrap(),
                    about: None,
                    status: None,
                    avatar: ProfileAvatarUpdate::Keep,
                    banner: ProfileBannerUpdate::Keep,
                    automated: None,
                },
                1,
            )
            .unwrap();
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            "profile change on the siblings",
            SIBLING_BOUND,
            |devices| {
                devices[1..3]
                    .iter()
                    .all(|device| device.display_name().as_deref() == Some("Changed On D1"))
            },
        )
        .await;

        // Contacts and relationship lanes: the friend asks through the third device's invite,
        // and the third device accepts.
        let invite = d3
            .network()
            .prepare_friend_invite(now_ms())
            .await
            .unwrap()
            .friend_invite;
        friend
            .network()
            .request_friend_invite(
                invite,
                FriendDisplayName::new("Friend".to_owned()).unwrap(),
                None,
                now_ms(),
            )
            .await
            .unwrap();
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            "friend request on the third device",
            SIBLING_BOUND,
            |devices| {
                devices[2]
                    .contact(friend_account)
                    .is_some_and(|(state, request)| {
                        state == ContactState::PENDING && request.is_some()
                    })
            },
        )
        .await;
        let (_, request_id) = d3.contact(friend_account).unwrap();
        d3.network()
            .accept_friend(request_id.unwrap(), now_ms())
            .await
            .unwrap();
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            "accepted friend on the siblings",
            SIBLING_BOUND,
            |devices| {
                devices[..2].iter().all(|device| {
                    device
                        .contact(friend_account)
                        .is_some_and(|(state, _)| state == ContactState::ACCEPTED)
                })
            },
        )
        .await;

        // DM history: a DM sent from the first device shows in the siblings' archives.
        let draft = d1
            .app
            .message_history()
            .direct_message(account, friend_account, "from d1", None)
            .unwrap();
        enqueue_friend_packet_for_retry(
            &d1.app,
            device.signing_device(),
            account,
            friend_account,
            draft.content_type,
            &draft.payload,
            now_ms(),
        )
        .unwrap();
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            "outgoing DM on the siblings",
            SIBLING_BOUND,
            |devices| {
                devices[1..3]
                    .iter()
                    .all(|device| device.archived_dms(friend_account) >= 1)
            },
        )
        .await;

        // Space membership: a Space created on the first device is listed as joined on the
        // others (the Space directory in the account core, then the Space from a sibling).
        let created = d1
            .app
            .scoped_rooms()
            .create_space(device.signing_device(), "Siblings", now_ms())
            .unwrap();
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            "joined Space on the siblings",
            SIBLING_BOUND,
            |devices| {
                devices[1..3]
                    .iter()
                    .all(|device| device.lists_joined_space(created.room_id))
            },
        )
        .await;
        device.lock();

        for device in [&mut d3, &mut d2, &mut d1, &mut friend] {
            if let Some(network) = device.network.take() {
                network.shutdown().await.unwrap();
            }
        }
        mailbox_service.shutdown().await.unwrap();
    })
    .await
    .expect("sibling sync must not hang");
}

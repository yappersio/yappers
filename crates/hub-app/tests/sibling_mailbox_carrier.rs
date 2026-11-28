#![cfg(windows)]
//! P-SIBLING-MAILBOX-CARRIER SC5: the sibling mailbox carrier end to end. Three paired devices of
//! one account and a friend's account run the full account network on real local endpoints with
//! an in-process mailbox and production intervals, driven as the desktop drives them (the harness
//! of `sibling_sync_latency.rs`).
//!
//! - A DM change made while every sibling was away reaches a returning sibling through the
//!   account's own mailbox while its author is still away: the chaos swarm's
//!   `sibling_pair_rejoin` case, made deterministic.
//! - Online siblings take sent DMs over live DM history, and the author puts no copy into the
//!   mailbox.
//! - A Space the account joined on one device while another was away is listed on the returning
//!   device within seconds: the swarm's `sibling_pair_rejoin` Space case.
//!
//! The author's `dm sibling copy: submitted` traces with `accepted` are counted; the tests run one
//! at a time, so each count is its own. `SIBLING_CARRIER_LOG=<filter>` prints the traces too.

#[path = "support/pairing_match.rs"]
mod pairing_match;

use std::{
    fmt::{Debug, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

#[path = "support/current_mailbox.rs"]
mod current_mailbox;
#[path = "sibling_mailbox_carrier/regressions.rs"]
mod regressions;
#[path = "sibling_mailbox_carrier/webxdc.rs"]
mod webxdc;

use hub_app::{
    AccountNetworkSupervisor, ConversationHistoryPage, HubApp, InitialVaultProtector,
    PendingDevicePairing, ScopedInviteTicket, ScopedMessageCursor, ScopedMessagePageRequest,
    StateInvalidation, StateInvalidationScope, UnlockedLocalDevice,
    enqueue_friend_packet_for_retry,
};
use hub_core::{
    friend::FriendDisplayName,
    ids::{AccountId, DeliveryId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    pairing_code::decode_pairing_qr,
    wire::ContactState,
};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection};
use hub_net::EndpointMode;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};
use tracing_subscriber::{Layer, filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

/// How long a change may take to show on a sibling: a returning one polls the mailbox at start,
/// an online one syncs live.
const SIBLING_BOUND: Duration = Duration::from_secs(15);
/// How long a returning sibling may take to list a Space its account joined while it was away:
/// its first account sync passes and one Space session with a sibling.
const RETURNING_SPACE_BOUND: Duration = Duration::from_secs(10);
/// The author's grace before a mailbox copy (5 s), with room for the live confirmation and the
/// worker's round.
const QUIET_AFTER_SEND: Duration = Duration::from_secs(15);
const EMOJI: &str = "\u{1f44d}";

/// The tests share one trace counter, so they run one at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// `dm sibling copy: submitted` traces the mailbox accepted, over the whole process.
static COMMITTED_COPIES: AtomicUsize = AtomicUsize::new(0);
static LIVE_REQUEST_COMPLETIONS: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct SubmitFields {
    submitted: bool,
    accepted: bool,
}

impl tracing::field::Visit for SubmitFields {
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        if matches!(field.name(), "committed" | "completed") {
            self.accepted = value;
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn Debug) {
        if field.name() == "message" {
            self.submitted = matches!(
                format!("{value:?}").as_str(),
                "own history placement turn ended" | "live request device attempt completed"
            );
        }
    }
}

/// Counts the carrier worker's accepted submits.
struct CopyCounter;

impl<S: tracing::Subscriber> Layer<S> for CopyCounter {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = SubmitFields::default();
        event.record(&mut fields);
        if fields.submitted && fields.accepted {
            if event.metadata().target() == "hub_app::mailbox::requests::network" {
                LIVE_REQUEST_COMPLETIONS.fetch_add(1, Ordering::SeqCst);
            } else {
                COMMITTED_COPIES.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
}

fn init_tracing() {
    let log = std::env::var("SIBLING_CARRIER_LOG").ok().map(|filter| {
        tracing_subscriber::fmt::layer()
            .with_test_writer()
            .with_filter(tracing_subscriber::EnvFilter::new(filter))
    });
    let _ = tracing_subscriber::registry()
        .with(
            CopyCounter.with_filter(
                Targets::new()
                    .with_target("hub_app::dm_history::carrier", tracing::Level::DEBUG)
                    .with_target("hub_app::mailbox::requests::network", tracing::Level::DEBUG),
            ),
        )
        .with(log)
        .try_init();
}

fn committed_copies() -> usize {
    COMMITTED_COPIES.load(Ordering::SeqCst)
}

struct Device {
    name: &'static str,
    app: Arc<HubApp>,
    network: Option<AccountNetworkSupervisor>,
    events: Receiver<StateInvalidation>,
    unlocked: Option<UnlockedLocalDevice>,
    _directory: tempfile::TempDir,
}

impl Device {
    fn open(name: &'static str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let events = app.subscribe_state_invalidations();
        Self {
            name,
            app,
            network: None,
            events,
            unlocked: None,
            _directory: directory,
        }
    }

    /// Starts the network on the loopback port the device's route pins, free again as soon as a
    /// stop returned.
    async fn start(&mut self, mailbox: &Mailbox) {
        self.app
            .configure_mailbox_catalog(mailbox.catalog.clone())
            .unwrap();
        self.network = Some(
            AccountNetworkSupervisor::start(Arc::clone(&self.app), EndpointMode::LocalOnly)
                .await
                .unwrap_or_else(|error| panic!("{}: network start: {error:?}", self.name)),
        );
    }

    /// A graceful stop, as quitting the desktop app: the carrier spends its shutdown flush.
    async fn stop(&mut self) {
        let Some(network) = self.network.take() else {
            return;
        };
        network
            .shutdown()
            .await
            .unwrap_or_else(|error| panic!("{}: network stop: {error:?}", self.name));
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

    fn device_key(&self) -> (DeviceId, u32) {
        let identity = self
            .app
            .store()
            .local_identity()
            .unwrap()
            .expect("identity");
        (identity.device_id(), identity.device_generation())
    }

    fn unlock(&mut self) {
        self.unlocked = Some(self.app.unlock_local_device_windows().unwrap());
    }

    fn keys(&self) -> &DeviceKeyBundle {
        self.unlocked.as_ref().expect("unlocked").signing_device()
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

    fn authority_ready(&self) -> bool {
        let authority = self.app.current_manifest_authority(self.account()).unwrap();
        self.app
            .store()
            .mailbox()
            .confirmed_authority_locator(self.account(), authority.manifest().manifest_id)
            .is_ok()
            && self
                .app
                .store()
                .mailbox()
                .discovery_publication_confirmed(self.account())
                .unwrap()
    }

    fn receive_keys_ready(&self, peer: AccountId) -> bool {
        let repo = self.app.store().mailbox();
        let Some(image) = repo.current_control_image(self.account()).unwrap() else {
            return false;
        };
        image
            .row()
            .own_authority
            .decode()
            .unwrap()
            .routes
            .as_slice()
            .iter()
            .all(|exact| {
                let store = exact.decode().unwrap().store.decode().unwrap().store_id;
                let control = repo.store_control(self.account(), store).unwrap().unwrap();
                let allocation = control.roster.decode().unwrap().allocation;
                let secret = hub_crypto::mailbox::MailboxSecret::from_bytes(image.row().mrs.into());
                let grant = secret.grant_id(store, allocation, peer).unwrap();
                repo.receive_key_candidates(self.account(), store, grant, image.row().epoch)
                    .is_ok_and(|keys| keys.iter().any(|key| key.peer() == peer))
            })
    }

    fn active_devices(&self) -> usize {
        self.app
            .current_manifest_authority(self.account())
            .map(|authority| authority.manifest().id_body.active_devices.len())
            .unwrap_or(0)
    }

    /// Every contact this device's account view holds, as `peer prefix:state`.
    fn contact_states(&self) -> String {
        let Some(checkpoint) = self
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(self.account())
            .ok()
            .flatten()
        else {
            return "unreadable".to_owned();
        };
        checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .map(|contact| {
                format!(
                    "{:02x?}:{:?}:card={}",
                    &contact.peer_account.as_bytes()[..2],
                    contact.state,
                    self.app
                        .store()
                        .hub_cards()
                        .current(contact.peer_account)
                        .ok()
                        .flatten()
                        .is_some()
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn pending_request(&self, peer: AccountId) -> Option<hub_core::ids::FriendRequestId> {
        let checkpoint = self
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(self.account())
            .unwrap()?;
        checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer && contact.state == ContactState::PENDING)
            .and_then(|contact| contact.request_id)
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

    /// Whether this device holds the channel message created by `operation`.
    fn holds_space_message(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        operation: RoomOperationId,
    ) -> bool {
        self.app
            .scoped_rooms()
            .messages(
                self.keys(),
                room,
                channel,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50,
                },
            )
            .is_ok_and(|page| {
                page.messages
                    .iter()
                    .any(|message| message.create_operation_id == operation)
            })
    }

    /// This device's read position in the channel.
    fn read_marker(&self, room: RoomId, channel: RoomChannelId) -> Option<ScopedMessageCursor> {
        self.app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .ok()
            .flatten()
    }

    /// Whether the Space list shows `room` joined, as the desktop's list does.
    fn lists_joined_space(&self, room: RoomId) -> bool {
        self.app.scoped_rooms().list_spaces().is_ok_and(|spaces| {
            spaces
                .iter()
                .any(|space| space.room_id == room && space.is_member)
        })
    }

    /// The Spaces this device lists joined, and those it shows syncing, as `joined/syncing`.
    fn space_counts(&self) -> String {
        let rooms = self.app.scoped_rooms();
        format!(
            "{}/{}",
            rooms
                .list_spaces()
                .map_or(usize::MAX, |spaces| spaces.len()),
            rooms
                .syncing_spaces()
                .map_or(usize::MAX, |spaces| spaces.len())
        )
    }

    fn holds(&self, delivery: DeliveryId) -> bool {
        self.app
            .store()
            .message_archive()
            .message(self.account(), delivery)
            .is_ok_and(|message| message.is_some())
    }

    fn conversation(&self, peer: AccountId) -> Option<ConversationHistoryPage> {
        self.app
            .message_history()
            .page(self.keys(), self.account(), peer, None, 50)
            .ok()
    }

    /// The carrier intents this device still owes its siblings.
    fn carrier_intents(&self) -> usize {
        self.app
            .store()
            .message_archive()
            .carrier_intents(self.account(), 0, hub_store::DM_SIBLING_CARRIER_MAX_INTENTS)
            .map_or(usize::MAX, |intents| intents.len())
    }

    /// Whether this device holds a signed route it can dial `sibling` by.
    fn routes_to(&self, sibling: &Self) -> bool {
        let (device_id, device_generation) = sibling.device_key();
        let Ok(authority) = self.app.current_manifest_authority(self.account()) else {
            return false;
        };
        let Ok(snapshot) = authority.governance().authority_snapshot() else {
            return false;
        };
        self.app
            .store()
            .device_routes()
            .selected_for_dial(
                &snapshot,
                hub_store::DeviceRouteSelector {
                    account_id: self.account(),
                    device_id,
                    device_generation,
                },
                now_ms(),
            )
            .is_ok()
    }

    /// This device's history log head.
    fn history_head(&self) -> u64 {
        self.app.store().message_archive().history_log().unwrap().1
    }

    /// Where this device stands in `sibling`'s history log: what live DM history admitted.
    fn cursor_in(&self, sibling: &Self) -> u64 {
        let (device_id, generation) = sibling.device_key();
        let (log_id, _) = sibling.app.store().message_archive().history_log().unwrap();
        self.app
            .store()
            .message_archive()
            .history_cursor(self.account(), device_id, generation, log_id)
            .unwrap()
    }

    /// Sends `payload` of `content_type` to `peer` as the desktop's send does.
    fn send(&self, peer: AccountId, draft: hub_app::DirectMessageDraft) -> DeliveryId {
        enqueue_friend_packet_for_retry(
            &self.app,
            self.keys(),
            self.account(),
            peer,
            draft.content_type,
            &draft.payload,
            now_ms(),
        )
        .unwrap_or_else(|error| panic!("{}: send: {error:?}", self.name))
        .delivery_id
    }

    fn send_text(&self, peer: AccountId, text: &str) -> DeliveryId {
        let draft = self
            .app
            .message_history()
            .direct_message(self.account(), peer, text, None)
            .unwrap();
        self.send(peer, draft)
    }

    /// The conversation with `peer` as one line, for a failure message.
    fn summary(&self, peer: AccountId) -> String {
        let mut line = format!(
            "{} up={} devices={} spaces={} intents={} contacts=[{}]",
            self.name,
            self.network.is_some(),
            self.active_devices(),
            self.space_counts(),
            self.carrier_intents(),
            self.contact_states(),
        );
        if let Some(sync) = self
            .network
            .as_ref()
            .and_then(|network| network.account_sync_snapshot())
        {
            let _ = write!(
                line,
                " sync=({:?},{:?},{:?})",
                sync.report.last_device_sync_failure,
                sync.report.last_local_state_failure,
                sync.report.last_peer_governance_failure
            );
        }
        if let Some(retry) = self
            .network
            .as_ref()
            .and_then(|network| network.delivery_retry_snapshot())
        {
            let _ = write!(line, " retry={retry:?}");
        }
        let peer_state = self
            .app
            .store()
            .peer_governance()
            .snapshot_with_guard(self.account(), peer)
            .ok()
            .and_then(|(state, _)| state)
            .map(|state| state.frontier.refresh_required);
        let _ = write!(line, " peer_governance={peer_state:?}");
        if self.unlocked.is_none() {
            return line;
        }
        let Some(page) = self.conversation(peer) else {
            return line + " conversation=unreadable";
        };
        let _ = write!(
            line,
            " read_through={:?} messages=[",
            page.read_through_created_at_ms
        );
        for message in &page.messages {
            let _ = write!(
                line,
                "{:02x?}:{:?}:{:?}:edited={}:reactions={} ",
                &message.delivery_id.as_bytes()[..3],
                message.direction,
                message.text,
                message.edited_at_ms.is_some(),
                message.reactions.len(),
            );
        }
        line + "]"
    }
}

/// What the author changed while its siblings were away, as a sibling must show it.
struct Expected {
    peer: AccountId,
    account: AccountId,
    m1: DeliveryId,
    m1_text: String,
    m2: DeliveryId,
    read_through_created_at_ms: u64,
}

impl Expected {
    /// `device` shows m1 edited with the account's reaction, no m2, the read marker, and exactly
    /// the friend's DM and m1: no duplicate.
    fn shown_on(&self, device: &Device) -> bool {
        let Some(page) = device.conversation(self.peer) else {
            return false;
        };
        let m1 = page
            .messages
            .iter()
            .find(|message| message.delivery_id == self.m1);
        page.messages.len() == 2
            && m1.is_some_and(|m1| {
                m1.direction == LocalMessageDirection::Outgoing
                    && m1.text == self.m1_text
                    && m1.edited_at_ms.is_some()
                    && m1.reactions.len() == 1
                    && m1.reactions[0].emoji == EMOJI
                    && m1.reactions[0].reactors == vec![self.account]
            })
            && !page
                .messages
                .iter()
                .any(|message| message.delivery_id == self.m2)
            && page
                .read_through_created_at_ms
                .is_some_and(|read| read >= self.read_through_created_at_ms)
    }
}

/// Drives every device until `done` holds, and returns how long that took; panics after `bound`
/// with what each device shows of its conversation with `peer`.
async fn until(
    devices: &mut [&mut Device],
    peer: AccountId,
    what: &str,
    bound: Duration,
    mut done: impl FnMut(&[&mut Device]) -> bool,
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
                describe(devices, peer)
            );
        }
        assert!(
            started.elapsed() < bound,
            "{what} did not happen within {} s: {}",
            bound.as_secs(),
            describe(devices, peer)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Drives every device for `length`.
async fn drive_for(devices: &mut [&mut Device], length: Duration) {
    let started = Instant::now();
    while started.elapsed() < length {
        for device in devices.iter_mut() {
            device.drive().await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn describe(devices: &[&mut Device], peer: AccountId) -> String {
    devices
        .iter()
        .map(|device| {
            let peer = if device.account() == peer {
                devices
                    .iter()
                    .map(|other| other.account())
                    .find(|account| *account != peer)
                    .unwrap_or(peer)
            } else {
                peer
            };
            device.summary(peer)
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

// Publication can need the next bounded owner-sync or grant turn after device activation.
async fn wait_sibling_authority(devices: &mut [&mut Device], peer: AccountId) {
    until(
        devices,
        peer,
        "current authority on every device",
        Duration::from_secs(60),
        |devices| devices.iter().all(|device| device.authority_ready()),
    )
    .await;
}

/// Retained own sources and soft custody work must settle before the author goes offline.
fn own_work_pending(device: &Device, account: AccountId) -> bool {
    let page = device
        .app
        .store()
        .mailbox()
        .due_sends(account, u64::MAX, None, 64)
        .unwrap();
    assert!(!page.more, "the bounded fixture must fit one send page");
    device.carrier_intents() > 0
        || page.rows.iter().any(|row| {
            row.kind == hub_core::mailbox::copy::InnerKind::OWN_HISTORY
                && (!row.hard_complete || row.soft_pending != 0)
        })
}

/// Pairs `joiner` through `approver`'s running network, then starts the joiner's network.
async fn pair(approver: &mut Device, joiner: &mut Device, mailbox: &Mailbox) {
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
    joiner.start(mailbox).await;
}

struct Mailbox {
    service: Option<hub_mailbox::hosting::HostedService>,
    catalog: hub_net::mailbox_catalog::MailboxCatalog,
    _directory: tempfile::TempDir,
}

impl Mailbox {
    async fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = current_mailbox::start(directory.path()).await;
        Self {
            catalog: current_mailbox::catalog(&service),
            service: Some(service),
            _directory: directory,
        }
    }
}

/// The first device accepts the last device's request; intervening devices are its siblings.
async fn befriend(devices: &mut [&mut Device]) {
    let account = devices[0].account();
    let last = devices.len() - 1;
    let friend_account = devices[last].account();
    let invite = devices[0]
        .network()
        .prepare_friend_invite(now_ms())
        .await
        .unwrap()
        .friend_invite;
    devices[last]
        .network()
        .request_friend_invite(
            invite,
            FriendDisplayName::new("Friend".to_owned()).unwrap(),
            None,
            now_ms(),
        )
        .await
        .unwrap();
    let mut request_id = None;
    until(
        devices,
        friend_account,
        "friend request on the first device",
        SIBLING_BOUND,
        |devices| {
            request_id = devices[0].pending_request(friend_account);
            request_id.is_some()
        },
    )
    .await;
    let request_id = request_id.unwrap();
    devices[0]
        .network()
        .accept_friend(request_id, now_ms())
        .await
        .unwrap();
    until(
        devices,
        friend_account,
        "accepted friendship on every device",
        SIBLING_BOUND,
        |devices| {
            devices[..last]
                .iter()
                .all(|device| device.contact(friend_account) == Some(ContactState::ACCEPTED))
                && devices[last].contact(account) == Some(ContactState::ACCEPTED)
        },
    )
    .await;
    until(
        devices,
        friend_account,
        "mailbox receive keys on every device",
        Duration::from_secs(60),
        |devices| {
            devices.iter().all(|device| {
                device.receive_keys_ready(if device.account() == account {
                    friend_account
                } else {
                    account
                })
            })
        },
    )
    .await;
}

async fn three_siblings_and_a_stranger(mailbox: &Mailbox) -> [Device; 4] {
    let mut d1 = Device::open("d1");
    d1.app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    d1.start(mailbox).await;
    let mut friend = Device::open("friend");
    friend
        .app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    friend.start(mailbox).await;
    let friend_account = friend.account();

    let mut d2 = Device::open("d2");
    pair(&mut d1, &mut d2, mailbox).await;
    let mut d3 = Device::open("d3");
    pair(&mut d1, &mut d3, mailbox).await;
    until(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        friend_account,
        "device list on every sibling",
        SIBLING_BOUND,
        |devices| {
            devices[..3]
                .iter()
                .all(|device| device.active_devices() == 3)
        },
    )
    .await;

    wait_sibling_authority(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        friend_account,
    )
    .await;
    for device in [&mut d1, &mut d2, &mut d3, &mut friend] {
        device.unlock();
    }
    [d1, d2, d3, friend]
}

async fn three_siblings_and_a_friend(mailbox: &Mailbox) -> [Device; 4] {
    let [mut d1, mut d2, mut d3, mut friend] = three_siblings_and_a_stranger(mailbox).await;
    let friend_account = friend.account();
    befriend(&mut [&mut d1, &mut d2, &mut d3, &mut friend]).await;
    // The author dials both others and they dial it: each holds the other's signed route.
    until(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        friend_account,
        "routes between the first device and the others",
        SIBLING_BOUND,
        |devices| {
            (1..3).all(|other| {
                devices[0].routes_to(&*devices[other]) && devices[other].routes_to(&*devices[0])
            })
        },
    )
    .await;
    for device in [&mut d1, &mut d2, &mut d3, &mut friend] {
        device.unlock();
    }
    [d1, d2, d3, friend]
}

async fn three_siblings_and_a_stranger_on_task(mailbox: Mailbox) -> (Mailbox, [Device; 4]) {
    tokio::spawn(async move {
        let devices = three_siblings_and_a_stranger(&mailbox).await;
        (mailbox, devices)
    })
    .await
    .unwrap()
}

async fn three_siblings_and_a_friend_on_task(mailbox: Mailbox) -> (Mailbox, [Device; 4]) {
    tokio::spawn(async move {
        let devices = three_siblings_and_a_friend(&mailbox).await;
        (mailbox, devices)
    })
    .await
    .unwrap()
}

async fn shut_down<const N: usize>(devices: [Device; N], mailbox: Mailbox) {
    for mut device in devices {
        device.stop().await;
        if let Some(unlocked) = device.unlocked.take() {
            unlocked.lock();
        }
    }
    mailbox.service.unwrap().shutdown().await.unwrap();
}

// The scenario is split into phases so no single async poll frame exceeds the
// test thread's 2 MiB stack in debug builds; the phases share this state.
struct ReturnScenario {
    mailbox: Mailbox,
    d1: Device,
    d2: Device,
    d3: Device,
    friend: Device,
    account: AccountId,
    friend_account: AccountId,
    from_friend: DeliveryId,
    d2_cursor: u64,
    d3_cursor: u64,
    copies_before: usize,
    expected: Option<Expected>,
}

async fn setup_return_devices() -> (Mailbox, Device, Device, Device, Device) {
    let mailbox = Mailbox::start().await;
    // The fixture's own poll frames are deep; give them a task of their own
    // instead of stacking them under the test thread's 2 MiB stack.
    let (mailbox, [d1, d2, d3, friend]) = three_siblings_and_a_friend_on_task(mailbox).await;
    (mailbox, d1, d2, d3, friend)
}

async fn prime_return_dm(
    mailbox: Mailbox,
    mut d1: Device,
    mut d2: Device,
    mut d3: Device,
    mut friend: Device,
) -> ReturnScenario {
    let account = d1.account();
    let friend_account = friend.account();

    // The friend's DM, which the author reads later, on every sibling.
    let from_friend = friend.send_text(account, "from the friend");
    until(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        friend_account,
        "the friend's DM on every sibling",
        SIBLING_BOUND,
        |devices| devices[..3].iter().all(|device| device.holds(from_friend)),
    )
    .await;

    // d2 and d3 go away; what they hold of d1's log is what live sync gave them.
    d2.stop().await;
    d3.stop().await;
    let d2_cursor = d2.cursor_in(&d1);
    let d3_cursor = d3.cursor_in(&d1);
    let copies_before = committed_copies();

    ReturnScenario {
        mailbox,
        d1,
        d2,
        d3,
        friend,
        account,
        friend_account,
        from_friend,
        d2_cursor,
        d3_cursor,
        copies_before,
        expected: None,
    }
}

async fn author_changes_while_away(scenario: &mut ReturnScenario) {
    let d1 = &mut scenario.d1;
    let friend = &mut scenario.friend;
    let account = scenario.account;
    let friend_account = scenario.friend_account;

    // d1, alone: sends m1 and m2, edits and reacts to m1, deletes m2, reads the friend's DM.
    let m1 = d1.send_text(friend_account, "m1 sent while the siblings are away");
    let m2 = d1.send_text(friend_account, "m2, deleted while the siblings are away");
    until(
        &mut [&mut *d1, &mut *friend],
        friend_account,
        "m1 and m2 at the friend",
        SIBLING_BOUND,
        |devices| devices[1].holds(m1) && devices[1].holds(m2),
    )
    .await;
    let m1_text = "m1 edited while the siblings are away".to_owned();
    let edit = d1
        .app
        .message_history()
        .edit_draft(d1.keys(), account, friend_account, m1, &m1_text)
        .unwrap();
    d1.send(friend_account, edit);
    let reaction = d1
        .app
        .message_history()
        .reaction_draft(d1.keys(), account, friend_account, m1, EMOJI, true)
        .unwrap();
    d1.send(friend_account, reaction);
    let delete = d1
        .app
        .message_history()
        .delete_draft(account, friend_account, m2)
        .await
        .unwrap();
    d1.send(friend_account, delete);
    let friend_dm_seq = d1
        .conversation(friend_account)
        .unwrap()
        .messages
        .iter()
        .find(|message| message.delivery_id == scenario.from_friend)
        .expect("the friend's DM on d1")
        .archive_seq;
    d1.app
        .message_history()
        .mark_read_through(account, friend_account, friend_dm_seq)
        .unwrap();
    let read_through_created_at_ms = d1
        .conversation(friend_account)
        .unwrap()
        .read_through_created_at_ms
        .expect("d1 read the friend's DM");
    let expected = Expected {
        peer: friend_account,
        account,
        m1,
        m1_text,
        m2,
        read_through_created_at_ms,
    };
    assert!(expected.shown_on(d1), "{}", d1.summary(friend_account));

    // d1's intents settle: every change went to the mailbox, slotted to d2 and d3.
    until(
        &mut [&mut *d1, &mut *friend],
        friend_account,
        "d1's carrier intents settled",
        Duration::from_secs(30),
        |devices| !own_work_pending(devices[0], account),
    )
    .await;
    let carried = committed_copies() - scenario.copies_before;
    assert!(
        carried > 0,
        "current service confirmed the offline own copies"
    );
    d1.stop().await;
    scenario.expected = Some(expected);
}

async fn returning_siblings_converge(scenario: ReturnScenario) {
    let ReturnScenario {
        mailbox,
        mut d1,
        mut d2,
        mut d3,
        mut friend,
        friend_account,
        d2_cursor,
        d3_cursor,
        expected,
        ..
    } = scenario;
    let expected = expected.expect("the author's changes were recorded");

    // d2 returns while d1 and d3 are away: only the mailbox holds d1's changes.
    d2.start(&mailbox).await;
    until(
        &mut [&mut d2, &mut friend],
        friend_account,
        "d1's changes on d2 from the mailbox",
        SIBLING_BOUND,
        |devices| expected.shown_on(&*devices[0]),
    )
    .await;
    assert!(d1.network.is_none() && d3.network.is_none());
    assert_eq!(
        d2.cursor_in(&d1),
        d2_cursor,
        "no live DM history session gave d2 any of d1's log"
    );

    // d3 returns too, d1 still away.
    d3.start(&mailbox).await;
    until(
        &mut [&mut d2, &mut d3, &mut friend],
        friend_account,
        "d1's changes on d3",
        SIBLING_BOUND,
        |devices| expected.shown_on(&*devices[1]),
    )
    .await;
    assert_eq!(
        d3.cursor_in(&d1),
        d3_cursor,
        "no live DM history session gave d3 any of d1's log"
    );

    // d1 returns: live sync converges with the copies the others admitted, without a
    // duplicate, and the mailbox holds no own-account copy any more.
    d1.start(&mailbox).await;
    until(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        friend_account,
        "live DM history between the author and the others",
        Duration::from_secs(45),
        |devices| {
            let (d1, d2, d3): (&Device, &Device, &Device) =
                (&*devices[0], &*devices[1], &*devices[2]);
            d2.cursor_in(d1) == d1.history_head()
                && d3.cursor_in(d1) == d1.history_head()
                && d1.cursor_in(d2) == d2.history_head()
                && d1.cursor_in(d3) == d3.history_head()
        },
    )
    .await;
    for device in [&d1, &d2, &d3] {
        assert!(
            expected.shown_on(device),
            "duplicate or missing after d1's return: {}",
            device.summary(friend_account)
        );
    }
    shut_down([d1, d2, d3, friend], mailbox).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_returning_sibling_gets_a_sent_dm_and_its_changes_from_the_mailbox_while_the_author_is_offline()
 {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(360), async {
        let (mailbox, d1, d2, d3, friend) = setup_return_devices().await;
        let mut scenario = prime_return_dm(mailbox, d1, d2, d3, friend).await;
        author_changes_while_away(&mut scenario).await;
        returning_siblings_converge(scenario).await;
    })
    .await
    .expect("the sibling mailbox carrier must not hang");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn online_siblings_get_sent_dms_live_without_a_mailbox_copy() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(300), async {
        let mailbox = Mailbox::start().await;
        let (mailbox, [mut d1, mut d2, mut d3, mut friend]) =
            three_siblings_and_a_friend_on_task(mailbox).await;
        let account = d1.account();
        let friend_account = friend.account();
        let copies_before = committed_copies();

        let sent = (0..5)
            .map(|index| d1.send_text(friend_account, &format!("live DM {index}")))
            .collect::<Vec<_>>();
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            friend_account,
            "five DMs on the online siblings",
            SIBLING_BOUND,
            |devices| {
                devices[1..3]
                    .iter()
                    .all(|device| sent.iter().all(|delivery| device.holds(*delivery)))
            },
        )
        .await;
        // Past the author's grace: every intent was confirmed live and dropped unsubmitted.
        drive_for(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            QUIET_AFTER_SEND,
        )
        .await;
        assert_eq!(d1.carrier_intents(), 0, "{}", d1.summary(friend_account));
        assert_eq!(
            committed_copies(),
            copies_before,
            "the author submitted a mailbox copy although every sibling was online"
        );
        assert!(!own_work_pending(&d1, account));

        shut_down([d1, d2, d3, friend], mailbox).await;
    })
    .await
    .expect("live sibling sync must not hang");
}

/// The swarm's `sibling_pair_rejoin` Space case end to end (chaos seed 7, episode e05): d1 joins
/// the friend's Space by an invite while d2 is away, and the returning d2 lists it within
/// [`RETURNING_SPACE_BOUND`]. In the swarm d2's session runtime read the Space's directory record
/// before account sync announced it, and fetched the Space only once it restarted; that
/// interleaving is pinned by the session runtime's
/// `a_directory_record_a_pass_read_first_still_has_its_space_fetched`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_returning_sibling_lists_a_space_its_account_joined_while_it_was_away() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(300), async {
        let mailbox = Mailbox::start().await;
        let (mailbox, [mut d1, mut d2, mut d3, mut friend]) =
            three_siblings_and_a_friend_on_task(mailbox).await;
        let account = d1.account();
        let friend_account = friend.account();
        let room = friend
            .app
            .scoped_rooms()
            .create_space(friend.keys(), "Joined while away", now_ms())
            .unwrap()
            .room_id;
        // A Space every device holds, whose sessions start again as d2 returns, while its
        // account sync runs: as in the swarm, its session runtime is busy then.
        let held = d1
            .app
            .scoped_rooms()
            .create_space(d1.keys(), "Held by every device", now_ms())
            .unwrap()
            .room_id;
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            friend_account,
            "the account's own Space on every device",
            SIBLING_BOUND,
            |devices| {
                devices[..3]
                    .iter()
                    .all(|device| device.lists_joined_space(held))
            },
        )
        .await;

        // The swarm's `sibling_pair_rejoin` order: d3 and d1 leave; d2, alone, sends a DM and
        // leaves too; d1 and d3 return while d2 is away, and d1 joins the friend's Space by an
        // invite, which d3 lists too.
        d3.stop().await;
        d1.stop().await;
        let alone = d2.send_text(friend_account, "sent by d2 alone");
        until(
            &mut [&mut d2, &mut friend],
            friend_account,
            "d2's DM at the friend",
            SIBLING_BOUND,
            |devices| devices[1].holds(alone),
        )
        .await;
        until(
            &mut [&mut d2, &mut friend],
            friend_account,
            "d2's ordinary own custody settled",
            Duration::from_secs(30),
            |devices| !own_work_pending(devices[0], account),
        )
        .await;
        d2.stop().await;
        d1.start(&mailbox).await;
        d3.start(&mailbox).await;
        until(
            &mut [&mut d1, &mut d3, &mut friend],
            friend_account,
            "d2's DM on the returning d1 and d3",
            SIBLING_BOUND,
            |devices| devices[..2].iter().all(|device| device.holds(alone)),
        )
        .await;
        let ticket = friend
            .app
            .scoped_rooms()
            .invite(friend.keys(), room, account, now_ms())
            .unwrap();
        let hint = friend.network().scoped_endpoint_hint().unwrap().unwrap();
        let joined = d1
            .network()
            .redeem_scoped_invite(ScopedInviteTicket {
                issuer_endpoint_hint: Some(hint),
                ..ticket
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(joined, room);
        until(
            &mut [&mut d1, &mut d3, &mut friend],
            friend_account,
            "the Space joined on the online siblings",
            SIBLING_BOUND,
            |devices| {
                devices[..2]
                    .iter()
                    .all(|device| device.lists_joined_space(room))
            },
        )
        .await;

        // As in the swarm, d2 comes back well after its siblings' dials to it for the Space
        // failed: each keeps its session with the other and dials d2 no more.
        drive_for(&mut [&mut d1, &mut d3, &mut friend], Duration::from_secs(5)).await;

        // d2 returns and lists it as its siblings do.
        d2.start(&mailbox).await;
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            friend_account,
            "the Space on the returning sibling",
            RETURNING_SPACE_BOUND,
            |devices| devices[1].lists_joined_space(room),
        )
        .await;

        shut_down([d1, d2, d3, friend], mailbox).await;
    })
    .await
    .expect("a returning sibling's Space catch-up must not hang");
}

/// Owner decision 2026-11-21: a phone and a desktop rarely online together. d1 reads a Space
/// channel while d2 is away, then goes away itself; d2 comes back alone and shows the channel
/// read, from the account's own mailbox alone: no sibling was online to sync it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_returning_sibling_shows_a_space_read_its_offline_sibling_made() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(360), async {
        let mailbox = Mailbox::start().await;
        let (mailbox, [mut d1, mut d2, mut d3, mut friend]) =
            three_siblings_and_a_friend_on_task(mailbox).await;
        let account = d1.account();
        let friend_account = friend.account();

        // The friend's Space, joined by the account, with a message every device holds.
        let room = friend
            .app
            .scoped_rooms()
            .create_space(friend.keys(), "Read on one device", now_ms())
            .unwrap()
            .room_id;
        let ticket = friend
            .app
            .scoped_rooms()
            .invite(friend.keys(), room, account, now_ms())
            .unwrap();
        let hint = friend.network().scoped_endpoint_hint().unwrap().unwrap();
        d1.network()
            .redeem_scoped_invite(ScopedInviteTicket {
                issuer_endpoint_hint: Some(hint),
                ..ticket
            })
            .await
            .unwrap()
            .unwrap();
        let rooms = friend.app.scoped_rooms();
        let channel = rooms
            .create_channel(friend.keys(), room, "general", now_ms())
            .unwrap();
        rooms
            .ensure_writer_lane(friend.keys(), room, channel, now_ms())
            .unwrap();
        // A first message every device holds: a device that synced the Space reads the
        // backlog its first catch-up found, so only a message after it counts as unread.
        let mut message = None;
        for text in ["backlog before the catch-up", "read me on one device"] {
            let sent = rooms
                .send_text(friend.keys(), room, channel, text, now_ms())
                .unwrap()
                .operation_id;
            until(
                &mut [&mut d1, &mut d2, &mut d3, &mut friend],
                friend_account,
                "the friend's channel message on every sibling",
                Duration::from_secs(60),
                |devices| {
                    devices[..3]
                        .iter()
                        .all(|device| device.holds_space_message(room, channel, sent))
                },
            )
            .await;
            message = Some(sent);
        }
        let message = message.unwrap();
        let d2_before = d2.read_marker(room, channel);

        // d2 and d3 go away; d1 reads the message and its copy settles in the mailbox.
        d2.stop().await;
        d3.stop().await;
        let read = d1
            .app
            .scoped_rooms()
            .mark_channel_read(room, channel, message)
            .unwrap();
        assert_eq!(d1.read_marker(room, channel), Some(read));
        assert_ne!(d2_before, Some(read), "d2 had not read it");
        // The read record is signed within the read spacing; its copy then waits out the
        // author's grace and goes to the mailbox.
        until(
            &mut [&mut d1, &mut friend],
            friend_account,
            "d1 owes its siblings the Space reads copy",
            SIBLING_BOUND,
            |devices| own_work_pending(devices[0], account),
        )
        .await;
        until(
            &mut [&mut d1, &mut friend],
            friend_account,
            "d1's Space reads copy settled in the mailbox",
            Duration::from_secs(30),
            |devices| !own_work_pending(devices[0], account),
        )
        .await;
        d1.stop().await;

        // d2 returns alone: only the mailbox holds d1's read.
        d2.start(&mailbox).await;
        until(
            &mut [&mut d2, &mut friend],
            friend_account,
            "d1's Space read on d2 from the mailbox",
            SIBLING_BOUND,
            |devices| devices[0].read_marker(room, channel) == Some(read),
        )
        .await;
        assert!(d1.network.is_none() && d3.network.is_none());
        let unread = d2
            .app
            .scoped_rooms()
            .channels(room)
            .unwrap()
            .into_iter()
            .find(|summary| summary.channel_id == channel)
            .unwrap()
            .unread_count;
        assert_eq!(unread, 0, "d2 shows the channel read");

        shut_down([d1, d2, d3, friend], mailbox).await;
    })
    .await
    .expect("a Space read carried by the mailbox must not hang");
}

async fn accept_on_a_different_sibling(mailbox_down: bool) {
    init_tracing();
    let mut mailbox = Mailbox::start().await;
    let mut service = mailbox.service.take();
    let mut d1 = Device::open("pending-d1");
    let mut friend = Device::open("pending-friend");
    for device in [&mut d1, &mut friend] {
        device
            .app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        device.start(&mailbox).await;
    }
    let account = d1.account();
    let peer = friend.account();
    let mut d2 = Device::open("pending-d2");
    let mut d3 = Device::open("pending-d3");
    pair(&mut d1, &mut d2, &mailbox).await;
    pair(&mut d1, &mut d3, &mailbox).await;
    until(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        peer,
        "paired pending-card fixture",
        SIBLING_BOUND,
        |devices| {
            devices[..3]
                .iter()
                .all(|device| device.active_devices() == 3)
        },
    )
    .await;
    wait_sibling_authority(&mut [&mut d1, &mut d2, &mut d3, &mut friend], peer).await;
    d1.stop().await;
    d3.stop().await;
    let invite = d2
        .network()
        .prepare_friend_invite(now_ms())
        .await
        .unwrap()
        .friend_invite;
    d2.stop().await;
    let requested = friend
        .network()
        .request_friend_invite(
            invite,
            FriendDisplayName::new("Friend".into()).unwrap(),
            None,
            now_ms(),
        )
        .await
        .unwrap();
    until(
        &mut [&mut friend], account, "request custody before the recipient returns",
        Duration::from_secs(60),
        |devices| devices[0].app.store().mailbox()
            .request_intent(peer, *requested.delivery.request_id.as_bytes()).unwrap()
            .is_some_and(|row| row.destinations.as_slice().iter().any(|exact|
                exact.decode().unwrap().state == hub_core::mailbox::storage_types::client_request::RequestDeliveryState::COMMITTED)),
    ).await;
    // Startup is the explicit foreground fetch; there is no short unsolicited-request timer.
    d2.start(&mailbox).await;
    until(
        &mut [&mut d2, &mut friend],
        peer,
        "request reaches d2 only",
        SIBLING_BOUND,
        |devices| devices[0].pending_request(peer) == Some(requested.delivery.request_id),
    )
    .await;
    assert_eq!(d1.contact(peer), None);
    assert_eq!(d3.contact(peer), None);
    assert!(d1.app.store().hub_cards().current(peer).unwrap().is_none());
    if mailbox_down {
        service.take().unwrap().shutdown().await.unwrap();
    }
    // Pending consent travels as R; accepting it needs no cached peer profile card.
    d1.start(&mailbox).await;
    d3.start(&mailbox).await;
    until(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        peer,
        "pending request reaches d1",
        SIBLING_BOUND,
        |devices| devices[0].pending_request(peer) == Some(requested.delivery.request_id),
    )
    .await;
    d2.stop().await;
    if mailbox_down {
        let unavailable = d1
            .network()
            .accept_friend(requested.delivery.request_id, now_ms())
            .await;
        assert!(
            matches!(unavailable, Err(hub_app::AccountFriendControlError::Outbound(error))
            if matches!(error.as_ref(), hub_app::FriendControlOutboundError::Discovery(_)))
        );
        assert_eq!(d1.contact(peer), Some(ContactState::PENDING));
        assert!(
            d1.app
                .store()
                .mailbox()
                .load_ticket(account, peer)
                .unwrap()
                .is_none()
        );
        service = Some(current_mailbox::start(mailbox._directory.path()).await);
        // Isolated loopback hints are captured when an endpoint binds.
        d1.stop().await;
        d1.start(&mailbox).await;
    }
    let accepted = d1
        .network()
        .accept_friend(requested.delivery.request_id, now_ms())
        .await
        .unwrap();
    assert_eq!(
        accepted.delivery.path,
        hub_app::FriendDeliveryPath::DirectReceipt
    );
    d2.start(&mailbox).await;
    until(
        &mut [&mut d1, &mut d2, &mut d3, &mut friend],
        peer,
        "all devices accept d2's request through d1",
        SIBLING_BOUND,
        |devices| {
            devices[..3]
                .iter()
                .all(|device| device.contact(peer) == Some(ContactState::ACCEPTED))
                && devices[3].contact(account) == Some(ContactState::ACCEPTED)
        },
    )
    .await;
    for mut device in [d1, d2, d3, friend] {
        device.stop().await;
    }
    if let Some(service) = service {
        service.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d2_receives_and_d1_accepts_the_pending_friend_request() {
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(
        Duration::from_secs(300),
        accept_on_a_different_sibling(false),
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_request_syncs_with_mailbox_down_and_acceptance_waits_for_latest_authority() {
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(
        Duration::from_secs(300),
        accept_on_a_different_sibling(true),
    )
    .await
    .unwrap();
}

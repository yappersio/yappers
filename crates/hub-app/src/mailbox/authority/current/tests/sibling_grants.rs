//! A grant only an offline sibling knows never holds the account's device list back, and holds
//! every other record as before.
//!
//! Two copies of one account folder stand for the two devices: each keeps its own grant ledger,
//! roster and device list, and only one is online at a time. No platform vault is needed.
use super::scripted::{Fault, Host};
use super::*;
use crate::mailbox::tickets::prepare_reply_grants;
use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId},
    mailbox::{
        provisioning::RosterSlot,
        records::{RecordHead, RecordKind},
    },
};
use hub_crypto::{RootVaultSession, mailbox::MailboxSecret};
use hub_store::mailbox::control::{OwnGrantChange, OwnGrantPolicy};
use std::path::Path;

const FRIEND: AccountId = AccountId::from_bytes([0x61; 32]);
const POLICY: OwnGrantPolicy = OwnGrantPolicy {
    max_items: 32,
    max_bytes: 1024 * 1024,
    message_wakes_per_hour: 20,
    call_wakes_per_hour: 4,
};

struct Online {
    app: Arc<HubApp>,
    node: LocalDeviceNode,
}
impl Online {
    async fn start(host: &Host, folder: &Path) -> Self {
        let app = Arc::new(HubApp::open(Some(folder)).unwrap());
        host.configure(&app);
        let node = app
            .unlock_local_device_password(
                &VaultPassword::new(ACCOUNT_PASSWORD),
                hub_core::time::unix_now_ms_saturating(),
            )
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        host.lookup(node.endpoint());
        Self { app, node }
    }
    async fn stop(self) {
        stop(self.app, self.node).await;
    }
    fn account(&self) -> AccountId {
        self.node.identity().account_id()
    }
    async fn turn(&self) -> AuthorityPublishReport {
        turn(&self.app, &self.node).await
    }
    async fn complete(&self) {
        // As the app does after its own changes: the recovery record needs a settled contact view.
        self.app.rebuild_account_view(self.account()).unwrap();
        for turn in 1.. {
            if self.turn().await.complete() {
                return;
            }
            assert!(turn < 8, "the sibling's records must be confirmed");
        }
    }
    fn root(&self) -> RootVaultSession {
        self.app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(self.account(), hub_crypto::VaultRecordKind::Root),
                &VaultPassword::new(ACCOUNT_PASSWORD),
                hub_core::time::unix_now_ms_saturating(),
            )
            .unwrap()
    }
    /// Adds one device to the account's list, as an approved pairing does.
    fn add_device(&self, marker: u8) -> GovernanceEnvelope {
        let base = self.app.current_manifest_authority(self.account()).unwrap();
        let operation = self
            .root()
            .root()
            .authorize_device(
                &DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap(),
                IrohEndpointId::from_bytes([marker; 32]),
                GovernanceRefs::new(
                    base.manifest()
                        .id_body
                        .governance_heads
                        .clone()
                        .into_inner(),
                )
                .unwrap(),
                base.operations()
                    .iter()
                    .map(|op| op.unsigned.id_body.logical_height)
                    .max()
                    .unwrap()
                    + 1,
            )
            .unwrap();
        super::union::install(&self.app, self.account(), operation.clone());
        operation
    }
    fn knows(&self, operation: &GovernanceEnvelope) -> bool {
        self.app
            .current_manifest_authority(self.account())
            .unwrap()
            .operations()
            .contains(operation)
    }
    /// The reply grant a friend request or an acceptance writes on the device that sends it.
    fn grant_friend(&self) {
        let catalog = self.app.mailbox_catalog().unwrap();
        prepare_reply_grants(
            true,
            self.app.store(),
            self.account(),
            FRIEND,
            &self.node.shared_signing_device(),
            |store| catalog.pin(store).map(|pin| pin.service_key()),
        )
        .unwrap();
    }
    fn change_grant(&self, host: &Host, peer: AccountId, change: OwnGrantChange) {
        self.app
            .store()
            .mailbox()
            .prepare_own_grant(
                &self.node.shared_signing_device(),
                self.account(),
                peer,
                host.service.store_id(),
                change,
            )
            .unwrap();
    }
    /// Signs the next roster revision with one more slot and installs it here only.
    fn add_slot(&self, host: &Host) {
        let root = self.root();
        let service = host.service.store_id();
        let mut state = self
            .app
            .store()
            .mailbox()
            .current_sync_state(self.account())
            .unwrap()
            .unwrap();
        let mut roster = state.rosters.as_slice()[0].decode().unwrap();
        let key = DeviceKeyBundle::generate(1, &mut OsEntropy)
            .unwrap()
            .derive_mailbox_slot(service, roster.allocation)
            .unwrap();
        let mut slots = roster
            .slots
            .as_slice()
            .iter()
            .map(|slot| slot.decode().unwrap())
            .collect::<Vec<_>>();
        slots.push(RosterSlot {
            slot: hub_crypto::mailbox::slot_id(key.public_key(), service).unwrap(),
            slot_key: key.public_key().into_bytes(),
            pending: false,
            activation_rule: None,
            ext: Default::default(),
        });
        slots.sort_by_key(|slot| slot.slot);
        roster.slots = hub_core::bounded::BoundedVec::new(
            slots
                .iter()
                .map(|slot| CanonicalBytes::from_value(slot).unwrap())
                .collect(),
        )
        .unwrap();
        roster.revision += 1;
        let signed = root
            .mailbox_root(service)
            .unwrap()
            .recovery_signing()
            .sign_root_slot_roster(host.service.service_key(), roster)
            .unwrap();
        state.rosters =
            hub_core::bounded::BoundedVec::new(vec![CanonicalBytes::from_value(&signed).unwrap()])
                .unwrap();
        state.publisher_revision += 1;
        let prepared = self
            .app
            .store()
            .mailbox()
            .prepare_control_image(self.account(), state, |_| Some(host.service.service_key()))
            .unwrap();
        self.app
            .store()
            .mailbox()
            .install_control_image(prepared)
            .unwrap();
    }
    async fn head(&self, host: &Host, kind: RecordKind) -> RecordHead {
        let resources = self.app.mailbox_resources.get(self.account()).unwrap();
        let connections = AccountMailboxConnections::with_account_resources(
            self.account(),
            self.app.shared_store(),
            self.node.shared_signing_device(),
            self.app.mailbox_catalog().unwrap(),
            &resources,
            false,
        );
        let mut opportunity = resources.fetch.begin().unwrap();
        connections
            .connect_configured_slot(
                opportunity.deadline(),
                &mut opportunity,
                self.node.endpoint(),
                host.service.store_id(),
                None,
                hub_core::time::unix_now_ms_saturating(),
                &mut OsEntropy,
            )
            .await
            .unwrap()
            .owned_record(&mut opportunity, kind, None, 0)
            .await
            .unwrap()
            .head
            .decode()
            .unwrap()
    }
    async fn heads(&self, host: &Host) -> [RecordHead; 3] {
        [
            self.head(host, RecordKind::ACCOUNT_AUTHORITY).await,
            self.head(host, RecordKind::REQUEST_POLICY).await,
            self.head(host, RecordKind::RECOVERY).await,
        ]
    }
    /// One turn that may write nothing at all, and says that a sibling is needed.
    async fn assert_blocked(&self, host: &Host) {
        let before = self.heads(host).await;
        host.script.lock().unwrap().puts.clear();
        for _ in 0..3 {
            let report = self.turn().await;
            assert_eq!(
                (report.published, report.recovered, report.pages),
                (0, 0, 0)
            );
            assert!(report.owner_sync_needed);
        }
        assert!(host.script.lock().unwrap().puts.is_empty());
        assert!(self.heads(host).await == before);
    }
    /// The device list is published once; the policy and the recovery record stay as they were.
    async fn assert_only_the_device_list_is_published(&self, host: &Host) {
        let [authority, policy, recovery] = self.heads(host).await;
        self.add_device(0x71);
        host.script.lock().unwrap().puts.clear();
        for turn in 0..4 {
            let report = self.turn().await;
            assert_eq!(report.published, 1, "turn {turn}");
            assert_eq!(report.recovered, 0);
            assert!(report.owner_sync_needed && !report.complete());
        }
        assert_eq!(host.script.lock().unwrap().puts.len(), 1);
        let [now, policy_now, recovery_now] = self.heads(host).await;
        assert_eq!(now.revision, authority.revision + 1);
        assert_eq!(now.expected_current, Some(authority.record_id));
        assert!(policy_now == policy && recovery_now == recovery);
        assert!(
            self.app
                .store()
                .mailbox()
                .discovery_publication_confirmed(self.account())
                .unwrap()
        );
    }
}

async fn stop(app: Arc<HubApp>, node: LocalDeviceNode) {
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    // The last owner closes the database here, so the folder is whole when this returns.
    let store = app.shared_store();
    close(app).await;
    close(store).await;
}
async fn close<T>(mut shared: Arc<T>) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            match Arc::try_unwrap(shared) {
                Ok(last) => return drop(last),
                Err(held) => shared = held,
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the app closes its folder");
}

/// One account whose records are all confirmed, in two folders. `prepare` runs before the copy.
async fn devices(
    host: &Host,
    prepare: impl FnOnce(&Online),
) -> (tempfile::TempDir, tempfile::TempDir) {
    let (first, app, node) = host.account().await;
    let online = Online { app, node };
    prepare(&online);
    online.complete().await;
    online.stop().await;
    let second = tempfile::tempdir().unwrap();
    copy(first.path(), second.path());
    // ADR 0067: the copy is sealed under the source folder's data key.
    hub_store::data_key::share_key(first.path(), second.path()).unwrap();
    (first, second)
}
fn copy(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[tokio::test]
async fn a_new_device_list_is_published_while_the_sibling_that_wrote_a_grant_is_offline() {
    let host = Host::new().await;
    let (ours, theirs) = devices(&host, |_| {}).await;
    let sibling = Online::start(&host, theirs.path()).await;
    sibling.grant_friend();
    sibling.complete().await;
    sibling.stop().await;

    let device = Online::start(&host, ours.path()).await;
    device.assert_only_the_device_list_is_published(&host).await;
    let list = device
        .app
        .current_manifest_authority(device.account())
        .unwrap()
        .manifest()
        .manifest_id;
    device.stop().await;

    // Back online the sibling learns the device list and, knowing every grant, writes the rest.
    let sibling = Online::start(&host, theirs.path()).await;
    assert!(sibling.turn().await.authority_changed);
    assert_eq!(
        sibling
            .app
            .current_manifest_authority(sibling.account())
            .unwrap()
            .manifest()
            .manifest_id,
        list
    );
    sibling.complete().await;
    sibling.stop().await;
    host.shutdown().await;
}

/// The store keeps the sibling's decision for a grant both devices hold: a newer one, or another
/// one at the same revision.
#[tokio::test]
async fn a_grant_the_sibling_decided_otherwise_does_not_hold_the_device_list_back() {
    for same_revision in [false, true] {
        let host = Host::new().await;
        let (ours, theirs) = devices(&host, |online| {
            if !same_revision {
                online.change_grant(&host, FRIEND, OwnGrantChange::Activate(POLICY));
            }
        })
        .await;
        let sibling = Online::start(&host, theirs.path()).await;
        let change = if same_revision {
            OwnGrantChange::Activate(OwnGrantPolicy {
                max_items: 7,
                ..POLICY
            })
        } else {
            OwnGrantChange::Rotate
        };
        sibling.change_grant(&host, FRIEND, change);
        sibling.complete().await;
        sibling.stop().await;
        let device = Online::start(&host, ours.path()).await;
        if same_revision {
            device.change_grant(&host, FRIEND, OwnGrantChange::Activate(POLICY));
        }
        device.assert_only_the_device_list_is_published(&host).await;
        device.stop().await;
        host.shutdown().await;
    }
}

/// With more grants than one replay page, a difference on the first page still holds the policy
/// and the recovery record on every later page.
#[tokio::test]
async fn a_difference_on_an_early_grant_page_is_remembered_until_the_replay_ends() {
    let host = Host::new().await;
    let peers = (0..70_u8)
        .map(|index| AccountId::from_bytes([0x80 + index; 32]))
        .collect::<Vec<_>>();
    let (ours, theirs) = devices(&host, |online| {
        for peer in &peers {
            online.change_grant(&host, *peer, OwnGrantChange::Activate(POLICY));
        }
    })
    .await;
    let sibling = Online::start(&host, theirs.path()).await;
    let service = host.service.store_id();
    let mailbox = sibling.app.store().mailbox();
    let image = mailbox
        .current_control_image(sibling.account())
        .unwrap()
        .unwrap();
    let allocation = mailbox
        .store_control(sibling.account(), service)
        .unwrap()
        .unwrap()
        .roster
        .decode()
        .unwrap()
        .allocation;
    let secret = MailboxSecret::from_bytes(image.row().mrs.into());
    let first = *peers
        .iter()
        .min_by_key(|peer| secret.grant_id(service, allocation, **peer).unwrap())
        .unwrap();
    sibling.change_grant(&host, first, OwnGrantChange::Rotate);
    for _ in 0..4 {
        sibling.turn().await;
    }
    sibling.complete().await;
    sibling.stop().await;
    let device = Online::start(&host, ours.path()).await;
    device.assert_only_the_device_list_is_published(&host).await;
    device.stop().await;
    host.shutdown().await;
}

/// A device behind the store's roster, or with another roster at the same revision, writes
/// nothing: this is what a device that missed a removal looks like.
#[tokio::test]
async fn a_device_with_another_roster_writes_no_record() {
    for same_revision in [false, true] {
        let host = Host::new().await;
        let (ours, theirs) = devices(&host, |_| {}).await;
        let sibling = Online::start(&host, theirs.path()).await;
        sibling.add_slot(&host);
        sibling.grant_friend();
        sibling.complete().await;
        sibling.stop().await;
        let device = Online::start(&host, ours.path()).await;
        if same_revision {
            device.add_slot(&host);
        }
        device.add_device(0x72);
        device.assert_blocked(&host).await;
        device.stop().await;
        host.shutdown().await;
    }
}

/// New discovery keys change no roster. A device that missed them cannot read the record sealed
/// with them and never replaces it or the newer request policy.
#[tokio::test]
async fn a_device_that_missed_new_discovery_keys_writes_no_record() {
    let host = Host::new().await;
    let (ours, theirs) = devices(&host, |_| {}).await;
    let sibling = Online::start(&host, theirs.path()).await;
    super::access::rotate(&sibling.app, &sibling.root());
    sibling.complete().await;
    sibling.stop().await;
    let device = Online::start(&host, ours.path()).await;
    device.add_device(0x73);
    device.assert_blocked(&host).await;
    device.stop().await;
    host.shutdown().await;
}

#[tokio::test]
async fn an_older_device_list_joins_the_newer_one_and_never_replaces_it() {
    let host = Host::new().await;
    let (ours, theirs) = devices(&host, |_| {}).await;
    let sibling = Online::start(&host, theirs.path()).await;
    sibling.grant_friend();
    let newer = sibling.add_device(0x74);
    sibling.complete().await;
    let published = sibling.head(&host, RecordKind::ACCOUNT_AUTHORITY).await;
    sibling.stop().await;

    let device = Online::start(&host, ours.path()).await;
    let own = device.add_device(0x75);
    host.script.lock().unwrap().puts.clear();
    let report = device.turn().await;
    assert!(report.authority_changed && report.published == 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(device.head(&host, RecordKind::ACCOUNT_AUTHORITY).await == published);
    assert!(device.knows(&newer) && device.knows(&own));
    assert_eq!(device.turn().await.published, 1);
    device.stop().await;

    let sibling = Online::start(&host, theirs.path()).await;
    assert!(sibling.turn().await.authority_changed);
    assert!(sibling.knows(&newer) && sibling.knows(&own));
    sibling.stop().await;
    host.shutdown().await;
}

/// The device reads an old record, replayed or read before a sibling wrote: the store refuses
/// the write, because the record it would replace is no longer the current one.
#[tokio::test]
async fn a_write_over_a_record_that_is_no_longer_current_is_refused() {
    let host = Host::new().await;
    let (ours, theirs) = devices(&host, |_| {}).await;
    let sibling = Online::start(&host, theirs.path()).await;
    let old = host.current(&sibling.app, &sibling.node).await;
    sibling.grant_friend();
    sibling.add_device(0x76);
    sibling.complete().await;
    let published = sibling.head(&host, RecordKind::ACCOUNT_AUTHORITY).await;
    sibling.stop().await;

    let device = Online::start(&host, ours.path()).await;
    device.add_device(0x77);
    {
        let mut script = host.script.lock().unwrap();
        script.fault = Fault::Current(Some(old));
        script.puts.clear();
    }
    assert_eq!(device.turn().await.published, 0);
    {
        let mut script = host.script.lock().unwrap();
        assert_eq!(script.puts.len(), 1, "the write was tried");
        script.fault = Fault::Pass;
    }
    assert!(device.head(&host, RecordKind::ACCOUNT_AUTHORITY).await == published);
    device.stop().await;
    host.shutdown().await;
}

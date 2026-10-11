//! AS-7 row 25, RV-10 (`docs/design/protocol-guarantees.md`): a device its
//! own account revoked refuses to author profile, relationship and
//! Space-directory operations (`LocalDeviceInactive`), and writes nothing.
//! The device stays unlocked, with its keys and cards in hand, as a device
//! whose revocation reached it while it runs: only its account's current
//! manifest no longer lists it.

use std::sync::Arc;

use hub_core::{
    domain::ProfileDisplayName,
    friend::FriendDisplayName,
    governance::GovernanceRefs,
    hub_card::HubCard,
    ids::{AccountId, IrohEndpointId},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword, VaultRecordKind};
use hub_net::{EndpointMode, IrohEndpointAddr};
use hub_store::SourceSelector;

use super::space_directory::SpaceDirectoryError;
use crate::{
    AcceptFriendRequestError, DefaultMailboxRoute, HubApp, InitialVaultProtector,
    ProfileAuthoringError, ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate,
};

/// One account on one device, its keys and its published card in hand.
struct Account {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    card: HubCard,
    password: &'static str,
}

impl Account {
    async fn create(password: &'static str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let vault_password = VaultPassword::new(password);
        let account_id = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .unwrap()
            .account()
            .identity()
            .account_id();
        let node = app
            .unlock_local_device_password(&vault_password, 1)
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let mailbox =
            DefaultMailboxRoute::from_endpoint_addr(IrohEndpointAddr::new(node.endpoint().id()))
                .unwrap();
        let card = node
            .prepare_local_hub_card(&app, &mailbox, now_ms())
            .unwrap()
            .card()
            .clone();
        let device = node.shared_signing_device();
        node.shutdown().await;
        Self {
            _dir: dir,
            app,
            account_id,
            device,
            card,
            password,
        }
    }

    fn selector(&self) -> SourceSelector {
        SourceSelector {
            account_id: self.account_id,
            device_id: self.device.device_id(),
            device_generation: self.device.generation(),
        }
    }

    /// The account root pairs a second device, then revokes this one, and
    /// this device's store holds both.
    fn revoke_this_device(&self) {
        let store = self.app.store();
        let old = self
            .app
            .current_manifest_authority(self.account_id)
            .unwrap();
        let heads = old.manifest().id_body.governance_heads.as_slice().to_vec();
        let root = store
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(self.account_id, VaultRecordKind::Root),
                &VaultPassword::new(self.password),
                1,
            )
            .unwrap();
        let replacement = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let add = root
            .root()
            .authorize_device(
                &replacement,
                IrohEndpointId::from_bytes([0x6b; 32]),
                old.manifest().id_body.mailbox_inbox_id,
                GovernanceRefs::new(heads.clone()).unwrap(),
                1,
            )
            .unwrap();
        store.governance().append(&add, &heads).unwrap();
        let revoke = root
            .root()
            .revoke_device(
                self.device.device_id(),
                self.device.generation(),
                0,
                None,
                GovernanceRefs::new(vec![add.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        store
            .governance()
            .append(&revoke, &[add.unsigned.governance_op_id])
            .unwrap();
        let current = self
            .app
            .current_manifest_authority(self.account_id)
            .unwrap();
        assert!(
            !current
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| entry.device_id == self.device.device_id()),
            "the current manifest no longer lists this device"
        );
    }
}

fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

#[tokio::test]
async fn a_revoked_local_device_refuses_to_author_and_writes_nothing() {
    let local = Account::create("as7-rv10-local").await;
    let peer = Account::create("as7-rv10-peer").await;
    // A Space the directory does not list yet: reconciling records its JOINED.
    let room_id = local
        .app
        .scoped_rooms()
        .create_space(&local.device, "Unlisted", now_ms())
        .unwrap()
        .room_id;
    let listed = || {
        super::space_directory::directory_lists(
            &local.app.scoped_rooms().space_directory().unwrap(),
            room_id,
        )
    };
    assert!(!listed(), "the directory does not list the Space yet");

    local.revoke_this_device();
    let head = local
        .app
        .store()
        .local_sources()
        .head(local.selector())
        .unwrap();

    let profile = local.app.profile_authoring().set(
        &local.device,
        ProfileUpdate {
            display_name: ProfileDisplayName::new("Revoked".to_owned()).unwrap(),
            about: None,
            status: None,
            avatar: ProfileAvatarUpdate::Keep,
            banner: ProfileBannerUpdate::Keep,
        },
        now_ms(),
    );
    assert!(
        matches!(profile, Err(ProfileAuthoringError::LocalDeviceInactive)),
        "profile: {profile:?}"
    );

    let proof = local.app.current_manifest_proof(local.account_id).unwrap();
    let request = local.app.friend_authoring().request(
        Arc::clone(&local.device),
        proof,
        &local.card,
        &peer.card,
        FriendDisplayName::new("Revoked".to_owned()).unwrap(),
        None,
        now_ms(),
        &mut OsEntropy,
    );
    assert!(
        matches!(request, Err(AcceptFriendRequestError::LocalDeviceInactive)),
        "relationship: {:?}",
        request.err()
    );

    let reconciled = local.app.scoped_rooms().reconcile_space_directory(
        &local.device,
        now_ms(),
        |_| Vec::new(),
        &mut std::collections::BTreeSet::new(),
    );
    assert!(
        matches!(reconciled, Err(SpaceDirectoryError::LocalDeviceInactive)),
        "Space directory: {reconciled:?}"
    );

    assert_eq!(
        local
            .app
            .store()
            .local_sources()
            .head(local.selector())
            .unwrap(),
        head,
        "nothing was written to the account core"
    );
    assert!(!listed(), "the directory still does not list the Space");
}

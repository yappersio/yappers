//! A recovery-word restore derives the account's earlier manifests from its verified
//! governance, so a backup's records signed under an earlier device roster (here the profile)
//! come back with it. No network or OS keychain is used.

use hub_app::{
    HubApp, InitialVaultProtector, ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate,
};
use hub_core::{
    account_state_export::ExportPreferences,
    bounded::{BoundedString, BoundedVec},
    governance::{DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{IrohEndpointId, MailboxRequestId},
    mailbox_recovery::{RecoveryReadSnapshot, RecoveryRoutes},
    manifest_authority::ManifestAuthorityCommitment,
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret, OsEntropy, VaultPassword, VaultRecordKind};
use hub_store::VaultKey;

#[path = "support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const NAME: &str = "Profile that must survive recovery";

fn preferences() -> ExportPreferences {
    ExportPreferences {
        language: BoundedString::new("en".to_owned()).unwrap(),
        theme: BoundedString::new("dark".to_owned()).unwrap(),
        requests_with_code: None,
        requests_from_spaces: None,
        protect_trusted_friends: None,
        nicknames: BoundedVec::new(vec![]).unwrap(),
        spaces: BoundedVec::new(vec![]).unwrap(),
        desktop_documents: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    }
}

fn set_profile(app: &HubApp, password: &VaultPassword) {
    let device = app.unlock_local_device_password(password, 1000).unwrap();
    app.profile_authoring()
        .set(
            device.signing_device(),
            ProfileUpdate {
                display_name: BoundedString::new(NAME.to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: ProfileAvatarUpdate::Remove,
                banner: ProfileBannerUpdate::Remove,
            },
            1000,
        )
        .unwrap();
}

fn restore_profile(profile_before_roster_change: bool) {
    let source_dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let source = HubApp::open(Some(source_dir.path())).unwrap();
    let target = HubApp::open(Some(target_dir.path())).unwrap();
    let password = VaultPassword::new("round-two-review-password");
    source
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = source.store().local_identity().unwrap().unwrap();
    let account = identity.account_id();
    let root = source
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account, VaultRecordKind::Root),
            &password,
            1000,
        )
        .unwrap();
    if profile_before_roster_change {
        set_profile(&source, &password);
    }
    // Add another fully authorized device through public crypto/store admission APIs.
    // This changes the account manifest without rewriting the existing profile record.
    let before = source.current_manifest_authority(account).unwrap();
    let another = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let endpoint = IrohEndpointSecret::generate(&mut OsEntropy).unwrap();
    let next_height = before
        .operations()
        .iter()
        .map(|op| op.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    let added = root
        .root()
        .authorize_device(
            &another,
            endpoint.endpoint_id(),
            before.manifest().id_body.mailbox_inbox_id,
            before.manifest().id_body.governance_heads.clone(),
            next_height,
        )
        .unwrap();
    source
        .store()
        .governance()
        .append(
            &added,
            before.manifest().id_body.governance_heads.as_slice(),
        )
        .unwrap();
    let authority = source.current_manifest_authority(account).unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest(), authority.operations())
        .unwrap();
    source
        .store()
        .manifests()
        .put_trusted(
            &catalog
                .validated_manifest(authority.manifest().manifest_id)
                .unwrap(),
        )
        .unwrap();
    if !profile_before_roster_change {
        set_profile(&source, &password);
    }
    let backup = source
        .export_account_state(Some(&root), preferences(), &mut OsEntropy)
        .unwrap();
    target
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let pending = target.store().pending_restore_material().unwrap().unwrap();
    let source_device = source
        .unlock_local_device_password(&password, 1001)
        .unwrap();
    let card = source_device
        .signing_device()
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            rotation_epoch: 1,
            signer_device_id: identity.device_id(),
            signer_device_generation: identity.device_generation(),
            signer_public_key: source_device.signing_device().signing_key().public_key(),
            iroh_endpoint_id: identity.iroh_endpoint_id(),
            route: None,
            manifest_id: authority.manifest().manifest_id,
            manifest_generation: authority.manifest().id_body.generation,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([182; 32]),
            mailbox_service_direct_addresses: BoundedVec::new(vec![]).unwrap(),
            mailbox_service_relay_urls: BoundedVec::new(vec![]).unwrap(),
            mailbox_inbox_id: authority.manifest().id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([183; 16]),
        })
        .unwrap();
    let snapshot = RecoveryReadSnapshot {
        version: WireVersion::new(),
        request_id: MailboxRequestId::from_bytes([185; 16]),
        account_id: account,
        service_endpoint_id: card.unsigned.mailbox_service_endpoint_id,
        claimant_endpoint_id: pending.status().endpoint_id,
        nonce: pending.nonce(),
        commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(
            authority.manifest(),
            authority.operations(),
        )
        .unwrap(),
        manifest: authority.manifest().clone(),
        card,
        routes: RecoveryRoutes::new(vec![]).unwrap(),
        ext: Default::default(),
    };
    let history = target
        .store()
        .prepare_account_restore_history(&snapshot, authority.operations())
        .unwrap();
    let restored_device = target
        .store()
        .vault()
        .unlock_device_password(
            VaultKey::new(account, VaultRecordKind::Device),
            &password,
            1001,
        )
        .unwrap();
    let device = restored_device.device();
    let authorization = root
        .root()
        .authorize_pending_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: pending.status().endpoint_id,
                mailbox_inbox_id: authority.manifest().id_body.mailbox_inbox_id,
            },
            authority.manifest().id_body.governance_heads.clone(),
            next_height + 1,
        )
        .unwrap();
    let activation = device
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: account,
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: authorization.unsigned.governance_op_id,
                bootstrap_hash: hub_core::governance::derive_device_restore_install_hash(
                    &authorization,
                    &snapshot.commitment,
                )
                .unwrap(),
            },
            GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap(),
            next_height + 2,
        )
        .unwrap();
    target
        .store()
        .finalize_account_restore(
            pending.status().attempt_generation,
            &history,
            &authorization,
            &activation,
            restored_device.opened_binding().unwrap(),
            1002,
        )
        .unwrap();
    assert_eq!(
        target
            .activate_local_account()
            .unwrap()
            .unwrap()
            .account_id(),
        account
    );
    let restored_root = target
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account, VaultRecordKind::Root),
            &password,
            1002,
        )
        .unwrap();
    let adoption = target
        .adopt_account_backup(Some(&restored_root), backup.bytes())
        .unwrap();
    let profile = target
        .store()
        .account_views()
        .load_current_checkpoint(account)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .profile;
    assert_eq!(
        profile
            .as_ref()
            .map(|profile| profile.display_name.as_str()),
        Some(NAME),
        "complete word-restore governance must recover the backed-up profile; merged={}, left={}",
        adoption.account_records_merged,
        adoption.account_records_left,
    );
}

#[test]
fn latest_manifest_profile_restores_positive_control() {
    restore_profile(false);
}

#[test]
fn profile_from_before_a_roster_change_restores_from_backup() {
    restore_profile(true);
}

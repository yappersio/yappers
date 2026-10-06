use hub_core::{
    bounded::BoundedString,
    domain::{ProfileBannerKey, ProfileSmallAvatar},
    limits::PROFILE_SMALL_AVATAR_BYTES,
    profile_avatar::SmallAvatarError,
};
use hub_crypto::VaultPassword;
use hub_store::{DocumentRecoveryCursor, SourceSelector};

use crate::{
    HubApp, InitialVaultProtector, StateInvalidationScope,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits, DocumentRegistry},
};

use super::{
    ProfileAuthoringError, ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate, ProfileWrite,
    build_operation,
};

fn update(display_name: &str, about: Option<&str>, status: Option<&str>) -> ProfileUpdate {
    ProfileUpdate {
        display_name: BoundedString::new(display_name.to_owned()).unwrap(),
        about: about.map(|value| BoundedString::new(value.to_owned()).unwrap()),
        status: status.map(|value| BoundedString::new(value.to_owned()).unwrap()),
        avatar: ProfileAvatarUpdate::Keep,
        banner: ProfileBannerUpdate::Keep,
    }
}

fn with_avatar(avatar: ProfileAvatarUpdate) -> ProfileUpdate {
    ProfileUpdate {
        avatar,
        ..update("Ada", None, None)
    }
}

fn with_banner(banner: ProfileBannerUpdate) -> ProfileUpdate {
    ProfileUpdate {
        banner,
        ..update("Ada", None, None)
    }
}

/// A PNG container of `width` x `height` and exactly `total` bytes, its
/// `IDAT` filler: a small avatar's checks read no pixel and no CRC.
fn png(width: u32, height: u32, total: usize) -> Vec<u8> {
    let mut header = width.to_be_bytes().to_vec();
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut encoded = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [
        (b"IHDR", header),
        (b"IDAT", vec![0x78; total - 57]),
        (b"IEND", Vec::new()),
    ] {
        encoded.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        encoded.extend_from_slice(kind);
        encoded.extend_from_slice(&data);
        encoded.extend_from_slice(&[0; 4]);
    }
    assert_eq!(encoded.len(), total);
    encoded
}

fn avatar(bytes: Vec<u8>) -> ProfileAvatarUpdate {
    ProfileAvatarUpdate::Set(ProfileSmallAvatar::new(bytes).unwrap())
}

#[test]
fn profile_text_write_is_durable_and_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-authoring");
    let app = HubApp::open(Some(directory.path())).unwrap();
    let identity = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let profile = update("Ada", Some("building Hub"), Some("available"));
    let mut invalidations = app.subscribe_state_invalidations();

    let first = app
        .profile_authoring()
        .set(unlocked.signing_device(), profile.clone(), 2)
        .unwrap();
    assert_eq!(first.write, ProfileWrite::Inserted);
    let invalidation = invalidations.try_recv().unwrap();
    assert_eq!(invalidation.account_id, identity.account_id());
    assert_eq!(
        invalidation.scopes.as_ref(),
        &[StateInvalidationScope::AccountProjection]
    );
    assert_eq!(first.profile.display_name.as_str(), "Ada");
    assert_eq!(
        first.profile.about.as_ref().unwrap().as_str(),
        "building Hub"
    );
    assert_eq!(first.profile.status.as_ref().unwrap().as_str(), "available");

    let repeated = app
        .profile_authoring()
        .set(unlocked.signing_device(), profile, 3)
        .unwrap();
    assert_eq!(repeated.write, ProfileWrite::AlreadyApplied);
    assert_eq!(repeated.operation_id, first.operation_id);
    assert!(matches!(
        invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    unlocked.lock();
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let checkpoint = reopened
        .rebuild_account_view(identity.account_id())
        .unwrap();
    let persisted = checkpoint.snapshot.id_body.profile.unwrap();
    assert_eq!(persisted.operation_id, first.operation_id);
    assert_eq!(persisted.display_name.as_str(), "Ada");
}

#[test]
fn profile_update_advances_revision_and_exact_head() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-revision");
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();

    let first = app
        .profile_authoring()
        .set(unlocked.signing_device(), update("Ada", None, None), 2)
        .unwrap();
    let second = app
        .profile_authoring()
        .set(
            unlocked.signing_device(),
            update("Ada Lovelace", Some("notes"), None),
            3,
        )
        .unwrap();
    assert_eq!(second.write, ProfileWrite::Inserted);
    assert_eq!(second.profile.revision, 2);

    let reduction = app
        .rebuild_account_reduction(unlocked.identity().account_id())
        .unwrap();
    assert_eq!(reduction.profile().heads, vec![second.operation_id]);
    let accepted = reduction
        .profile()
        .accepted
        .iter()
        .map(|accepted| accepted.operation_id)
        .collect::<Vec<_>>();
    assert_eq!(accepted.len(), 2);
    assert!(accepted.contains(&first.operation_id));
    assert!(accepted.contains(&second.operation_id));
}

#[test]
fn account_activation_repairs_missing_document_record() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-recovery");
    let app = HubApp::open(Some(directory.path())).unwrap();
    let identity = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    app.profile_authoring()
        .set(unlocked.signing_device(), update("Ada", None, None), 2)
        .unwrap();

    let descriptor = AccountDocumentDescriptor::account_core(identity.account_id()).unwrap();
    let selector = SourceSelector {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    };
    let expected_head = app.store().local_sources().head(selector).unwrap();
    let reduction = app
        .rebuild_account_reduction(identity.account_id())
        .unwrap();
    let update = update("Ada Lovelace", Some("notes"), None);
    let operation = build_operation(
        unlocked.signing_device(),
        reduction.snapshot().id_body.manifest.manifest_id,
        &descriptor,
        expected_head,
        reduction.profile(),
        &update,
        None,
        3,
    )
    .unwrap();
    let local = unlocked
        .signing_device()
        .prove_locally_authored(&operation)
        .unwrap();
    app.store()
        .local_sources()
        .append(&local, expected_head)
        .unwrap();
    app.store()
        .document_recovery()
        .advance(
            DocumentRecoveryCursor {
                selector,
                document_id: descriptor.document_id,
            },
            operation.unsigned.id_body.source_seq,
        )
        .unwrap();

    unlocked.lock();
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(reopened.activate_local_account().unwrap(), Some(identity));
    let reopened_device = reopened.unlock_local_device_password(&password, 5).unwrap();
    let repaired = reopened
        .profile_authoring()
        .set(reopened_device.signing_device(), update, 6)
        .unwrap();
    assert_eq!(repaired.write, ProfileWrite::AlreadyApplied);
    assert_eq!(repaired.operation_id, operation.unsigned.operation_id);

    let actor = DocumentActor::new(identity.device_id(), identity.device_generation()).unwrap();
    let mut persisted = DocumentRegistry::new(reopened.store())
        .load_or_create(descriptor, actor, DocumentLimits::production())
        .unwrap();
    assert!(
        persisted
            .document_mut()
            .extract()
            .unwrap()
            .operations
            .iter()
            .any(|stored| stored.unsigned.operation_id == operation.unsigned.operation_id)
    );
}

/// Test round 1, T9: a photo is set, replaced and removed, each a new
/// profile revision that keeps the text; setting the same photo again, or
/// removing none, writes nothing.
#[test]
fn profile_photo_is_set_replaced_and_removed() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-photo");
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let device = unlocked.signing_device();
    let authoring = app.profile_authoring();
    authoring
        .set(device, update("Ada", Some("notes"), None), 2)
        .unwrap();

    let first = png(128, 128, 400);
    let set = authoring
        .set(device, with_avatar(avatar(first.clone())), 3)
        .unwrap();
    assert_eq!(set.write, ProfileWrite::Inserted);
    assert_eq!(set.profile.revision, 2);
    assert_eq!(set.profile.small_avatar, None);
    assert_eq!(
        app.profile_avatar(unlocked.identity().account_id())
            .unwrap()
            .unwrap()
            .as_slice(),
        first
    );
    // `with_avatar` carries no about: the text is the update's, as always.
    assert_eq!(set.profile.about, None);
    let again = authoring
        .set(device, with_avatar(avatar(first)), 4)
        .unwrap();
    assert_eq!(again.write, ProfileWrite::AlreadyApplied);

    // The largest photo there may be replaces it; a rename keeps it.
    let largest = png(512, 512, PROFILE_SMALL_AVATAR_BYTES);
    let replaced = authoring
        .set(device, with_avatar(avatar(largest.clone())), 5)
        .unwrap();
    assert_eq!(replaced.profile.revision, 3);
    let renamed = authoring
        .set(device, update("Ada Lovelace", None, None), 6)
        .unwrap();
    assert_eq!(renamed.profile.revision, 4);
    assert_eq!(renamed.profile.small_avatar, None);
    assert_eq!(
        app.profile_avatar(unlocked.identity().account_id())
            .unwrap()
            .unwrap()
            .as_slice(),
        largest
    );

    let removed = authoring
        .set(device, with_avatar(ProfileAvatarUpdate::Remove), 7)
        .unwrap();
    assert_eq!(removed.write, ProfileWrite::Inserted);
    assert_eq!(removed.profile.small_avatar, None);
    assert_eq!(
        app.profile_avatar_reference(unlocked.identity().account_id())
            .unwrap(),
        None
    );
    assert_eq!(
        app.profile_avatar(unlocked.identity().account_id())
            .unwrap(),
        None
    );
    let removed_again = authoring
        .set(device, with_avatar(ProfileAvatarUpdate::Remove), 8)
        .unwrap();
    assert_eq!(removed_again.write, ProfileWrite::AlreadyApplied);

    let reduction = app
        .rebuild_account_reduction(unlocked.identity().account_id())
        .unwrap();
    assert_eq!(reduction.profile().accepted.len(), 5);
}

#[test]
fn legacy_photo_migrates_without_changing_signed_bytes_and_survives_hundred_updates() {
    use hub_core::{
        codec::{decode_canonical_body, encode_canonical_body},
        domain::{AccountOperationBody, AccountOperationPayload, ProfileSet},
        governance::{DomainOperationPayload, SignedOpUnsigned, derive_operation_id},
        profile_avatar::ProfileAvatarBlobRef,
    };

    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("legacy-profile-photo");
    let app = HubApp::open(Some(directory.path())).unwrap();
    let identity = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let account = identity.account_id();
    let device = unlocked.signing_device();
    let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
    let actor = DocumentActor::new(identity.device_id(), identity.device_generation()).unwrap();
    let selector = SourceSelector {
        account_id: account,
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    };
    let reduction = app.rebuild_account_reduction(account).unwrap();
    let draft = build_operation(
        device,
        reduction.snapshot().id_body.manifest.manifest_id,
        &descriptor,
        None,
        reduction.profile(),
        &update("Ada", None, None),
        None,
        2,
    )
    .unwrap();
    let bytes = png(512, 512, PROFILE_SMALL_AVATAR_BYTES);
    let mut payload: AccountOperationPayload =
        decode_canonical_body(draft.unsigned.id_body.payload.as_slice()).unwrap();
    let mut legacy_profile: ProfileSet =
        decode_canonical_body(payload.operation_body.as_slice()).unwrap();
    legacy_profile.small_avatar = Some(ProfileSmallAvatar::new(bytes.clone()).unwrap());
    let mut legacy_body = encode_canonical_body(&legacy_profile).unwrap();
    // This is the older signed form, before the frozen optional banner byte shipped.
    assert_eq!(legacy_body.pop(), Some(0));
    payload.operation_body = AccountOperationBody::new(legacy_body.clone()).unwrap();
    let mut id_body = draft.unsigned.id_body;
    id_body.payload =
        DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap();
    let legacy = device
        .sign_operation(SignedOpUnsigned {
            version: id_body.version,
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let local = device.prove_locally_authored(&legacy).unwrap();
    app.local_documents()
        .publish_at_governance_frontier(
            &local,
            None,
            reduction
                .snapshot()
                .id_body
                .manifest
                .id_body
                .governance_heads
                .as_slice(),
            descriptor.clone(),
            actor.clone(),
            DocumentLimits::production(),
        )
        .unwrap();
    app.rebuild_account_view(account).unwrap();
    assert_eq!(
        app.profile_avatar(account).unwrap().unwrap().as_slice(),
        bytes
    );
    assert_eq!(app.profile_avatar_reference(account).unwrap(), None);

    // Even an otherwise identical Keep update must move the carried legacy photo to custody.
    let migrated = app
        .profile_authoring()
        .set(device, update("Ada", None, None), 3)
        .unwrap();
    assert_eq!(migrated.write, ProfileWrite::Inserted);
    assert!(migrated.profile.small_avatar.is_none());
    let reference = ProfileAvatarBlobRef::of(&bytes).unwrap();
    assert_eq!(
        app.profile_avatar_reference(account).unwrap(),
        Some(reference)
    );
    let card = app
        .profile_search()
        .author_local_profile_card(device, 4)
        .unwrap()
        .card;
    assert!(card.unsigned.small_avatar.is_none());
    assert_eq!(card.unsigned.ext.small_avatar_ref, Some(reference));
    hub_crypto::verify_profile_card(&card, &reduction.snapshot().id_body.manifest).unwrap();

    for index in 0..100 {
        app.profile_authoring()
            .set(
                device,
                update(&format!("Ada {index}"), None, None),
                5 + index,
            )
            .unwrap();
    }
    let page = app
        .store()
        .local_sources()
        .load_page(selector, 1, 128)
        .unwrap();
    let kept_legacy = page
        .operations
        .iter()
        .find(|operation| operation.unsigned.operation_id == legacy.unsigned.operation_id)
        .unwrap();
    assert_eq!(kept_legacy, &legacy);
    let saved_payload: AccountOperationPayload =
        decode_canonical_body(kept_legacy.unsigned.id_body.payload.as_slice()).unwrap();
    assert_eq!(saved_payload.operation_body.as_slice(), legacy_body);
    let mut profiles = 0;
    let mut new_profile_bytes = 0;
    for operation in page
        .operations
        .iter()
        .filter(|operation| operation.unsigned.operation_id != legacy.unsigned.operation_id)
    {
        let payload: AccountOperationPayload =
            decode_canonical_body(operation.unsigned.id_body.payload.as_slice()).unwrap();
        let profile: ProfileSet = decode_canonical_body(payload.operation_body.as_slice()).unwrap();
        assert!(profile.small_avatar.is_none());
        assert_eq!(profile.ext.small_avatar_ref, Some(reference));
        assert!(payload.operation_body.as_slice().len() < 256);
        profiles += 1;
        new_profile_bytes += payload.operation_body.as_slice().len();
    }
    assert_eq!(profiles, 101);
    assert!(new_profile_bytes < 26_000);
    assert_eq!(
        app.profile_avatar(account).unwrap().unwrap().as_slice(),
        bytes
    );
    unlocked.lock();
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened.profile_avatar_reference(account).unwrap(),
        Some(reference)
    );
    assert_eq!(
        reopened
            .profile_avatar(account)
            .unwrap()
            .unwrap()
            .as_slice(),
        bytes
    );
    let unlocked = reopened
        .unlock_local_device_password(&password, 110)
        .unwrap();
    reopened
        .profile_authoring()
        .set(
            unlocked.signing_device(),
            with_avatar(ProfileAvatarUpdate::Remove),
            111,
        )
        .unwrap();
    assert_eq!(reopened.profile_avatar_reference(account).unwrap(), None);
    assert_eq!(reopened.profile_avatar(account).unwrap(), None);
    // Remove changes the reference, while historical photo custody remains intact.
    assert_eq!(
        crate::profile_photo::read_photo(&reopened, account, &reference)
            .unwrap()
            .unwrap()
            .as_slice(),
        bytes
    );
}

#[test]
fn photo_custody_failure_prevents_signing_a_profile_reference() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-photo-custody");
    let app = HubApp::open(Some(directory.path())).unwrap();
    let identity = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let selector = SourceSelector {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    };
    let before = app.store().local_sources().head(selector).unwrap();
    // An occupied path makes durable blob creation fail before any signed profile is published.
    std::fs::write(app.data_dir().join("profile-photos"), b"occupied").unwrap();
    let result = app.profile_authoring().set(
        unlocked.signing_device(),
        with_avatar(avatar(png(128, 128, 400))),
        2,
    );
    assert!(matches!(result, Err(ProfileAuthoringError::Photo(_))));
    assert_eq!(app.store().local_sources().head(selector).unwrap(), before);
    assert_eq!(
        app.profile_avatar_reference(identity.account_id()).unwrap(),
        None
    );
}

#[test]
fn advertised_photo_without_local_blob_is_pending_while_projection_stays_usable() {
    use hub_core::profile_avatar::ProfileAvatarBlobRef;

    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-photo-pending");
    let app = HubApp::open(Some(directory.path())).unwrap();
    let identity = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let account = identity.account_id();
    let reduction = app.rebuild_account_reduction(account).unwrap();
    let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
    let actor = DocumentActor::new(identity.device_id(), identity.device_generation()).unwrap();
    let reference = ProfileAvatarBlobRef::of(&png(128, 128, 400)).unwrap();
    // A synced profile's reference can arrive before its separately fetched photo bytes.
    let operation = build_operation(
        unlocked.signing_device(),
        reduction.snapshot().id_body.manifest.manifest_id,
        &descriptor,
        None,
        reduction.profile(),
        &update("Ada", None, None),
        Some(reference),
        2,
    )
    .unwrap();
    let local = unlocked
        .signing_device()
        .prove_locally_authored(&operation)
        .unwrap();
    app.local_documents()
        .publish_at_governance_frontier(
            &local,
            None,
            reduction
                .snapshot()
                .id_body
                .manifest
                .id_body
                .governance_heads
                .as_slice(),
            descriptor,
            actor,
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        app.profile_avatar_reference(account).unwrap(),
        Some(reference)
    );
    assert!(matches!(
        app.profile_avatar(account),
        Err(crate::ProfileAvatarError::PhotoPending)
    ));
    let projected = app.project_account(account, 3).unwrap();
    assert!(projected.profile.unwrap().has_avatar);
    let bytes = ProfileSmallAvatar::new(png(128, 128, 400)).unwrap();
    crate::profile_photo::store_photo(&app, account, &bytes).unwrap();
    assert_eq!(app.profile_avatar(account).unwrap(), Some(bytes));
}

/// C25: the banner rides the signed profile revision. A text update keeps it,
/// the local profile card carries it, a removal returns the profile to the
/// default banner, and a reopened app reads it again.
#[test]
fn profile_banner_is_set_kept_signed_removed_and_read_after_reopening() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-banner");
    let app = HubApp::open(Some(directory.path())).unwrap();
    let account = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity()
        .account_id();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let device = unlocked.signing_device();
    let authoring = app.profile_authoring();
    let key = ProfileBannerKey::new("region-anatolia".to_owned()).unwrap();
    let set_key = || with_banner(ProfileBannerUpdate::Set(key.clone()));

    let set = authoring.set(device, set_key(), 2).unwrap();
    assert_eq!(set.write, ProfileWrite::Inserted);
    assert_eq!(set.banner.as_ref(), Some(&key));
    let again = authoring.set(device, set_key(), 3).unwrap();
    assert_eq!(again.write, ProfileWrite::AlreadyApplied);

    let renamed = authoring
        .set(device, update("Ada Lovelace", None, None), 4)
        .unwrap();
    assert_eq!(renamed.write, ProfileWrite::Inserted);
    assert_eq!(renamed.banner.as_ref(), Some(&key));
    let card = app
        .profile_search()
        .author_local_profile_card(device, 5)
        .unwrap()
        .card;
    assert_eq!(card.unsigned.profile_revision, renamed.profile.revision);
    assert_eq!(card.unsigned.ext.banner.as_ref(), Some(&key));

    let removed = authoring
        .set(device, with_banner(ProfileBannerUpdate::Remove), 6)
        .unwrap();
    assert_eq!(removed.write, ProfileWrite::Inserted);
    assert_eq!(removed.banner, None);
    let removed_again = authoring
        .set(device, with_banner(ProfileBannerUpdate::Remove), 7)
        .unwrap();
    assert_eq!(removed_again.write, ProfileWrite::AlreadyApplied);

    let restored = authoring.set(device, set_key(), 8).unwrap();
    unlocked.lock();
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let profile = reopened
        .current_account_view(account)
        .unwrap()
        .snapshot
        .id_body
        .profile
        .unwrap();
    assert_eq!(profile.operation_id, restored.operation_id);
    assert_eq!(
        reopened
            .profile_banner(account, profile.operation_id)
            .unwrap(),
        Some(Some(key))
    );
}

/// Test round 1, T9: bytes that are no small avatar -- another image type,
/// no image, too many pixels a side, animated -- are refused before
/// anything is written. (An oversized one does not even make a
/// `ProfileSmallAvatar`; the desktop refuses it first.)
#[test]
fn a_photo_that_is_no_small_avatar_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("profile-photo-refused");
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let device = unlocked.signing_device();
    let authoring = app.profile_authoring();
    authoring.set(device, update("Ada", None, None), 2).unwrap();

    let mut animated = png(16, 16, 200);
    animated.splice(33..33, [0, 0, 0, 0, b'a', b'c', b'T', b'L', 0, 0, 0, 0]);
    for (bytes, expected) in [
        (
            b"GIF89a\x10\x00\x10\x00".to_vec(),
            SmallAvatarError::UnsupportedType,
        ),
        (b"not an image".to_vec(), SmallAvatarError::UnsupportedType),
        (png(513, 16, 200), SmallAvatarError::Dimensions),
        (animated, SmallAvatarError::Animated),
    ] {
        match authoring.set(device, with_avatar(avatar(bytes)), 3) {
            Err(ProfileAuthoringError::InvalidAvatar(error)) => assert_eq!(error, expected),
            other => panic!("{other:?}"),
        }
    }
    assert!(ProfileSmallAvatar::new(vec![0; PROFILE_SMALL_AVATAR_BYTES + 1]).is_err());

    let reduction = app
        .rebuild_account_reduction(unlocked.identity().account_id())
        .unwrap();
    assert_eq!(reduction.profile().accepted.len(), 1);
    assert_eq!(
        reduction.profile().profile.as_ref().unwrap().small_avatar,
        None
    );
}

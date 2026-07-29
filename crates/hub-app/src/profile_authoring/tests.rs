use hub_core::bounded::BoundedString;
use hub_crypto::VaultPassword;
use hub_store::{DocumentRecoveryCursor, SourceSelector};

use crate::{
    HubApp, InitialVaultProtector, StateInvalidationScope,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits, DocumentRegistry},
};

use super::{ProfileTextUpdate, ProfileWrite, build_operation};

fn update(display_name: &str, about: Option<&str>, status: Option<&str>) -> ProfileTextUpdate {
    ProfileTextUpdate {
        display_name: BoundedString::new(display_name.to_owned()).unwrap(),
        about: about.map(|value| BoundedString::new(value.to_owned()).unwrap()),
        status: status.map(|value| BoundedString::new(value.to_owned()).unwrap()),
    }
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
        .set_text(unlocked.signing_device(), profile.clone(), 2)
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
        .set_text(unlocked.signing_device(), profile, 3)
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
        .set_text(unlocked.signing_device(), update("Ada", None, None), 2)
        .unwrap();
    let second = app
        .profile_authoring()
        .set_text(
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
        .set_text(unlocked.signing_device(), update("Ada", None, None), 2)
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
        .set_text(reopened_device.signing_device(), update, 6)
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

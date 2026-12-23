use hub_app::{
    ContentResourceCondition, ContentResourceDecision, ContentResourceSignals, HubApp,
    evaluate_content_resource_policy, replace_content_resource_policy,
};
use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentResourceConditionPolicy,
    ContentResourcePolicy, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
};

const CONTENT_ID: ContentId = ContentId::from_bytes([0xb1; 32]);
const HASH: CiphertextBlobHash = CiphertextBlobHash::from_bytes([0xb2; 32]);
const OWN_CONTENT_ID: ContentId = ContentId::from_bytes([0xb4; 32]);
const OWN_HASH: CiphertextBlobHash = CiphertextBlobHash::from_bytes([0xb5; 32]);
const COPY_KEY: PhysicalBlobKey = PhysicalBlobKey::from_bytes([0xb6; 32]);
const COPY_CONTENT_ID: ContentId = ContentId::from_bytes([0xb7; 32]);

fn pin(app: &HubApp, content_id: ContentId, hash: CiphertextBlobHash, reason: ContentPinReason) {
    app.store()
        .content_pins()
        .add_reference(
            content_id,
            hash,
            4_096,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([content_id.as_bytes()[0]; 16]),
                reason,
                created_at_ms: 1,
                expires_at_ms: None,
                retain_until_ms: 1,
            },
            1,
        )
        .unwrap();
}

/// Test round 1, T38 (decision, 2026-09-29: "on, with sensible limits"). Every DM file, kept for
/// reseeding included, is the user's own; only a copy of another account's Space attachment
/// counts as a copy.
#[test]
fn resharing_is_on_by_default_and_usage_splits_copies_from_own_uploads() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let default =
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0).unwrap();
    assert_eq!(default.decision, ContentResourceDecision::Allowed);
    assert_eq!(default.policy.revision, 0);

    pin(&app, CONTENT_ID, HASH, ContentPinReason::Reseed);
    pin(
        &app,
        OWN_CONTENT_ID,
        OWN_HASH,
        ContentPinReason::OutgoingTransfer,
    );
    app.store()
        .physical_blobs()
        .add_owner(
            COPY_KEY,
            4_096,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(COPY_CONTENT_ID),
            },
            1,
        )
        .unwrap();
    let usage = evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 1)
        .unwrap()
        .usage;
    assert_eq!((usage.ciphertext_bytes, usage.content_count), (4_096, 1));
    assert_eq!(
        (usage.own_ciphertext_bytes, usage.own_content_count),
        (8_192, 2)
    );
    assert_eq!(usage.active_serves, 1);

    let mut policy = ContentResourcePolicy {
        enabled: false,
        ..ContentResourcePolicy::default()
    };
    replace_content_resource_policy(&app, 0, policy).unwrap();
    assert_eq!(
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0)
            .unwrap()
            .decision,
        ContentResourceDecision::Disabled
    );

    policy.enabled = true;
    policy.paused = true;
    replace_content_resource_policy(&app, 1, policy).unwrap();
    assert_eq!(
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0)
            .unwrap()
            .decision,
        ContentResourceDecision::Paused
    );

    policy.paused = false;
    policy.max_upload_bytes_per_second = 0;
    replace_content_resource_policy(&app, 2, policy).unwrap();
    assert_eq!(
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0)
            .unwrap()
            .decision,
        ContentResourceDecision::BandwidthLimit,
        "an upload rate of 0 means never"
    );
}

#[test]
fn resource_conditions_and_serve_limit_fail_closed() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let policy = ContentResourcePolicy {
        network_condition: ContentResourceConditionPolicy::RequireAllowed,
        battery_condition: ContentResourceConditionPolicy::RequireAllowed,
        ..ContentResourcePolicy::default()
    };
    replace_content_resource_policy(&app, 0, policy).unwrap();

    assert_eq!(
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0)
            .unwrap()
            .decision,
        ContentResourceDecision::NetworkConstrained
    );
    assert_eq!(
        evaluate_content_resource_policy(
            &app,
            ContentResourceSignals {
                network: ContentResourceCondition::Allowed,
                battery: ContentResourceCondition::Constrained,
            },
            0,
        )
        .unwrap()
        .decision,
        ContentResourceDecision::BatteryConstrained
    );
    assert_eq!(
        evaluate_content_resource_policy(
            &app,
            ContentResourceSignals {
                network: ContentResourceCondition::Allowed,
                battery: ContentResourceCondition::Allowed,
            },
            2,
        )
        .unwrap()
        .decision,
        ContentResourceDecision::ServeConcurrencyLimit
    );
}

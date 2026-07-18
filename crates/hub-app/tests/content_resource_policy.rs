use hub_app::{
    ContentResourceCondition, ContentResourceDecision, ContentResourceSignals, HubApp,
    evaluate_content_resource_policy, replace_content_resource_policy,
};
use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentResourceConditionPolicy,
    ContentResourcePolicy,
};

const CONTENT_ID: ContentId = ContentId::from_bytes([0xb1; 32]);
const HASH: CiphertextBlobHash = CiphertextBlobHash::from_bytes([0xb2; 32]);

#[test]
fn resource_policy_is_conservative_and_bounds_usage() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let default =
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0, 0, 0).unwrap();
    assert_eq!(default.decision, ContentResourceDecision::Disabled);

    let mut policy = ContentResourcePolicy {
        enabled: true,
        network_condition: ContentResourceConditionPolicy::AllowUnknown,
        battery_condition: ContentResourceConditionPolicy::AllowUnknown,
        ..ContentResourcePolicy::default()
    };
    let stored = replace_content_resource_policy(&app, 0, policy).unwrap();
    assert_eq!(stored.revision, 1);
    assert_eq!(
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0, 0, 0,)
            .unwrap()
            .decision,
        ContentResourceDecision::Allowed
    );

    app.store()
        .content_pins()
        .add_reference(
            CONTENT_ID,
            HASH,
            4_096,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([0xb3; 16]),
                reason: ContentPinReason::Reseed,
                created_at_ms: 1,
                expires_at_ms: None,
                retain_until_ms: 1,
            },
            1,
        )
        .unwrap();
    policy.max_disk_bytes = 4_095;
    replace_content_resource_policy(&app, 1, policy).unwrap();
    let disk =
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0, 0, 0).unwrap();
    assert_eq!(disk.usage.ciphertext_bytes, 4_096);
    assert_eq!(disk.decision, ContentResourceDecision::DiskLimit);

    policy.paused = true;
    replace_content_resource_policy(&app, 2, policy).unwrap();
    assert_eq!(
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0, 0, 0,)
            .unwrap()
            .decision,
        ContentResourceDecision::Paused
    );
}

#[test]
fn resource_conditions_and_serve_limit_fail_closed() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let policy = ContentResourcePolicy {
        enabled: true,
        max_serve_concurrency: 2,
        ..ContentResourcePolicy::default()
    };
    replace_content_resource_policy(&app, 0, policy).unwrap();

    assert_eq!(
        evaluate_content_resource_policy(&app, ContentResourceSignals::unknown(), 0, 0, 0,)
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
            0,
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
            0,
            0,
        )
        .unwrap()
        .decision,
        ContentResourceDecision::ServeConcurrencyLimit
    );
}

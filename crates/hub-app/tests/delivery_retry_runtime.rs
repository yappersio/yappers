use std::{sync::Arc, time::Duration};

use hub_app::{
    DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryTrigger, HubApp, RetryPolicy,
};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};

#[tokio::test]
async fn retry_runtime_ticks_and_shuts_down_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[211; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let runtime = DeliveryRetryRuntime::spawn(
        app,
        endpoint.clone(),
        DeliveryRetryRuntimeConfig::new(
            Duration::from_millis(10),
            10,
            RetryPolicy::new(1, 10).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let mut snapshots = runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(2), snapshots.changed())
        .await
        .unwrap()
        .unwrap();
    let snapshot = snapshots.borrow().unwrap();
    assert_eq!(snapshot.trigger, DeliveryRetryTrigger::Interval);
    assert_eq!(snapshot.report.routes_considered, 0);

    runtime.shutdown().await.unwrap();
    endpoint.close().await;
}

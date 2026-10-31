//! Real authenticated P4 refusals stop repeated puts and retain typed route-local evidence.
use super::{
    scripted::{Fault, Host},
    *,
};
use hub_core::mailbox::error::ErrorCode;

#[tokio::test]
async fn permanent_store_refusals_park_one_source_without_rewriting_its_candidate() {
    for (code, reason) in [
        (ErrorCode::AUTH_FAILED, PublicationStop::Authentication),
        (ErrorCode::MALFORMED, PublicationStop::Malformed),
        (ErrorCode::INTEGRITY_FAILURE, PublicationStop::Integrity),
    ] {
        let host = Host::new().await;
        let (_directory, app, node) = host.account().await;
        let (_paired, sibling, _) =
            crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD))
                .await;
        drop(sibling);
        {
            let mut script = host.script.lock().unwrap();
            script.puts.clear();
            script.fault = Fault::RefusePut(code);
        }
        for _ in 0..4 {
            let report = turn(&app, &node).await;
            assert_eq!(report.published, 0);
            assert_eq!(report.stopped, vec![(host.service.store_id(), reason)]);
            assert_eq!(host.script.lock().unwrap().puts.len(), 1);
        }
        let resources = app
            .mailbox_resources
            .get(node.identity().account_id())
            .unwrap();
        let (scope, _) = resources.publication_stops.lock().unwrap()[&host.service.store_id()];
        let mut changed = scope;
        changed[0] ^= 1;
        assert!(
            super::super::park::blocked(&resources, host.service.store_id(), changed)
                .unwrap()
                .is_none()
        );
        app.mailbox_resources.close_from(node.endpoint().id());
        node.shutdown().await;
        host.shutdown().await;
    }
}

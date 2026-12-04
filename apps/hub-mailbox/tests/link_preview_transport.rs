//! The link preview service over its real transport: a mailbox host serves
//! `/hub/link-preview/1` beside the mailbox, an account finds it through its configured catalog,
//! and the host refuses a url that leads to a private or local address before it dials anything.
#[path = "../../../crates/hub-app/src/service_test_support.rs"]
#[allow(dead_code, reason = "the shared fixture; this test uses part of it")]
mod service;
use hub_core::{
    bounded::BoundedString,
    codec::OpaqueExtensions,
    link_preview::{LinkPreviewOutcome, LinkPreviewRequest},
    wire::WireVersion,
};
use hub_net::{IrohEndpointAddr, protocols::link_preview::fetch_link_preview};
use service::CurrentService;

fn request(url: &str) -> LinkPreviewRequest {
    LinkPreviewRequest {
        version: WireVersion::new(),
        request_id: [5; 16],
        url: BoundedString::new(url.to_owned()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

#[tokio::test]
async fn the_mailbox_serves_previews_and_refuses_private_addresses_over_iroh() {
    let service = CurrentService::new(None).await;
    let (_directory, app, node, _root) = service::fresh_account().await;
    service.configure(&app);
    service.lookup(node.endpoint());
    let hosts = app.link_preview_hosts();
    assert_eq!(hosts.len(), 1, "the configured mailbox is the preview host");
    for url in [
        "https://127.0.0.1/admin",
        "http://10.0.0.1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://[::1]:8080/",
        "http://localhost/",
    ] {
        let answer = fetch_link_preview(
            node.endpoint(),
            IrohEndpointAddr::new(hosts[0].endpoint),
            request(url),
        )
        .await
        .unwrap();
        assert_eq!(answer.request_id, [5; 16]);
        assert_eq!(answer.outcome, LinkPreviewOutcome::REFUSED, "{url}");
        assert!(answer.title.is_none() && answer.image.is_none());
    }
    // The sender's half gives up on a refusal: no preview, and it never fetches the page itself.
    assert!(
        hub_app::fetch_outgoing_link_preview(node.endpoint(), &hosts, "http://192.168.1.1/")
            .await
            .is_none()
    );
}

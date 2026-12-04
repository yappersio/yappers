//! The service against loopback servers (`crate::test_server`): previews, refusals, empty
//! pages and both busy answers.

use super::*;
use crate::test_server;

const NODE: [u8; 32] = [1; 32];
const OTHER_NODE: [u8; 32] = [2; 32];

fn limits() -> PreviewLimits {
    PreviewLimits {
        burst: 20,
        refill_every: Duration::from_secs(60),
        global_burst: 1_000,
        global_refill_every: Duration::from_millis(1),
        max_nodes: 4,
        concurrency: 4,
        thumbnail_concurrency: 1,
        deadline: Duration::from_secs(5),
    }
}

fn service(limits: PreviewLimits) -> PreviewService {
    PreviewService::new(PreviewConfig {
        fetch: test_server::fetch_config(),
        limits,
    })
    .unwrap()
}

fn request(url: &str) -> LinkPreviewRequest {
    LinkPreviewRequest {
        version: WireVersion::new(),
        request_id: [7; 16],
        url: BoundedString::new(url.to_owned()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

#[tokio::test]
async fn a_page_with_an_image_is_previewed_with_a_jpeg_thumbnail() {
    let server = test_server::start().await;
    let service = service(limits());
    let response = service
        .preview(NODE, &request(&server.url("/page-with-image")))
        .await;
    assert_eq!(response.request_id, [7; 16]);
    assert_eq!(response.outcome, LinkPreviewOutcome::PREVIEW);
    assert_eq!(
        response.title.as_ref().map(BoundedString::as_str),
        Some("Hello & welcome")
    );
    assert_eq!(
        response.description.as_ref().map(BoundedString::as_str),
        Some("A page")
    );
    assert_eq!(
        response.site_name.as_ref().map(BoundedString::as_str),
        Some("127.0.0.1")
    );
    let image = response.image.unwrap();
    assert!(image.as_slice().starts_with(&[0xFF, 0xD8, 0xFF]));
    assert_eq!(
        service.counters(),
        PreviewCounters {
            requests: 1,
            previews: 1,
            ..PreviewCounters::default()
        }
    );
}

#[tokio::test]
async fn an_image_url_is_its_own_thumbnail_and_a_broken_image_keeps_the_text() {
    let server = test_server::start().await;
    let service = service(limits());
    let response = service
        .preview(NODE, &request(&server.url("/image.png")))
        .await;
    assert_eq!(response.outcome, LinkPreviewOutcome::PREVIEW);
    assert_eq!(response.title, None);
    assert_eq!(
        response.site_name.as_ref().map(BoundedString::as_str),
        Some("127.0.0.1")
    );
    assert!(response.image.is_some());

    let response = service
        .preview(NODE, &request(&server.url("/page-with-broken-image")))
        .await;
    assert_eq!(response.outcome, LinkPreviewOutcome::PREVIEW);
    assert_eq!(
        response.title.as_ref().map(BoundedString::as_str),
        Some("Text only")
    );
    assert_eq!(response.image, None);
}

#[tokio::test]
async fn private_and_non_web_urls_are_refused_and_empty_pages_unavailable() {
    let server = test_server::start().await;
    let service = service(limits());
    for url in [
        "http://10.0.0.1/".to_owned(),
        "http://127.0.0.2/".to_owned(),
        server.url("/to-private"),
        server.url("/redirect/4"),
    ] {
        let response = service.preview(NODE, &request(&url)).await;
        assert_eq!(response.outcome, LinkPreviewOutcome::REFUSED, "{url}");
        assert_eq!(response.title, None);
        assert_eq!(response.image, None);
    }
    for path in ["/empty", "/text", "/missing"] {
        let response = service.preview(NODE, &request(&server.url(path))).await;
        assert_eq!(response.outcome, LinkPreviewOutcome::UNAVAILABLE, "{path}");
    }
    assert_eq!(
        service.counters(),
        PreviewCounters {
            requests: 7,
            refused: 4,
            unavailable: 3,
            ..PreviewCounters::default()
        }
    );
    assert_eq!(server.hits.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_requester_past_its_budget_is_busy_and_others_are_not() {
    let server = test_server::start().await;
    let service = service(PreviewLimits {
        burst: 2,
        ..limits()
    });
    let url = server.url("/empty");
    for _ in 0..2 {
        let response = service.preview(NODE, &request(&url)).await;
        assert_eq!(response.outcome, LinkPreviewOutcome::UNAVAILABLE);
    }
    let response = service.preview(NODE, &request(&url)).await;
    assert_eq!(response.outcome, LinkPreviewOutcome::BUSY);
    assert_eq!(response.request_id, [7; 16]);
    let response = service.preview(OTHER_NODE, &request(&url)).await;
    assert_eq!(response.outcome, LinkPreviewOutcome::UNAVAILABLE);
    assert_eq!(service.counters().busy, 1);
}

/// The bucket all requesters share holds however many endpoint ids ask: a crowd of fresh ids
/// gets no more than one requester's share of the service.
#[tokio::test]
async fn the_shared_bucket_holds_against_many_requesters() {
    let server = test_server::start().await;
    let service = service(PreviewLimits {
        global_burst: 3,
        global_refill_every: Duration::from_secs(60),
        max_nodes: 16,
        ..limits()
    });
    let url = server.url("/empty");
    for node in 0..3_u8 {
        let response = service.preview([node; 32], &request(&url)).await;
        assert_eq!(response.outcome, LinkPreviewOutcome::UNAVAILABLE, "{node}");
    }
    for node in 3..6_u8 {
        let response = service.preview([node; 32], &request(&url)).await;
        assert_eq!(response.outcome, LinkPreviewOutcome::BUSY, "{node}");
    }
    assert_eq!(service.counters().busy, 3);
    // It refills at its own pace.
    let later = Instant::now() + Duration::from_secs(61);
    assert!(service.take_global_token(later));
    assert!(!service.take_global_token(later));
}

#[test]
fn a_busy_answer_for_an_unserved_requester_is_counted_and_fetches_nothing() {
    let service = service(limits());
    let response = service.answer_busy(&request("http://127.0.0.1:9/"));
    assert_eq!(response.outcome, LinkPreviewOutcome::BUSY);
    assert_eq!(response.request_id, [7; 16]);
    assert_eq!(
        service.counters(),
        PreviewCounters {
            requests: 1,
            busy: 1,
            ..PreviewCounters::default()
        }
    );
}

#[test]
fn the_buckets_stay_bounded_and_forget_full_ones_first() {
    let service = service(PreviewLimits {
        burst: 2,
        max_nodes: 2,
        ..limits()
    });
    let now = Instant::now();
    // Two requesters spend everything: a third finds no room.
    for node in [[1; 32], [2; 32]] {
        assert!(service.take_token(node, now));
        assert!(service.take_token(node, now));
        assert!(!service.take_token(node, now));
    }
    assert!(!service.take_token([3; 32], now));
    // Once they have refilled, they are forgotten for the newcomer.
    let later = now + Duration::from_secs(120);
    assert!(service.take_token([3; 32], later));
    assert_eq!(service.buckets.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn previews_past_the_concurrency_cap_are_busy_at_once() {
    let (stalled, mut announced) = test_server::start_stalled().await;
    let service = Arc::new(service(PreviewLimits {
        concurrency: 1,
        deadline: Duration::from_secs(2),
        ..limits()
    }));
    let url = format!("http://{stalled}/slow");
    let running = tokio::spawn({
        let service = Arc::clone(&service);
        let url = url.clone();
        async move { service.preview(NODE, &request(&url)).await }
    });
    announced.recv().await.unwrap();
    let started = Instant::now();
    let response = service.preview(OTHER_NODE, &request(&url)).await;
    assert_eq!(response.outcome, LinkPreviewOutcome::BUSY);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(
        running.await.unwrap().outcome,
        LinkPreviewOutcome::UNAVAILABLE
    );
    assert_eq!(
        service.counters(),
        PreviewCounters {
            requests: 2,
            unavailable: 1,
            busy: 1,
            ..PreviewCounters::default()
        }
    );
}

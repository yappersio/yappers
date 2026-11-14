use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct SilentHint {
    calls: AtomicUsize,
}
impl ScopedDialer for SilentHint {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        _alpn: &'a [u8],
    ) -> hub_net::ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            if remote.ip_addrs().next().is_some() {
                std::future::pending().await
            } else {
                Err(ScopedLinkError::Unreachable)
            }
        })
    }
}

#[tokio::test(start_paused = true)]
async fn a_silent_hint_leaves_half_the_establishment_window_for_discovery() {
    let dialer = Arc::new(SilentHint {
        calls: AtomicUsize::new(0),
    });
    let erased = Arc::clone(&dialer) as Arc<dyn ScopedDialer>;
    let endpoint = iroh::SecretKey::from_bytes(&[199; 32]).public();
    let remote = IrohEndpointAddr::new(endpoint).with_ip_addr("127.0.0.1:4433".parse().unwrap());
    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(
        SCOPED_SESSION_ESTABLISH_DEADLINE * 3 / 4,
        dial_hint_then_id(&erased, remote),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(ScopedLinkError::Unreachable)));
    assert_eq!(dialer.calls.load(Ordering::Relaxed), 2);
    assert_eq!(started.elapsed(), SCOPED_SESSION_ESTABLISH_DEADLINE / 2);
}

#[test]
fn online_members_rank_before_seen_ones_and_those_before_strangers() {
    let online = (true, None);
    let recently = (false, Some(2_000));
    let long_ago = (false, Some(1_000));

    assert!(dial_rank(Some(&online)) < dial_rank(Some(&recently)));
    assert!(dial_rank(Some(&recently)) < dial_rank(Some(&long_ago)));
    assert!(dial_rank(Some(&long_ago)) < dial_rank(None));
}

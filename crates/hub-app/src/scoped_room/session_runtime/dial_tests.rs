use super::*;
use std::{
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl Write for CaptureWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = CaptureWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CaptureWriter(Arc::clone(&self.0))
    }
}

/// A sibling's failed dial is one INFO line per backoff window and DEBUG
/// per retry; a member's failures keep their own lines.
#[test]
fn sibling_dial_failures_log_once_per_window_and_members_log_none() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_max_level(tracing::Level::DEBUG)
        .without_time()
        .finish();
    let account = AccountId::from_bytes([0x41; 32]);
    let sibling = (
        RoomId::from_bytes([0x42; 32]),
        SessionPeer::Sibling(DeviceId::from_bytes([0x43; 32])),
    );
    let member = (
        RoomId::from_bytes([0x44; 32]),
        SessionPeer::Member(AccountId::from_bytes([0x45; 32])),
    );
    tracing::subscriber::with_default(subscriber, || {
        log_sibling_dial_failure(account, sibling, 0, None);
        log_sibling_dial_failure(account, sibling, 1, None);
        log_sibling_dial_failure(account, sibling, 2, Some(Duration::from_secs(4)));
        log_sibling_reconnected(account, sibling, 3);
        log_sibling_window_reset(sibling, 8);
        log_sibling_dial_failure(account, member, 0, None);
        log_sibling_reconnected(account, member, 3);
        log_sibling_window_reset(member, 8);
    });
    let text = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("a sibling is unreachable"))
            .count(),
        1,
        "{text}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("a sibling retry failed"))
            .count(),
        2,
        "{text}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("a sibling is reachable again"))
            .count(),
        1,
        "{text}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("a sibling backoff window was reset"))
            .count(),
        1,
        "{text}"
    );
    assert_eq!(lines.len(), 5, "a member logs none of these lines: {text}");
    assert!(
        lines
            .iter()
            .filter(|line| line.contains("a sibling retry failed"))
            .all(|line| line.contains("DEBUG")),
        "{text}"
    );
    assert!(
        lines
            .iter()
            .filter(|line| {
                line.contains("a sibling is unreachable")
                    || line.contains("a sibling is reachable again")
                    || line.contains("a sibling backoff window was reset")
            })
            .all(|line| line.contains("INFO")),
        "{text}"
    );
}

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

/// Which of `siblings` each of `dials` passes dials for one Space, every dial failing
/// `dial_time` after it started: what a device does while none of them answers.
fn failing_sibling_dials(siblings: &[DeviceId], dials: usize, dial_time: Duration) -> Vec<usize> {
    let room_id = RoomId::from_bytes([0x46; 32]);
    let mut retries = BTreeMap::new();
    let mut now = Instant::now();
    let mut dialed = Vec::new();
    while dialed.len() < dials {
        let choice = {
            let idle = |key: &SessionKey| {
                retries
                    .get(key)
                    .is_none_or(|retry: &RetryState| retry.ready(now))
            };
            sibling_dial(
                room_id,
                siblings,
                &BTreeSet::new(),
                &BTreeSet::new(),
                &BTreeSet::new(),
                &retries,
                &idle,
            )
        };
        let Some(key) = choice else {
            now += Duration::from_secs(1);
            continue;
        };
        dialed.push(
            siblings
                .iter()
                .position(|sibling| key.1 == SessionPeer::Sibling(*sibling))
                .unwrap(),
        );
        now += dial_time;
        schedule_retry(&mut retries, key, now, None);
        // The wait is random; its longest is still shorter than another sibling's dial.
        now += REDIAL_BACKOFF_BASE;
    }
    dialed
}

/// 0.0.3: a newly paired device showed "Syncing Space" for minutes, because the account's
/// offline devices were dialed again and again before the online one's first turn.
#[test]
fn an_offline_sibling_is_not_redialed_before_every_other_had_its_turn() {
    let siblings = [0x47, 0x48, 0x49, 0x4a].map(|byte| DeviceId::from_bytes([byte; 32]));
    let dialed = failing_sibling_dials(&siblings, 12, SCOPED_SESSION_ESTABLISH_DEADLINE);
    for (round, turn) in dialed.chunks(siblings.len()).enumerate() {
        let mut turn = turn.to_vec();
        turn.sort_unstable();
        assert_eq!(turn, [0, 1, 2, 3], "round {round} of {dialed:?}");
    }
    assert_eq!(dialed[..4], [0, 1, 2, 3], "the ring order breaks a tie");
}

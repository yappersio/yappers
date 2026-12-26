//! Bounded forwarding control admission after authenticated voice-link decoding.

use super::space_link::ForwardInbound;
use hub_audio::VoiceLinkId;
use hub_core::voice_link::ForwardControl;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::{
    sync::Notify,
    task::JoinHandle,
    time::{Duration, Instant},
};

const CONTROL_KINDS: usize = 4;
const MAX_PENDING_FORWARD: usize = CONTROL_KINDS
    * (super::voice_engine::MAX_VOICE_PEER_LINKS + super::voice_engine::MAX_VOICE_GATEWAY_LINKS);
const FORWARD_BURST: u32 = 8;
const FORWARD_WINDOW: Duration = Duration::from_secs(1);
/// How many windows of a quiet link keep their budget. A path that stalls holds the peer's
/// controls back and then delivers them all at once, so what one window was not used for counts
/// for the next ones, for as long as a connection outlives a silent path (30 s).
const FORWARD_SAVED_WINDOWS: u32 = 30;

/// Controls (watch, stop, capacity, placement, video and media keys, reports,
/// soundboard plays) one link may send per window. A 1:1 call where both
/// sides publish and watch camera and screen sends in its first second Info x2
/// (link up) + Subscribe x2 + (Info + Serving + Parent) x2 + VideoKey +
/// Report x2 + Capacity x2 + Progress x2 = 17, and a media key grant or two,
/// so a burst of 16 would end the link; 64 leaves room for retries and
/// adaptation.
pub(crate) const STREAM_CONTROL_BURST: u32 = 64;
/// Receiver reports one link may send per window; a peer sends one every 500 ms.
pub(crate) const RECEIVER_REPORT_BURST: u32 = 8;

/// A per-link budget of `burst` controls per second, saved up while the link is quiet; a link
/// over it is closed.
pub(crate) struct ForwardAdmission {
    starts: Instant,
    left: u32,
    burst: u32,
}
impl ForwardAdmission {
    pub(crate) fn new(starts: Instant) -> Self {
        Self::with_burst(starts, FORWARD_BURST)
    }
    pub(crate) const fn with_burst(starts: Instant, burst: u32) -> Self {
        Self {
            starts,
            left: burst,
            burst,
        }
    }
    pub(crate) fn admit(&mut self, now: Instant) -> bool {
        let passed = now.duration_since(self.starts).as_secs() / FORWARD_WINDOW.as_secs();
        if passed > 0 {
            self.starts += Duration::from_secs(passed * FORWARD_WINDOW.as_secs());
            let windows = u32::try_from(passed)
                .unwrap_or(u32::MAX)
                .min(FORWARD_SAVED_WINDOWS);
            self.left = (self.left + windows * self.burst).min(FORWARD_SAVED_WINDOWS * self.burst);
        }
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        true
    }
}

type Key = (VoiceLinkId, u8);
#[derive(Default)]
struct InboxState {
    controls: BTreeMap<Key, ForwardInbound>,
    ready: VecDeque<Key>,
    closed: bool,
}
struct Inbox {
    state: Mutex<InboxState>,
    wake: Notify,
}
#[derive(Clone)]
pub(crate) struct ForwardControlInbox(Arc<Inbox>);
pub(crate) struct ForwardControlReceiver(Arc<Inbox>);
pub(crate) fn forward_control_inbox() -> (ForwardControlInbox, ForwardControlReceiver) {
    let shared = Arc::new(Inbox {
        state: Mutex::new(InboxState::default()),
        wake: Notify::new(),
    });
    (
        ForwardControlInbox(Arc::clone(&shared)),
        ForwardControlReceiver(shared),
    )
}
fn kind(control: &ForwardControl) -> u8 {
    match control {
        ForwardControl::Attach { .. } => 0,
        ForwardControl::Attached { .. } => 1,
        ForwardControl::Refused { .. } => 2,
        ForwardControl::Detach { .. } => 3,
    }
}
impl ForwardControlInbox {
    pub(crate) fn deliver(&self, inbound: ForwardInbound) -> bool {
        let key = (inbound.link, kind(&inbound.control));
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed {
            return false;
        }
        if matches!(inbound.control, ForwardControl::Detach { .. }) {
            let generation = inbound.control.generation();
            state.controls.retain(|other, value| {
                other == &key
                    || value.link != inbound.link
                    || value.control.generation() != generation
            });
            let kept: std::collections::BTreeSet<_> = state.controls.keys().copied().collect();
            state.ready.retain(|other| kept.contains(other));
        }
        if !state.controls.contains_key(&key) {
            if state.controls.len() >= MAX_PENDING_FORWARD {
                return false;
            }
            state.ready.push_back(key);
        }
        // Generations are random tokens, not ordered counters. Last stream arrival wins.
        state.controls.insert(key, inbound);
        drop(state);
        self.0.wake.notify_one();
        true
    }
    #[cfg(test)]
    fn pending(&self) -> usize {
        self.0.state.lock().unwrap().controls.len()
    }
}
impl ForwardControlReceiver {
    pub(crate) async fn recv(&mut self) -> Option<ForwardInbound> {
        loop {
            let wake = self.0.wake.notified();
            {
                let mut state = self
                    .0
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                while let Some(key) = state.ready.pop_front() {
                    if let Some(control) = state.controls.remove(&key) {
                        return Some(control);
                    }
                }
                if state.closed {
                    return None;
                }
            }
            wake.await;
        }
    }
}
impl Drop for ForwardControlReceiver {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.closed = true;
        state.controls.clear();
        state.ready.clear();
        drop(state);
        self.0.wake.notify_one();
    }
}

pub(crate) struct ForwardReplyWriter {
    inbox: ForwardControlInbox,
    task: JoinHandle<()>,
}
impl ForwardReplyWriter {
    pub(crate) fn spawn<F, Fut>(mut send: F) -> Self
    where
        F: FnMut(ForwardControl) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = bool> + Send + 'static,
    {
        let (inbox, mut receiver) = forward_control_inbox();
        let task = tokio::spawn(async move {
            while let Some(inbound) = receiver.recv().await {
                if !send(inbound.control).await {
                    break;
                }
            }
        });
        Self { inbox, task }
    }
    pub(crate) fn deliver(&self, control: ForwardControl) -> bool {
        self.inbox.deliver(ForwardInbound {
            link: VoiceLinkId::new(0),
            control,
        })
    }
    #[cfg(test)]
    fn pending(&self) -> usize {
        self.inbox.pending()
    }
}
impl Drop for ForwardReplyWriter {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{codec::OpaqueExtensions, voice_link::ForwardControl};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Code review P5 #6: each budget admits its own burst per window, then refuses until the
    /// window moves on.
    #[test]
    fn a_budget_admits_its_burst_per_window() {
        let at = Instant::now();
        let mut reports = ForwardAdmission::with_burst(at, RECEIVER_REPORT_BURST);
        let admitted = (0..100).filter(|_| reports.admit(at)).count();
        assert_eq!(admitted, RECEIVER_REPORT_BURST as usize);
        assert!(reports.admit(at + FORWARD_WINDOW));
        let mut controls = ForwardAdmission::with_burst(at, STREAM_CONTROL_BURST);
        let admitted = (0..100).filter(|_| controls.admit(at)).count();
        assert_eq!(admitted, STREAM_CONTROL_BURST as usize);
    }

    /// A path that stood still for 20 s hands over every report and control sent meanwhile at once:
    /// the link stays, and a flood after them still ends it.
    #[test]
    fn a_stalled_path_may_deliver_what_it_held_back() {
        let at = Instant::now();
        let mut reports = ForwardAdmission::with_burst(at, RECEIVER_REPORT_BURST);
        assert!(reports.admit(at));
        let back = at + Duration::from_secs(20);
        assert!((0..2 * 20).all(|_| reports.admit(back)));
        let flood = (0..100_000).filter(|_| reports.admit(back)).count();
        assert!(flood <= (FORWARD_SAVED_WINDOWS * RECEIVER_REPORT_BURST) as usize);
        // A long quiet link saves no more than that.
        let late = back + Duration::from_secs(3_600);
        let flood = (0..100_000).filter(|_| reports.admit(late)).count();
        assert_eq!(
            flood,
            (FORWARD_SAVED_WINDOWS * RECEIVER_REPORT_BURST) as usize
        );
    }

    /// N04's critical reproduction: one authorized peer floods while its reply
    /// write cannot finish; admission stays bounded and revocation drops the
    /// owned writer immediately instead of awaiting that remote write.
    #[tokio::test]
    async fn flood_and_slow_reply_are_bounded_and_revocation_remains_responsive() {
        let (inbox, mut receiver) = forward_control_inbox();
        let link = hub_audio::VoiceLinkId::new(1);
        let at = tokio::time::Instant::now();
        let mut admission = ForwardAdmission::new(at);
        for generation in 1..=10_000 {
            if admission.admit(at) {
                assert!(inbox.deliver(ForwardInbound {
                    link,
                    control: ForwardControl::Attach {
                        generation,
                        ext: OpaqueExtensions::default()
                    }
                }));
            }
        }
        assert_eq!(inbox.pending(), 1);
        let accepted = receiver.recv().await.unwrap();
        assert_eq!(accepted.control.generation(), FORWARD_BURST as u64);
        let writes = Arc::new(AtomicUsize::new(0));
        let blocked = Arc::new(tokio::sync::Notify::new());
        let writer = ForwardReplyWriter::spawn({
            let writes = Arc::clone(&writes);
            let blocked = Arc::clone(&blocked);
            move |_control| {
                writes.fetch_add(1, Ordering::SeqCst);
                let blocked = Arc::clone(&blocked);
                async move {
                    blocked.notified().await;
                    true
                }
            }
        });
        assert!(writer.deliver(accepted.control));
        tokio::task::yield_now().await;
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        for generation in 1..=10_000 {
            assert!(writer.deliver(ForwardControl::Attached {
                generation,
                ext: OpaqueExtensions::default()
            }));
        }
        assert_eq!(writer.pending(), 1);
        let cancelled = writer.task.abort_handle();
        drop(writer); // same owned-writer drop used when the manager revokes a peer
        tokio::task::yield_now().await;
        assert!(cancelled.is_finished());
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    }
}

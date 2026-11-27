//! One frames channel for every subscription of a page (G-13, ST-03). The
//! page opens the channel once; each subscription's forwarder hands its JSON
//! events to the channel at once and its frames here. The mux sends every
//! frame that became ready within [`BATCH_WINDOW`] of the first waiting one
//! as one raw batch message (`frame.rs`), so the main thread takes one
//! message per batch instead of one per frame.
//!
//! ## Flow control
//!
//! The page acknowledges batches (`screen_share_ack_frames`); the frames of a
//! subscription in batches that are not acknowledged are its frames in
//! flight. A subscription at its limit holds only its own frames back: each
//! forwarder waits on its own count, never on the mux or another
//! subscription.
//!
//! ## Cost
//!
//! A frame's payload is copied once by hub-app out of the signed frame and
//! once into the batch message; the header is written straight into that
//! message. Nothing is JSON, and no lock is taken per frame beyond the batch
//! record's own.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::sync::LockExt;
use serde::Serialize;
#[cfg(feature = "gui")]
use tauri::ipc::InvokeResponseBody;
/// The headless server has no webview channel; screen share frames never reach a sink there.
#[cfg(not(feature = "gui"))]
pub(crate) enum InvokeResponseBody {
    Json(String),
    Raw(Vec<u8>),
}
use tokio::sync::mpsc;

use super::{
    dto::ViewerEventDto,
    forward::{FrameAcks, ViewerMessage, ViewerSink},
    frame::{FRAME_BATCH_HEADER_BYTES, FRAME_BATCH_VERSION, FRAME_HEADER_BYTES, FrameHeader},
};

/// How long a batch waits for the frames that became ready behind its first:
/// one more tick of a 60 fps stream at most, inside the playout delay.
pub(crate) const BATCH_WINDOW: Duration = Duration::from_millis(8);

/// How many records one viewer batch carries at most: the page refuses a
/// longer one whole, so the frames behind go in the next batch.
pub(crate) const MAX_BATCH_RECORDS: usize = 32;

/// The longest viewer batch this mux sends, its header included. The page
/// refuses a longer one whole.
pub(crate) const MAX_BATCH_BYTES: usize = FRAME_BATCH_HEADER_BYTES + 8 * 1024 * 1024;

/// Where one batch message goes: `false` once the webview takes no more.
pub(crate) type ChannelSink = Arc<dyn Fn(InvokeResponseBody) -> bool + Send + Sync>;

/// The event one subscription's channel message carries, beside its number.
#[derive(Serialize)]
struct SubscriptionEvent<'a> {
    subscription: u32,
    event: &'a ViewerEventDto,
}

struct Inner {
    channel: ChannelSink,
    frames: mpsc::UnboundedSender<(u32, FrameHeader, Vec<u8>)>,
    state: Mutex<MuxState>,
    closed: AtomicBool,
}

#[derive(Default)]
struct MuxState {
    /// The number of the next batch.
    next_batch: u32,
    /// The frames each subscription has in each batch not acknowledged yet.
    batches: BTreeMap<u32, BTreeMap<u32, u64>>,
    /// Each subscription's confirmation, for its forwarder.
    acks: BTreeMap<u32, FrameAcks>,
    /// Frames each subscription has had acknowledged in all.
    acked: BTreeMap<u32, u64>,
}

/// The page's one frames channel and its batching task.
pub(crate) struct FramesMux {
    inner: Arc<Inner>,
    task: tokio::task::JoinHandle<()>,
}

impl FramesMux {
    /// Opens a mux over `channel` and starts its batching task.
    pub(crate) fn open(channel: ChannelSink) -> Self {
        let (frames, receiver) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            channel,
            frames,
            state: Mutex::new(MuxState::default()),
            closed: AtomicBool::new(false),
        });
        let task = tokio::spawn(batch_frames(Arc::clone(&inner), receiver));
        Self { inner, task }
    }

    /// The sink one subscription's forwarder writes to.
    pub(crate) fn sink(&self) -> ViewerSink {
        let inner = Arc::clone(&self.inner);
        Arc::new(move |subscription, message| match message {
            ViewerMessage::Event(event) => inner.send_event(subscription, &event),
            ViewerMessage::Frame(header, payload) => {
                inner.queue_frame(subscription, header, payload)
            }
        })
    }

    /// Files `subscription`'s confirmation, for `ack` to grow.
    pub(crate) fn register(&self, subscription: u32, acks: FrameAcks) {
        lock(&self.inner.state).acks.insert(subscription, acks);
    }

    /// A subscription is over: nothing more is acknowledged for it.
    pub(crate) fn retire(&self, subscription: u32) {
        let mut state = lock(&self.inner.state);
        state.acks.remove(&subscription);
        state.acked.remove(&subscription);
    }

    /// Acknowledges every batch up to `batch`, for each subscription its
    /// frames were in. A subscription whose forwarder retired is not counted
    /// again.
    pub(crate) fn ack(&self, batch: u32) {
        let mut state = lock(&self.inner.state);
        let due: Vec<u32> = state
            .batches
            .range(..=batch)
            .map(|(number, _)| *number)
            .collect();
        for number in due {
            let Some(counts) = state.batches.remove(&number) else {
                continue;
            };
            for (subscription, frames) in counts {
                let MuxState { acks, acked, .. } = &mut *state;
                if let Some(acks) = acks.get(&subscription) {
                    let total = acked.entry(subscription).or_default();
                    *total = total.saturating_add(frames);
                    acks.ack(*total);
                }
            }
        }
    }

    /// Whether the mux is closed: its channel takes no more, so nothing it
    /// would forward reaches the page.
    pub(crate) fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// Ends the mux: no frame is queued after it, and its task stops.
    pub(crate) fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
        self.task.abort();
    }
}

impl Drop for FramesMux {
    fn drop(&mut self) {
        self.close();
    }
}

impl Inner {
    fn send_event(&self, subscription: u32, event: &ViewerEventDto) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let Ok(json) = serde_json::to_string(&SubscriptionEvent {
            subscription,
            event,
        }) else {
            // An event that does not serialize is lost, not the subscription.
            return true;
        };
        (self.channel)(InvokeResponseBody::Json(json))
    }

    fn queue_frame(&self, subscription: u32, header: FrameHeader, payload: Vec<u8>) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        self.frames.send((subscription, header, payload)).is_ok()
    }
}

/// Collects frames for as long as one waits, then sends them as one batch,
/// closed at [`MAX_BATCH_RECORDS`] or [`MAX_BATCH_BYTES`]. No timer runs
/// while nothing waits.
async fn batch_frames(
    inner: Arc<Inner>,
    mut frames: mpsc::UnboundedReceiver<(u32, FrameHeader, Vec<u8>)>,
) {
    let mut carried: Option<(u32, FrameHeader, Vec<u8>)> = None;
    loop {
        let first = match carried.take() {
            Some(frame) => frame,
            None => match frames.recv().await {
                Some(frame) => frame,
                None => return,
            },
        };
        let mut bytes = FRAME_BATCH_HEADER_BYTES + record_bytes(&first);
        let mut batch = vec![first];
        let deadline = tokio::time::Instant::now() + BATCH_WINDOW;
        while batch.len() < MAX_BATCH_RECORDS && bytes < MAX_BATCH_BYTES {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                next = frames.recv() => match next {
                    Some(frame) => {
                        let size = record_bytes(&frame);
                        if batch.len() >= MAX_BATCH_RECORDS
                            || bytes.saturating_add(size) > MAX_BATCH_BYTES
                        {
                            // The page refuses a batch past its bound: this
                            // frame opens the next one.
                            carried = Some(frame);
                            break;
                        }
                        bytes += size;
                        batch.push(frame);
                    }
                    None => break,
                },
            }
        }
        if inner.closed.load(Ordering::Acquire) {
            return;
        }
        let number = {
            let mut state = lock(&inner.state);
            let number = state.next_batch;
            state.next_batch = state.next_batch.wrapping_add(1);
            number
        };
        let (message, counts) = encode_batch(number, &batch);
        lock(&inner.state).batches.insert(number, counts);
        if !(inner.channel)(InvokeResponseBody::Raw(message)) {
            inner.closed.store(true, Ordering::Release);
            return;
        }
    }
}

/// The bytes one record adds to a batch: its record header, the frame header
/// and the payload.
fn record_bytes((_, _, payload): &(u32, FrameHeader, Vec<u8>)) -> usize {
    8 + FRAME_HEADER_BYTES + payload.len()
}

/// The batch message for `records`, and the frames each subscription has in
/// it. Each payload is copied once, into the message.
fn encode_batch(
    number: u32,
    records: &[(u32, FrameHeader, Vec<u8>)],
) -> (Vec<u8>, BTreeMap<u32, u64>) {
    let capacity = FRAME_BATCH_HEADER_BYTES
        + records
            .iter()
            .map(|(_, _, payload)| 8 + FRAME_HEADER_BYTES + payload.len())
            .sum::<usize>();
    let mut message = Vec::with_capacity(capacity);
    message.push(FRAME_BATCH_VERSION);
    message.extend_from_slice(&[0, 0, 0]);
    message.extend_from_slice(&number.to_le_bytes());
    let mut counts = BTreeMap::new();
    for (subscription, header, payload) in records {
        message.extend_from_slice(&subscription.to_le_bytes());
        // A frame message is far below 4 GiB; the wire bound keeps it so.
        let length = u32::try_from(FRAME_HEADER_BYTES + payload.len()).unwrap_or(u32::MAX);
        message.extend_from_slice(&length.to_le_bytes());
        header.write(&mut message);
        message.extend_from_slice(payload);
        *counts.entry(*subscription).or_insert(0) += 1;
    }
    (message, counts)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock_unpoisoned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(sequence: u64) -> FrameHeader {
        FrameHeader {
            keyframe: sequence == 0,
            codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
            track: hub_core::video_media::TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            generation: 7,
            sequence,
            timestamp_us: sequence * 33_000,
            capture_unix_us: 1_700_000_000_000_000 + sequence * 33_000,
        }
    }

    #[test]
    fn a_batch_carries_each_record_and_counts_its_subscriptions_frames() {
        let first = frame(1);
        let (message, counts) = encode_batch(
            3,
            &[
                (4, first, vec![1, 2]),
                (0, first, vec![3]),
                (4, first, vec![4]),
            ],
        );
        assert_eq!(&message[..8], &[1, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(counts.get(&4), Some(&2));
        assert_eq!(counts.get(&0), Some(&1));
        let batch = super::super::frame::FrameBatch::parse(&message).unwrap();
        assert_eq!(batch.number, 3);
        assert_eq!(batch.records.len(), 3);
        assert_eq!(batch.records[0].subscription, 4);
        let (read, payload) = FrameHeader::parse(batch.records[0].message).unwrap();
        assert_eq!(read, first);
        assert_eq!(payload, &[1, 2]);
    }

    /// A channel that keeps every raw batch its mux sends.
    fn recording() -> (ChannelSink, Arc<Mutex<Vec<Vec<u8>>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        let sink: ChannelSink = Arc::new(move |body| {
            if let InvokeResponseBody::Raw(bytes) = body {
                lock(&kept).push(bytes);
            }
            true
        });
        (sink, seen)
    }

    fn push(sink: &ViewerSink, subscription: u32, sequence: u64) {
        assert!(sink(
            subscription,
            ViewerMessage::Frame(frame(sequence), vec![subscription as u8; 4])
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn two_subscriptions_share_one_batch_and_one_unacked_does_not_delay_the_other() {
        let (channel, seen) = recording();
        let mux = FramesMux::open(channel);
        let (a, acked_a) = FrameAcks::new();
        let (b, acked_b) = FrameAcks::new();
        mux.register(1, a);
        mux.register(2, b);
        let sink = mux.sink();

        // Both subscriptions have a frame ready inside the window: one batch
        // carries both.
        push(&sink, 1, 1);
        push(&sink, 2, 2);
        tokio::time::sleep(BATCH_WINDOW * 2).await;
        {
            let seen = lock(&seen);
            assert_eq!(seen.len(), 1, "one message for both subscriptions");
            let batch = super::super::frame::FrameBatch::parse(&seen[0]).unwrap();
            let subscriptions: Vec<u32> = batch
                .records
                .iter()
                .map(|record| record.subscription)
                .collect();
            assert_eq!(subscriptions, [1, 2]);
        }

        // Subscription 1 never acknowledged its batch; that holds back only
        // its own forwarder, never the mux or subscription 2.
        push(&sink, 2, 3);
        tokio::time::sleep(BATCH_WINDOW * 2).await;
        {
            let seen = lock(&seen);
            assert_eq!(seen.len(), 2, "subscription 2's frame is not held back");
            let batch = super::super::frame::FrameBatch::parse(&seen[1]).unwrap();
            assert_eq!(batch.records[0].subscription, 2);
        }
        assert_eq!(*acked_a.borrow(), 0);
        assert_eq!(*acked_b.borrow(), 0);

        // Acknowledging batch 1 covers both batches and both subscriptions.
        mux.ack(1);
        assert_eq!(*acked_a.borrow(), 1);
        assert_eq!(*acked_b.borrow(), 2);
    }
}

#[cfg(test)]
mod bound_tests {
    use super::*;

    fn frame(sequence: u64) -> FrameHeader {
        FrameHeader {
            keyframe: sequence == 0,
            codec: hub_core::wire::AudioCodecProfile::H264_ANNEXB,
            track: hub_core::video_media::TrackKind::CAMERA,
            encoding: 1,
            temporal: 0,
            generation: 7,
            sequence,
            timestamp_us: sequence * 33_000,
            capture_unix_us: 0,
        }
    }

    fn recording() -> (ChannelSink, Arc<Mutex<Vec<Vec<u8>>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        let sink: ChannelSink = Arc::new(move |body| {
            if let InvokeResponseBody::Raw(bytes) = body {
                lock(&kept).push(bytes);
            }
            true
        });
        (sink, seen)
    }

    fn push(sink: &ViewerSink, subscription: u32, sequence: u64) {
        assert!(sink(
            subscription,
            ViewerMessage::Frame(frame(sequence), vec![1]),
        ));
    }

    /// The records in a viewer batch, whose bound is larger than the push
    /// parser's.
    fn records_in(message: &[u8]) -> usize {
        let mut at = FRAME_BATCH_HEADER_BYTES;
        let mut count = 0;
        while at < message.len() {
            let length = u32::from_le_bytes(message[at + 4..at + 8].try_into().unwrap()) as usize;
            at += 8 + length;
            count += 1;
        }
        assert_eq!(at, message.len(), "a record ran past the batch");
        count
    }

    /// A window that catches more frames than one batch may carry sends
    /// several batches, each within both bounds.
    #[tokio::test(start_paused = true)]
    async fn more_frames_than_the_bound_become_several_batches_none_past_it() {
        let (channel, seen) = recording();
        let mux = FramesMux::open(channel);
        let (acks, _acked) = FrameAcks::new();
        mux.register(1, acks);
        let sink = mux.sink();
        let total = MAX_BATCH_RECORDS + 6;
        for sequence in 0..total {
            push(&sink, 1, sequence as u64);
        }
        tokio::time::sleep(BATCH_WINDOW * 2).await;
        let seen = lock(&seen);
        assert_eq!(seen.len(), 2, "the bound split the window");
        let mut records = 0;
        for message in seen.iter() {
            assert!(message.len() <= MAX_BATCH_BYTES);
            let count = records_in(message);
            assert!(count <= MAX_BATCH_RECORDS);
            records += count;
        }
        assert_eq!(records, total);
    }

    /// A failed channel send closes the mux, and the host refuses a
    /// subscription on it as one with no frames channel.
    #[tokio::test(start_paused = true)]
    async fn a_channel_that_takes_no_more_closes_the_mux() {
        let sink: ChannelSink = Arc::new(|_| false);
        let mux = FramesMux::open(sink);
        assert!(mux.sink()(1, ViewerMessage::Frame(frame(0), vec![1]),));
        tokio::time::sleep(BATCH_WINDOW * 2).await;
        assert!(mux.is_closed());
    }

    /// Acknowledging a batch of a subscription whose forwarder retired does
    /// not count it again.
    #[tokio::test(start_paused = true)]
    async fn a_retired_subscription_is_not_counted_by_a_late_ack() {
        let (channel, _seen) = recording();
        let mux = FramesMux::open(channel);
        let (acks, acked) = FrameAcks::new();
        mux.register(1, acks);
        let sink = mux.sink();
        push(&sink, 1, 0);
        tokio::time::sleep(BATCH_WINDOW * 2).await;
        assert_eq!(*acked.borrow(), 0);
        mux.retire(1);
        mux.ack(0);
        assert!(
            !lock(&mux.inner.state).acked.contains_key(&1),
            "a retired subscription keeps no count"
        );
    }
}

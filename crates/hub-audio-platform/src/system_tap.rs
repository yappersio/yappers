//! Runs the tap of the whole system's output that the echo canceller takes as its reference
//! (`echo_reference`), only while a call's microphone is open.
//!
//! A tap may take seconds to set up and waits on the person where the system asks, so a thread
//! of its own starts and stops it; the audio worker only sets a flag and drains a lock-free
//! ring, and never waits for it. A tap that does not start is tried again, more and more rarely.
//! Its samples reach that ring and nothing else.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, Thread},
    time::Duration,
};

use crate::{
    callback_ring::CallbackRing,
    system_audio::{SystemAudioCapture, SystemAudioError, SystemAudioFrame},
};

/// The ring holds 200 ms at 48 kHz.
const RING_SAMPLES: usize = 9_600;
/// The pause after a tap that did not start, doubled after each until the longest.
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LONGEST_RETRY: Duration = Duration::from_secs(300);

struct Shared {
    wanted: AtomicBool,
    ended: AtomicBool,
    ring: CallbackRing,
}

/// See the module doc. Dropped, its thread stops the tap and ends by itself.
pub(crate) struct SystemTap {
    shared: Arc<Shared>,
    thread: Thread,
}

impl SystemTap {
    /// A tap of the system, stopped until wanted; `None` when its thread does not start.
    pub(crate) fn new() -> Option<Self> {
        Self::with(|ring_sink| {
            SystemAudioCapture::start_whole(move |frame: SystemAudioFrame| ring_sink(frame.pcm()))
        })
    }

    /// With `start` starting the capture that hands interleaved stereo to its sink until dropped.
    fn with<C>(
        start: impl Fn(Box<dyn Fn(&[i16]) -> bool + Send>) -> Result<C, SystemAudioError>
        + Send
        + 'static,
    ) -> Option<Self> {
        let shared = Arc::new(Shared {
            wanted: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            ring: CallbackRing::new(RING_SAMPLES),
        });
        let thread_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("hub-echo-tap".to_owned())
            .spawn(move || run(&thread_shared, &start))
            .ok()?;
        Some(Self {
            shared,
            thread: thread.thread().clone(),
        })
    }

    /// Runs the tap or stops it; at once back, the tap follows.
    pub(crate) fn set_wanted(&self, wanted: bool) {
        if self.shared.wanted.swap(wanted, Ordering::AcqRel) != wanted {
            self.thread.unpark();
        }
    }

    /// What the tap delivered since the last look, 48 kHz mono.
    pub(crate) fn drain(&self) -> Vec<f32> {
        self.shared.ring.drain(usize::MAX)
    }
}

impl Drop for SystemTap {
    fn drop(&mut self) {
        self.shared.ended.store(true, Ordering::Release);
        self.thread.unpark();
    }
}

fn run<C>(
    shared: &Arc<Shared>,
    start: &impl Fn(Box<dyn Fn(&[i16]) -> bool + Send>) -> Result<C, SystemAudioError>,
) {
    let mut running: Option<C> = None;
    let mut retry = FIRST_RETRY;
    while !shared.ended.load(Ordering::Acquire) {
        let wanted = shared.wanted.load(Ordering::Acquire);
        if !wanted {
            drop(running.take());
            retry = FIRST_RETRY;
            thread::park();
            continue;
        }
        if running.is_some() {
            thread::park();
            continue;
        }
        let sink = Arc::clone(shared);
        match start(Box::new(move |stereo| {
            let on = sink.wanted.load(Ordering::Acquire) && !sink.ended.load(Ordering::Acquire);
            if on {
                sink.ring.push_interleaved_mono(stereo, 2);
            }
            on
        })) {
            Ok(capture) => running = Some(capture),
            Err(SystemAudioError::Unsupported) => {
                tracing::info!("media: the echo canceller has no system sound here");
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "media: the echo canceller's system sound did not start");
                thread::park_timeout(retry);
                retry = (retry * 2).min(LONGEST_RETRY);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Mutex, atomic::AtomicUsize},
        time::Instant,
    };

    use super::*;

    type Sink = Box<dyn Fn(&[i16]) -> bool + Send>;

    /// A capture that counts itself while it lives.
    struct Fake(Arc<AtomicUsize>);

    impl Drop for Fake {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn until(what: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !what() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        what()
    }

    #[test]
    fn it_runs_only_while_wanted_and_ends_with_its_owner() {
        let live = Arc::new(AtomicUsize::new(0));
        let sink: Arc<Mutex<Option<Sink>>> = Arc::default();
        let (started, kept) = (Arc::clone(&live), Arc::clone(&sink));
        let tap = SystemTap::with(move |sink| {
            started.fetch_add(1, Ordering::AcqRel);
            *kept.lock().unwrap() = Some(sink);
            Ok(Fake(Arc::clone(&started)))
        })
        .unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(live.load(Ordering::Acquire), 0, "not before it is wanted");

        tap.set_wanted(true);
        assert!(until(|| live.load(Ordering::Acquire) == 1));
        assert!(sink.lock().unwrap().as_ref().unwrap()(&[
            8_192, 16_384, 0, 0
        ]));
        assert_eq!(tap.drain(), [0.375, 0.0], "mono");

        tap.set_wanted(false);
        assert!(until(|| live.load(Ordering::Acquire) == 0));
        assert!(
            !sink.lock().unwrap().as_ref().unwrap()(&[1, 1]),
            "a late frame is refused"
        );
        assert!(tap.drain().is_empty(), "and kept nowhere");

        tap.set_wanted(true);
        assert!(until(|| live.load(Ordering::Acquire) == 1));
        drop(tap);
        assert!(until(|| live.load(Ordering::Acquire) == 0));
        assert!(!sink.lock().unwrap().as_ref().unwrap()(&[1, 1]));
    }

    /// macOS holds the first start until the person answered; the worker never waits for it.
    #[test]
    fn a_start_that_hangs_holds_nobody_up() {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let tap = SystemTap::with(move |_sink| {
            let _ = held.lock().unwrap().recv();
            Err::<(), _>(SystemAudioError::Setup)
        })
        .unwrap();
        let began = Instant::now();
        tap.set_wanted(true);
        thread::sleep(Duration::from_millis(20));
        assert!(tap.drain().is_empty());
        tap.set_wanted(false);
        drop(tap);
        assert!(began.elapsed() < Duration::from_secs(1));
        drop(release);
    }
}

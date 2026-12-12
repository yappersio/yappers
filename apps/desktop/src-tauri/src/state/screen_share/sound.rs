//! A share's sound on this desktop (T13, SS7; `docs/design/screen-share.md`,
//! "Stream audio"): whether this platform captures what the system plays
//! without this app's own sound -- Windows 10 2004 and later, through
//! `hub-audio-platform` -- and the capture that runs while a share carries
//! sound, handing each frame to hub-app's share at once.
//!
//! Whether sound can be captured is found by setting a capture up once,
//! which takes a moment: the first ask starts that off the asking thread and
//! says no until it answered. "Include sound" is offered only once it said
//! yes. The probe is handed in ([`SoundProbe`]): this crate's unit tests use
//! a fake that answers no, so none of them touches the system's audio.
//!
//! A capture belongs to one share and stops when dropped: with its share's
//! end, a turn of the sound off, the app lock, or when the call it pushes to
//! is gone. A capture that hears nothing while other apps play -- on macOS a
//! refused "System Audio Recording Only" -- calls the notice it was handed
//! ([`SoundCapture::start_with_notice`]). A capture that fails is set up again by `hub-audio-platform`
//! after a pause, and the share goes on without sound meanwhile; an audio
//! device error never ends the share.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use hub_app::HubApp;

use super::ScreenShareErrorKind;
use crate::state::DesktopStateError;

const UNASKED: u8 = 0;
const PROBING: u8 = 1;
const SUPPORTED: u8 = 2;
const UNSUPPORTED: u8 = 3;

/// Finds out whether this platform captures the system's sound; it may take
/// a moment, and runs off the asking thread.
pub(super) type SoundProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// Told when a capture's sound looks blocked, on the capture's thread.
pub(super) type SoundNotice = Arc<dyn Fn() + Send + Sync>;

/// Whether this platform captures the system's sound (see the module doc).
pub(super) struct SoundSupport {
    state: AtomicU8,
    probe: SoundProbe,
}

impl SoundSupport {
    pub(super) fn new(probe: SoundProbe) -> Self {
        Self {
            state: AtomicU8::new(UNASKED),
            probe,
        }
    }

    /// With the platform's own probe; in this crate's unit tests, a fake
    /// that answers no.
    pub(super) fn system() -> Self {
        let probe: SoundProbe = if cfg!(test) {
            Arc::new(|| false)
        } else {
            Arc::new(platform::probe)
        };
        Self::new(probe)
    }

    /// Whether sound can be captured, as far as known: the first ask starts
    /// the probe on a thread of its own and answers no.
    pub(super) fn available(self: &Arc<Self>) -> bool {
        match self
            .state
            .compare_exchange(UNASKED, PROBING, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => {
                let support = Arc::clone(self);
                let started = std::thread::Builder::new()
                    .name("hub-sound-probe".to_owned())
                    .spawn(move || {
                        let answer = if (support.probe)() {
                            SUPPORTED
                        } else {
                            UNSUPPORTED
                        };
                        support.state.store(answer, Ordering::Release);
                    });
                if started.is_err() {
                    self.state.store(UNSUPPORTED, Ordering::Release);
                }
                false
            }
            Err(state) => state == SUPPORTED,
        }
    }

    /// Sets the answer, as a probe would; asking again runs no probe.
    #[cfg(test)]
    pub(super) fn answered(supported: bool) -> Self {
        let never: SoundProbe = Arc::new(|| panic!("a known answer runs no probe"));
        Self {
            state: AtomicU8::new(if supported { SUPPORTED } else { UNSUPPORTED }),
            probe: never,
        }
    }
}

/// The capture feeding one share's sound; it stops when dropped.
#[derive(Debug)]
pub(super) struct SoundCapture {
    _capture: platform::Capture,
}

impl SoundCapture {
    /// Starts capturing into `app`'s share, off the async runtime's threads
    /// since setting a capture up waits on the system. Refused as
    /// `screen_share_sound_unavailable` where sound cannot be captured or
    /// the capture did not start.
    pub(super) async fn start(
        support: &Arc<SoundSupport>,
        app: &Arc<HubApp>,
    ) -> Result<Self, DesktopStateError> {
        Self::start_with_notice(support, app, Arc::new(|| ())).await
    }

    /// As [`Self::start`], calling `blocked` when the sound looks blocked.
    pub(super) async fn start_with_notice(
        support: &Arc<SoundSupport>,
        app: &Arc<HubApp>,
        blocked: SoundNotice,
    ) -> Result<Self, DesktopStateError> {
        let unavailable = || DesktopStateError::ScreenShare(ScreenShareErrorKind::SoundUnavailable);
        if !support.available() {
            return Err(unavailable());
        }
        let app = Arc::clone(app);
        let capture = tokio::task::spawn_blocking(move || platform::start(app, blocked))
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        Ok(Self { _capture: capture })
    }
}

#[cfg(all(
    feature = "gui",
    any(target_os = "windows", target_os = "macos", target_os = "linux")
))]
mod platform {
    use std::sync::Arc;

    use hub_app::{HubApp, ScreenShareError, StreamAudioFrame};
    use hub_audio_platform::{SystemAudioCapture, SystemAudioFrame, SystemAudioSink};

    use super::SoundNotice;

    pub(super) type Capture = SystemAudioCapture;

    pub(super) fn probe() -> bool {
        SystemAudioCapture::probe()
    }

    /// Hands each frame to the share, and tells `blocked` when the sound
    /// looks blocked.
    struct ShareSound {
        app: Arc<HubApp>,
        blocked: SoundNotice,
    }

    impl SystemAudioSink for ShareSound {
        fn frame(&mut self, frame: SystemAudioFrame) -> bool {
            let (pcm, capture_timestamp_us) = frame.into_parts();
            let Ok(frame) = StreamAudioFrame::new(pcm, capture_timestamp_us) else {
                return true;
            };
            !matches!(
                self.app.screen_share().push_audio(frame),
                Err(ScreenShareError::NotInCall)
            )
        }

        fn sound_blocked(&mut self) {
            (self.blocked)();
        }
    }

    /// Captures into `app`'s share until dropped, or until the call the
    /// share was in is gone.
    pub(super) fn start(app: Arc<HubApp>, blocked: SoundNotice) -> Option<Capture> {
        SystemAudioCapture::start(ShareSound { app, blocked }).ok()
    }
}

#[cfg(not(all(
    feature = "gui",
    any(target_os = "windows", target_os = "macos", target_os = "linux")
)))]
mod platform {
    use std::sync::Arc;

    use hub_app::HubApp;

    use super::SoundNotice;

    /// No capture exists here.
    #[derive(Debug)]
    pub(super) enum Capture {}

    pub(super) fn probe() -> bool {
        false
    }

    pub(super) fn start(_app: Arc<HubApp>, _blocked: SoundNotice) -> Option<Capture> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Mutex, mpsc},
        thread::{self, ThreadId},
        time::Duration,
    };

    use super::*;

    #[test]
    fn a_known_answer_is_kept_and_asks_nothing_more() {
        assert!(Arc::new(SoundSupport::answered(true)).available());
        assert!(!Arc::new(SoundSupport::answered(false)).available());
    }

    #[test]
    fn the_first_ask_runs_the_probe_handed_in_off_the_asking_thread_and_says_no_meanwhile() {
        let (ran, probed) = mpsc::channel::<ThreadId>();
        let ran = Mutex::new(ran);
        let probe: SoundProbe = Arc::new(move || {
            let _ = ran
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .send(thread::current().id());
            true
        });
        let support = Arc::new(SoundSupport::new(probe));
        assert!(!support.available(), "no until the probe answered");
        let on = probed
            .recv_timeout(Duration::from_secs(10))
            .expect("the probe ran");
        assert_ne!(on, thread::current().id());
        // Asked again while it runs, or after, it never runs a second probe.
        let _ = support.available();
        assert!(probed.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn the_first_ask_says_no_while_the_probe_runs() {
        let support = Arc::new(SoundSupport::answered(false));
        support.state.store(PROBING, Ordering::Release);
        assert!(!support.available());
        assert_eq!(support.state.load(Ordering::Acquire), PROBING);
    }
}

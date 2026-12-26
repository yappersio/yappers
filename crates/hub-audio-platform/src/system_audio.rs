//! What the system plays, captured for a screen share's sound (T13,
//! `docs/design/screen-share.md`, "Stream audio").
//!
//! On Windows it is WASAPI process loopback in the mode that leaves out this
//! process's own tree: the webview's processes are Hub's children, so
//! neither the voices Hub plays nor its own sounds ever reach the viewers,
//! who would hear themselves again. It captures 16-bit stereo at 48 kHz on a
//! thread of its own and hands on 20 ms frames on the capture's clock
//! ([`SystemAudioFrame`]); a pause of the capture -- nothing plays, and the
//! system delivers nothing -- shows as a jump of that clock. There is no
//! fallback to plain loopback, which carries the echo: a Windows without
//! process loopback (before 10 2004), and every other platform, captures
//! nothing ([`SystemAudioCapture::probe`] says so), so sound is not offered.
//!
//! On macOS 14.2 and later it is a Core Audio process tap of every process
//! but this one (`tap.rs`), handed on the same way. A macOS before 14.2
//! captures nothing.
//!
//! The capture stops when its handle is stopped or dropped, or when its
//! sink refuses a frame. A capture that fails once it ran -- the audio
//! device it follows disabled, unplugged or changed -- is set up again after
//! a growing pause, so a share's sound comes back by itself. The thread
//! releases every COM object it holds and leaves its apartment on each of
//! those paths.

#[cfg(any(target_os = "windows", target_os = "macos", test))]
mod assembler;
#[cfg(target_os = "windows")]
mod loopback;
#[cfg(target_os = "macos")]
mod tap;

/// What a capture takes, and how it hands it on.
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// Every app but this one, in 20 ms frames: a share's sound.
    Others,
    /// Everything the system plays, this app included, in 10 ms frames as they come: the echo
    /// canceller's reference.
    Whole,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl Scope {
    fn assembler(self) -> assembler::FrameAssembler {
        match self {
            Self::Others => assembler::FrameAssembler::default(),
            Self::Whole => assembler::FrameAssembler::of(hub_audio::STREAM_AUDIO_FRAME_SAMPLES / 2),
        }
    }
}

/// One 20 ms frame of what the system plays: 960 samples a channel at
/// 48 kHz, left and right interleaved, at its capture time in microseconds,
/// never zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemAudioFrame {
    pcm: Vec<i16>,
    capture_timestamp_us: u64,
}

impl SystemAudioFrame {
    #[must_use]
    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }

    #[must_use]
    pub const fn capture_timestamp_us(&self) -> u64 {
        self.capture_timestamp_us
    }

    #[must_use]
    pub fn into_parts(self) -> (Vec<i16>, u64) {
        (self.pcm, self.capture_timestamp_us)
    }
}

/// Where a capture hands its frames, on its own thread: `false` stops it.
pub trait SystemAudioSink: Send + 'static {
    fn frame(&mut self, frame: SystemAudioFrame) -> bool;

    /// The capture heard nothing for a while as other apps kept playing: on
    /// macOS most likely "System Audio Recording Only" refused or taken
    /// back. Told once until sound comes again; Windows never tells it.
    fn sound_blocked(&mut self) {}
}

impl<F> SystemAudioSink for F
where
    F: FnMut(SystemAudioFrame) -> bool + Send + 'static,
{
    fn frame(&mut self, frame: SystemAudioFrame) -> bool {
        self(frame)
    }
}

/// A running capture of what the system plays (see the module doc).
pub struct SystemAudioCapture {
    /// Held for its drop, which stops the capture's thread.
    #[cfg(target_os = "windows")]
    _running: loopback::Capture,
    #[cfg(target_os = "macos")]
    _running: tap::Capture,
}

impl SystemAudioCapture {
    /// Whether this system captures its sound without this process's own:
    /// on Windows it sets a capture up and lets it go again, which takes a
    /// moment, so ask once, off the thread that draws the window. On macOS
    /// it asks the system's version only.
    #[must_use]
    pub fn probe() -> bool {
        #[cfg(target_os = "windows")]
        {
            loopback::probe()
        }
        #[cfg(target_os = "macos")]
        {
            tap::probe()
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            false
        }
    }

    /// Starts capturing, handing each frame to `sink` on the capture's own
    /// thread, and returns once the capture runs. On macOS it returns at
    /// once: the tap's first start waits on the person's permission, and the
    /// frames come once it runs.
    pub fn start(sink: impl SystemAudioSink) -> Result<Self, SystemAudioError> {
        #[cfg(target_os = "windows")]
        {
            Ok(Self {
                _running: loopback::Capture::start(Box::new(sink))?,
            })
        }
        #[cfg(target_os = "macos")]
        {
            Ok(Self {
                _running: tap::Capture::start(Box::new(sink))?,
            })
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            drop(sink);
            Err(SystemAudioError::Unsupported)
        }
    }

    /// As [`Self::start`], but of everything the system plays, this app
    /// included, in 10 ms frames: the echo canceller's reference, never a
    /// share's sound, whose viewers would hear themselves.
    pub(crate) fn start_whole(sink: impl SystemAudioSink) -> Result<Self, SystemAudioError> {
        #[cfg(target_os = "windows")]
        {
            Ok(Self {
                _running: loopback::Capture::start_whole(Box::new(sink))?,
            })
        }
        #[cfg(target_os = "macos")]
        {
            Ok(Self {
                _running: tap::Capture::start_whole(Box::new(sink))?,
            })
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            drop(sink);
            Err(SystemAudioError::Unsupported)
        }
    }

    /// Stops the capture and waits for its thread, which lets go of the
    /// system's audio at once: taking `self` drops the capture here.
    pub fn stop(self) {}
}

impl std::fmt::Debug for SystemAudioCapture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("SystemAudioCapture").finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SystemAudioError {
    #[error("this system cannot capture its sound without this app's own")]
    Unsupported,
    #[error("the system's sound capture could not be set up")]
    Setup,
    #[error("the system's sound capture thread could not start")]
    Thread,
}

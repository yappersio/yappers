//! Real-time scheduling for the threads that carry live audio: on Windows the Multimedia Class
//! Scheduler Service's "Audio" task (MMCSS), which WebRTC and Discord give their audio threads,
//! so a busy machine never holds a playout tick or a device callback up. Elsewhere it is a
//! no-op: macOS and Linux schedule an audio thread's short wake-ups well enough, and raising
//! them needs privileges an app does not have.

/// The calling thread runs as an MMCSS "Audio" task until this is dropped.
pub struct AudioThreadPriority {
    #[cfg(windows)]
    handle: Option<windows::Win32::Foundation::HANDLE>,
}

impl AudioThreadPriority {
    /// Registers the calling thread with MMCSS. A refusal (the service is off, a server SKU)
    /// leaves the thread at its normal priority; audio still plays, only less protected.
    #[must_use]
    pub fn enter() -> Self {
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
            let mut task_index = 0_u32;
            // SAFETY: a static NUL-terminated task name and a valid out pointer, on the thread
            // the registration is for; the handle is reverted on the same thread in `drop`.
            let handle = unsafe {
                AvSetMmThreadCharacteristicsW(windows::core::w!("Audio"), &raw mut task_index)
            }
            .ok();
            Self { handle }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    /// Whether the thread is registered with MMCSS.
    #[must_use]
    pub const fn is_registered(&self) -> bool {
        #[cfg(windows)]
        {
            self.handle.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

impl Drop for AudioThreadPriority {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(handle) = self.handle.take() {
            use windows::Win32::System::Threading::AvRevertMmThreadCharacteristics;
            // SAFETY: the handle MMCSS returned for this thread, reverted once.
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

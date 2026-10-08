//! Fixed-rate native device callback buffers. Platform adapters never carry PCM through UI RPC.
use crate::{AudioCallbackReport, AudioStreamFault, callback_ring::CallbackRing};
use std::sync::atomic::{AtomicU8, Ordering};

pub struct NativeAudioBuffers {
    capture: CallbackRing,
    playback: CallbackRing,
    fault: AtomicU8,
}
impl Default for NativeAudioBuffers {
    fn default() -> Self {
        Self::new()
    }
}
impl NativeAudioBuffers {
    pub fn new() -> Self {
        Self {
            capture: CallbackRing::new(9_600),
            playback: CallbackRing::new(9_600),
            fault: AtomicU8::new(0),
        }
    }
    pub fn capture_pcm16(&self, samples: &[i16]) {
        self.capture.push_interleaved_mono(samples, 1);
    }
    pub fn playback_pcm16(&self, samples: &mut [i16]) {
        self.playback.fill_interleaved(samples, 1);
    }
    pub fn drain_capture(&self, maximum: usize) -> Vec<f32> {
        self.capture.drain(maximum)
    }
    pub fn queue_playback(&self, samples: &[f32]) -> usize {
        self.playback.push(samples)
    }
    pub fn playback_queued(&self) -> usize {
        self.playback.len()
    }
    pub fn report_fault(&self, code: u8) {
        let _ = self
            .fault
            .compare_exchange(0, code.max(1), Ordering::AcqRel, Ordering::Acquire);
    }
    pub fn fault(&self) -> Option<AudioStreamFault> {
        match self.fault.load(Ordering::Acquire) {
            0 => None,
            2 => Some(AudioStreamFault::PermissionDenied),
            _ => Some(AudioStreamFault::DeviceUnavailable),
        }
    }
    pub fn report(&self) -> AudioCallbackReport {
        let capture = self.capture.report();
        let playback = self.playback.report();
        AudioCallbackReport {
            capture_samples_dropped: capture.dropped,
            playback_samples_dropped: playback.dropped,
            playback_samples_missing: playback.missing,
        }
    }
}

//! Fixed-rate native device callback buffers. Platform adapters never carry PCM through UI RPC.
use crate::{
    AudioCallbackReport, AudioStreamFault,
    callback_ring::CallbackRing,
    streams::{decode_fault, encode_fault},
};
use std::sync::{
    Arc,
    atomic::{AtomicPtr, AtomicU8, AtomicU32, AtomicU64, Ordering},
};

pub struct NativeAudioBuffers {
    capture: CallbackRing,
    playback: CallbackRing,
    fault: AtomicU8,
    capture_buffers: AtomicU64,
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
            capture_buffers: AtomicU64::new(0),
        }
    }
    pub fn capture_pcm16(&self, samples: &[i16]) {
        if !samples.is_empty() {
            self.capture_buffers.fetch_add(1, Ordering::Relaxed);
        }
        self.capture.push_interleaved_mono(samples, 1);
    }
    pub fn playback_pcm16(&self, samples: &mut [i16]) {
        self.playback.fill_interleaved(samples, 1);
    }
    /// Wakes `thread` whenever the native capture callback delivered samples.
    pub fn wake_on_capture(&self, thread: std::thread::Thread) {
        self.capture.wake_on_push(thread);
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
    /// Keeps the first fault, in the one code table the CPAL streams use too.
    pub fn report_fault(&self, fault: AudioStreamFault) {
        let _ = self.fault.compare_exchange(
            0,
            encode_fault(fault),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
    pub fn fault(&self) -> Option<AudioStreamFault> {
        decode_fault(self.fault.load(Ordering::Acquire))
    }
    pub fn report(&self) -> AudioCallbackReport {
        let capture = self.capture.report();
        let playback = self.playback.report();
        AudioCallbackReport {
            capture_samples_dropped: capture.dropped,
            playback_samples_dropped: playback.dropped,
            playback_samples_missing: playback.missing,
            capture_buffers: self.capture_buffers.load(Ordering::Relaxed),
            interruptions: 0,
            route_changes: 0,
        }
    }
}

/// How many native stream sets may be open at once (a call and a microphone test).
const NATIVE_SLOTS: usize = 2;

/// The process-wide registry the native audio callbacks find their buffers in by stream id,
/// without a lock (code review P5 #9): a 20 ms device callback never waits on an open or a
/// close, and no poisoned lock silences it. A callback pins its slot while it uses the buffers;
/// a removal unpublishes the id first and frees the buffers only once no callback holds them.
pub struct NativeBufferSlots {
    slots: [NativeSlot; NATIVE_SLOTS],
}

struct NativeSlot {
    /// The stream id the slot serves; 0 while it serves none.
    id: AtomicU64,
    /// Callbacks inside [`NativeBufferSlots::with`] on this slot right now.
    users: AtomicU32,
    /// An `Arc::into_raw` of the buffers, owned by the slot; null while free.
    io: AtomicPtr<NativeAudioBuffers>,
}

impl NativeSlot {
    const fn new() -> Self {
        Self {
            id: AtomicU64::new(0),
            users: AtomicU32::new(0),
            io: AtomicPtr::new(std::ptr::null_mut()),
        }
    }
}

impl Default for NativeBufferSlots {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeBufferSlots {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [NativeSlot::new(), NativeSlot::new()],
        }
    }

    /// Serves `io` under `id` (never 0); `false` when every slot is taken.
    pub fn insert(&self, id: u64, io: &Arc<NativeAudioBuffers>) -> bool {
        if id == 0 {
            return false;
        }
        let raw = Arc::into_raw(Arc::clone(io)).cast_mut();
        for slot in &self.slots {
            if slot
                .io
                .compare_exchange(
                    std::ptr::null_mut(),
                    raw,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                slot.id.store(id, Ordering::SeqCst);
                return true;
            }
        }
        // SAFETY: `raw` came from `Arc::into_raw` above and no slot took it.
        drop(unsafe { Arc::from_raw(raw) });
        false
    }

    /// Runs `use_io` on the buffers served under `id`; `None` when no slot serves it. Wait-free.
    pub fn with<T>(&self, id: u64, use_io: impl FnOnce(&NativeAudioBuffers) -> T) -> Option<T> {
        if id == 0 {
            return None;
        }
        let mut use_io = Some(use_io);
        for slot in &self.slots {
            slot.users.fetch_add(1, Ordering::SeqCst);
            let mut used = None;
            if slot.id.load(Ordering::SeqCst) == id {
                let raw = slot.io.load(Ordering::SeqCst);
                if !raw.is_null()
                    && let Some(use_io) = use_io.take()
                {
                    // SAFETY: the id still named this slot after the pin, so `remove` has not
                    // unpublished it yet, or waits for this pin to end: the slot's `Arc` lives.
                    used = Some(use_io(unsafe { &*raw }));
                }
            }
            slot.users.fetch_sub(1, Ordering::SeqCst);
            if used.is_some() {
                return used;
            }
        }
        None
    }

    /// Stops serving `id`: no callback finds it from now on, and its buffers are dropped once
    /// the callbacks using them right now returned.
    pub fn remove(&self, id: u64) {
        if id == 0 {
            return;
        }
        for slot in &self.slots {
            if slot
                .id
                .compare_exchange(id, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                continue;
            }
            while slot.users.load(Ordering::SeqCst) != 0 {
                std::thread::yield_now();
            }
            let raw = slot.io.swap(std::ptr::null_mut(), Ordering::SeqCst);
            if !raw.is_null() {
                // SAFETY: the slot owned this `Arc::into_raw`, and no callback holds it any more.
                drop(unsafe { Arc::from_raw(raw) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_serve_two_streams_and_refuse_a_third() {
        let slots = NativeBufferSlots::new();
        let (first, second, third) = (
            Arc::new(NativeAudioBuffers::new()),
            Arc::new(NativeAudioBuffers::new()),
            Arc::new(NativeAudioBuffers::new()),
        );
        assert!(slots.insert(1, &first));
        assert!(slots.insert(2, &second));
        assert!(!slots.insert(3, &third));
        assert_eq!(
            Arc::strong_count(&third),
            1,
            "a refused insert keeps nothing"
        );
        assert_eq!(slots.with(2, |_| 7), Some(7));
        slots.remove(1);
        assert_eq!(slots.with(1, |_| ()), None);
        assert_eq!(
            Arc::strong_count(&first),
            1,
            "a removed stream's buffers are released"
        );
        assert!(slots.insert(3, &third));
        assert_eq!(slots.with(3, |_| ()), Some(()));
    }

    /// Callbacks hammering the slots while streams open and close never see freed buffers:
    /// each use finds the live buffers of its id or nothing.
    #[test]
    fn removing_while_callbacks_run_is_safe() {
        let slots = Arc::new(NativeBufferSlots::new());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let callbacks: Vec<_> = (0..2)
            .map(|_| {
                let (slots, stop) = (Arc::clone(&slots), Arc::clone(&stop));
                std::thread::spawn(move || {
                    let mut samples = [0_i16; 960];
                    while !stop.load(Ordering::Acquire) {
                        for id in 1..=50 {
                            slots.with(id, |io| io.playback_pcm16(&mut samples));
                            slots.with(id, |io| io.capture_pcm16(&samples));
                        }
                    }
                })
            })
            .collect();
        for id in 1..=50 {
            let io = Arc::new(NativeAudioBuffers::new());
            assert!(slots.insert(id, &io));
            std::thread::yield_now();
            slots.remove(id);
            assert_eq!(Arc::strong_count(&io), 1);
        }
        stop.store(true, Ordering::Release);
        for callback in callbacks {
            callback.join().unwrap();
        }
    }

    #[test]
    fn native_capture_buffers_are_counted_for_the_stall_watchdog() {
        let io = NativeAudioBuffers::new();
        assert_eq!(io.report().capture_buffers, 0);
        io.capture_pcm16(&[]);
        io.capture_pcm16(&[0_i16; 960]);
        io.capture_pcm16(&[0_i16; 480]);
        assert_eq!(io.report().capture_buffers, 2);
    }

    #[test]
    fn native_fault_codes_share_the_one_table() {
        let io = NativeAudioBuffers::new();
        io.report_fault(AudioStreamFault::PermissionDenied);
        io.report_fault(AudioStreamFault::DeviceChanged);
        assert_eq!(
            io.fault(),
            Some(AudioStreamFault::PermissionDenied),
            "the first fault stays"
        );
        let permission = i32::from(encode_fault(AudioStreamFault::PermissionDenied));
        assert_eq!(
            AudioStreamFault::from_native_code(permission),
            AudioStreamFault::PermissionDenied
        );
        for unknown in [3, 77, -1] {
            assert_eq!(
                AudioStreamFault::from_native_code(unknown),
                AudioStreamFault::DeviceUnavailable
            );
        }
    }
}

//! VideoToolbox's hardware H.264 encoder for one capture, and its frames as
//! Annex B (see the parent module).

use std::{
    ffi::c_int,
    ptr::{self, NonNull},
    slice,
    sync::{Arc, Weak, atomic::Ordering},
};

use block2::RcBlock;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMSampleAttachmentKey_NotSync,
    kCMTimeInvalid, kCMVideoCodecType_H264,
};
use objc2_core_video::{CVImageBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_DataRateLimits, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTEncodeFrameOptionKey_ForceKeyFrame,
    kVTInvalidSessionErr, kVTProfileLevel_H264_High_3_0, kVTProfileLevel_H264_High_3_1,
    kVTProfileLevel_H264_High_3_2, kVTProfileLevel_H264_High_4_0, kVTProfileLevel_H264_High_4_1,
    kVTProfileLevel_H264_High_4_2, kVTProfileLevel_H264_High_5_0, kVTProfileLevel_H264_High_5_1,
    kVTProfileLevel_H264_High_5_2,
    kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder,
};

use super::super::annex_b::avcc_to_annex_b;
use super::super::plan::{AvcLevel, FramePacer};
use super::super::{CaptureConfig, CaptureEnd, NativeFrame, RateTargets};
use super::stream::CaptureShared;
use super::{first_attachment, micros, time_of};

/// How many encodes in a row may fail before the capture gives up.
const MAX_ENCODE_FAILURES: u32 = 30;

/// The VideoToolbox profile and level of `level`.
fn profile_level(level: AvcLevel) -> &'static CFString {
    // SAFETY: VideoToolbox's constant strings, alive for the process.
    unsafe {
        match level {
            AvcLevel::L3_0 => kVTProfileLevel_H264_High_3_0,
            AvcLevel::L3_1 => kVTProfileLevel_H264_High_3_1,
            AvcLevel::L3_2 => kVTProfileLevel_H264_High_3_2,
            AvcLevel::L4_0 => kVTProfileLevel_H264_High_4_0,
            AvcLevel::L4_1 => kVTProfileLevel_H264_High_4_1,
            AvcLevel::L4_2 => kVTProfileLevel_H264_High_4_2,
            AvcLevel::L5_0 => kVTProfileLevel_H264_High_5_0,
            AvcLevel::L5_1 => kVTProfileLevel_H264_High_5_1,
            AvcLevel::L5_2 => kVTProfileLevel_H264_High_5_2,
        }
    }
}

/// Sets one property of `session`. A property the encoder does not take is
/// logged, not fatal: the session encodes without it.
fn set_property(session: &VTCompressionSession, key: &CFString, value: &CFType) {
    // SAFETY: a valid session, one of VideoToolbox's keys, and a value of the
    // type the key takes.
    let status = unsafe { VTSessionSetProperty(session, key, Some(value)) };
    if status != 0 {
        tracing::debug!(status, %key, "screen share: the encoder refused a property");
    }
}

/// Aims `session` at `rate`.
fn set_rate(session: &VTCompressionSession, rate: RateTargets) {
    let bitrate = i64::from(rate.bitrate_bps);
    // The ceiling over one second, in bytes.
    let ceiling = CFNumber::new_i64(i64::from(rate.ceiling_bps() / 8));
    let second = CFNumber::new_f64(1.0);
    let limits = CFArray::from_objects(&[&*ceiling, &*second]);
    // SAFETY: VideoToolbox's constant keys, alive for the process.
    let (average, data_rate, frame_rate) = unsafe {
        (
            kVTCompressionPropertyKey_AverageBitRate,
            kVTCompressionPropertyKey_DataRateLimits,
            kVTCompressionPropertyKey_ExpectedFrameRate,
        )
    };
    set_property(session, average, &CFNumber::new_i64(bitrate));
    set_property(session, data_rate, &limits);
    set_property(session, frame_rate, &CFNumber::new_i32(i32::from(rate.fps)));
}

/// The block VideoToolbox calls with each encoded frame.
type OutputBlock = RcBlock<dyn Fn(i32, VTEncodeInfoFlags, *mut CMSampleBuffer)>;

/// The encoder of one capture, and the last picture it was given. Touched
/// only on the capture's queue, under its mutex.
pub(super) struct Encoder {
    config: CaptureConfig,
    pub(super) pacer: FramePacer,
    session: Option<(CFRetained<VTCompressionSession>, OutputBlock)>,
    /// The size the session encodes, in pixels.
    size: (usize, usize),
    pub(super) last_picture: Option<CFRetained<CVImageBuffer>>,
    /// The latest time a picture was encoded at: times only grow.
    pub(super) last_us: u64,
    failures: u32,
}

// SAFETY: the session, its output block and the picture are CoreFoundation
// and block objects with atomic reference counts; this app only uses them
// under the encoder's mutex, on the capture's queue.
unsafe impl Send for Encoder {}

impl Encoder {
    pub(super) fn new(config: CaptureConfig) -> Self {
        Self {
            pacer: FramePacer::new(config.rate.fps),
            config,
            session: None,
            size: (0, 0),
            last_picture: None,
            last_us: 0,
            failures: 0,
        }
    }

    /// Opens a hardware H.264 session of `size` (see the module doc), which
    /// hands its frames to `shared`.
    fn open(&mut self, shared: &Arc<CaptureShared>, size: (usize, usize)) -> bool {
        self.close();
        let (Ok(width), Ok(height)) = (i32::try_from(size.0), i32::try_from(size.1)) else {
            return false;
        };
        // SAFETY: VideoToolbox's constant key, alive for the process.
        let hardware =
            unsafe { kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder };
        let specification = CFDictionary::from_slices(&[hardware], &[CFBoolean::new(true)]);
        let mut session: *mut VTCompressionSession = ptr::null_mut();
        // SAFETY: valid dimensions, codec and specification, no callback
        // (each frame brings its output block), and a valid out-pointer. On
        // success the session comes back retained once, which
        // `CFRetained::from_raw` takes over.
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width,
                height,
                kCMVideoCodecType_H264,
                Some(specification.as_ref()),
                None,
                None,
                None,
                ptr::null_mut(),
                NonNull::from(&mut session),
            )
        };
        let Some(session) = NonNull::new(session).filter(|_| status == 0) else {
            tracing::debug!(status, "screen share: no H.264 encoder session");
            return false;
        };
        // SAFETY: as above.
        let session = unsafe { CFRetained::from_raw(session) };
        // SAFETY: VideoToolbox's constant keys, alive for the process.
        let (real_time, reordering, level, interval, interval_duration) = unsafe {
            (
                kVTCompressionPropertyKey_RealTime,
                kVTCompressionPropertyKey_AllowFrameReordering,
                kVTCompressionPropertyKey_ProfileLevel,
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
            )
        };
        set_property(&session, real_time, CFBoolean::new(true));
        set_property(&session, reordering, CFBoolean::new(false));
        set_property(&session, level, profile_level(self.config.level));
        // Keyframes come on demand only.
        set_property(&session, interval, &CFNumber::new_i32(i32::MAX));
        set_property(&session, interval_duration, &CFNumber::new_i32(0));
        set_rate(&session, self.config.rate);
        let shared = Arc::downgrade(shared);
        let output: OutputBlock = RcBlock::new(
            move |status: i32, _flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer| {
                if let Some(shared) = Weak::upgrade(&shared) {
                    shared.encoded(status, sample);
                }
            },
        );
        self.session = Some((session, output));
        self.size = size;
        true
    }

    /// Ends the session; frames still in it are dropped.
    pub(super) fn close(&mut self) {
        if let Some((session, _output)) = self.session.take() {
            // SAFETY: a valid session, invalidated once before its release.
            unsafe { session.invalidate() };
        }
    }

    pub(super) fn set_rate(&mut self, rate: RateTargets) {
        self.config.rate = rate;
        self.pacer.set_fps(rate.fps);
        if let Some((session, _)) = self.session.as_ref() {
            set_rate(session, rate);
        }
    }

    /// Hands `picture`, captured at `at_us`, to the session, as a keyframe if
    /// asked; VideoToolbox's status.
    fn submit(&self, picture: &CVImageBuffer, at_us: u64, keyframe: bool) -> i32 {
        let Some((session, output)) = self.session.as_ref() else {
            return kVTInvalidSessionErr;
        };
        // SAFETY: VideoToolbox's constant key, alive for the process.
        let force = unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame };
        let properties =
            keyframe.then(|| CFDictionary::from_slices(&[force], &[CFBoolean::new(true)]));
        // SAFETY: a valid session and picture, a valid time, optional frame
        // properties, no info flags wanted, and an output block VideoToolbox
        // copies and keeps while it needs it.
        unsafe {
            session.encode_frame_with_output_handler(
                picture,
                time_of(at_us),
                kCMTimeInvalid,
                properties.as_deref().map(AsRef::as_ref),
                ptr::null_mut(),
                RcBlock::as_ptr(output),
            )
        }
    }

    /// Invalidates the session as the system would, for a test.
    #[cfg(test)]
    pub(super) fn invalidate_session(&self) {
        if let Some((session, _)) = self.session.as_ref() {
            // SAFETY: a valid session; it is invalidated again harmlessly
            // when closed.
            unsafe { session.invalidate() };
        }
    }

    /// Encodes `picture`, captured at `at_us`, as a keyframe if asked. Whether
    /// the encoder took it; a picture not later than the last one is skipped.
    /// A session the system invalidated is opened again.
    pub(super) fn encode(
        &mut self,
        shared: &Arc<CaptureShared>,
        picture: &CVImageBuffer,
        at_us: u64,
        keyframe: bool,
    ) -> Result<bool, CaptureEnd> {
        if at_us <= self.last_us {
            return Ok(false);
        }
        let size = (
            CVPixelBufferGetWidth(picture),
            CVPixelBufferGetHeight(picture),
        );
        if (self.session.is_none() || size != self.size) && !self.open(shared, size) {
            return Err(CaptureEnd::Failed);
        }
        let mut status = self.submit(picture, at_us, keyframe);
        if status == kVTInvalidSessionErr {
            // The session went away -- the Mac slept, the GPU changed: a new
            // one takes the picture, as a keyframe.
            tracing::debug!("screen share: the encoder session was invalidated; opening a new one");
            self.close();
            if !self.open(shared, size) {
                return Err(CaptureEnd::Failed);
            }
            status = self.submit(picture, at_us, true);
            if status == 0 {
                shared.forced_pending.store(true, Ordering::Release);
            }
        } else if status == 0 && keyframe {
            shared.forced_pending.store(true, Ordering::Release);
        }
        if status != 0 {
            self.failures += 1;
            tracing::debug!(status, "screen share: a picture did not encode");
            if self.failures >= MAX_ENCODE_FAILURES {
                return Err(CaptureEnd::Failed);
            }
            return Ok(false);
        }
        self.failures = 0;
        self.last_us = at_us;
        Ok(true)
    }
}

/// `sample`'s H.264 frame as Annex B, with its parameter sets on a keyframe.
pub(super) fn annex_b_frame(sample: &CMSampleBuffer) -> Option<NativeFrame> {
    // SAFETY: reads the data, the format and the time of a valid sample
    // buffer VideoToolbox handed in; each comes back retained.
    let (data, format, time) = unsafe {
        (
            sample.data_buffer()?,
            sample.format_description()?,
            sample.presentation_time_stamp(),
        )
    };
    let avcc = block_bytes(&data)?;
    let keyframe = is_keyframe(sample);
    let (sets, length_size) = parameter_sets(&format)?;
    let lead: Vec<&[u8]> = if keyframe {
        sets.iter().map(Vec::as_slice).collect()
    } else {
        Vec::new()
    };
    let payload = avcc_to_annex_b(&avcc, length_size, &lead).ok()?;
    Some(NativeFrame {
        keyframe,
        timestamp_us: micros(time).max(1),
        capture_unix_us: 0,
        payload,
    })
}

/// The bytes of `block`, copied out.
fn block_bytes(block: &CMBlockBuffer) -> Option<Vec<u8>> {
    // SAFETY: reads the length of a valid block buffer.
    let length = unsafe { block.data_length() };
    let mut bytes = vec![0_u8; length];
    let destination = NonNull::new(bytes.as_mut_ptr())?;
    // SAFETY: copies `length` bytes into a buffer of exactly that length.
    let status = unsafe { block.copy_data_bytes(0, length, destination.cast()) };
    (status == 0).then_some(bytes)
}

/// Whether `sample` is a keyframe: one not marked "not sync".
fn is_keyframe(sample: &CMSampleBuffer) -> bool {
    // SAFETY: CoreMedia's constant key, a CFString alive for the process.
    let key = unsafe { kCMSampleAttachmentKey_NotSync };
    // SAFETY: `key` is a CFString.
    let not_sync = unsafe { first_attachment(sample, key) };
    !not_sync
        .and_then(|value| value.downcast_ref::<CFBoolean>())
        .is_some_and(|value| value.as_bool())
}

/// The H.264 parameter sets of `format`, copied out, and the size of its
/// NAL length prefixes.
fn parameter_sets(format: &CMFormatDescription) -> Option<(Vec<Vec<u8>>, usize)> {
    let mut count = 0_usize;
    let mut length_size: c_int = 0;
    // SAFETY: asks a valid H.264 format description for its count of
    // parameter sets and its prefix size, into valid out-pointers.
    let status = unsafe {
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            format,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut count,
            &raw mut length_size,
        )
    };
    if status != 0 {
        return None;
    }
    let mut sets = Vec::with_capacity(count);
    for index in 0..count {
        let mut pointer: *const u8 = ptr::null();
        let mut size = 0_usize;
        // SAFETY: as above, for the set at `index`, which exists.
        let status = unsafe {
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                format,
                index,
                &raw mut pointer,
                &raw mut size,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != 0 || pointer.is_null() {
            return None;
        }
        // SAFETY: the set is `size` bytes inside `format`, which outlives
        // this copy.
        sets.push(unsafe { slice::from_raw_parts(pointer, size) }.to_vec());
    }
    Some((sets, usize::try_from(length_size).ok()?))
}

//! One capture's `SCStream`, the callbacks it shares with its encoder, and
//! its sound (see the parent module).

use std::{
    ptr::{self, NonNull},
    slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use hub_audio_platform::{FrameAssembler, SystemAudioFrame, SystemAudioSink};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFNumber, CFRetained, CFString};
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMClock, CMSampleBuffer,
    CMTime, kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
};
use objc2_core_video::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use objc2_foundation::{NSError, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamErrorCode, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType,
};
use tokio::sync::oneshot;

use super::super::pcm::{FloatLayout, append_stereo_i16};
use super::super::{
    CaptureConfig, CaptureEnd, CaptureFailure, CaptureSink, FrameVerdict, RateTargets,
    RunningCapture,
};
use super::encoder::{Encoder, annex_b_frame};
use super::{ThreadSafe, failure_of, first_attachment, lock, micros};

/// The sound a capture asks for: what a share's sound is.
const SOUND_SAMPLE_RATE: isize = 48_000;
const SOUND_CHANNELS: isize = 2;

/// What a capture's callbacks share.
pub(super) struct CaptureShared {
    sink: Arc<dyn CaptureSink>,
    /// Set once the capture is stopping: every callback then does nothing.
    stopped: AtomicBool,
    /// The next picture is encoded as a keyframe.
    keyframe_next: AtomicBool,
    encoder: Mutex<Encoder>,
    sound: Mutex<FrameAssembler>,
    /// The capture shares a window: its stream stopping means it closed.
    window: bool,
}

/// Hands the frames the sound's cutter makes to the capture's sink.
struct SoundSink(Arc<dyn CaptureSink>);

impl SystemAudioSink for SoundSink {
    fn frame(&mut self, frame: SystemAudioFrame) -> bool {
        self.0.audio(frame);
        true
    }
}

impl CaptureShared {
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// The capture stopped on its own: the sink hears why, once.
    fn end(&self, end: CaptureEnd) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            self.sink.ended(end);
        }
    }

    /// The system stopped the stream with `error`.
    fn stopped_by_system(&self, error: Option<&NSError>) {
        let end = match error.map(NSError::code) {
            Some(code) if code == SCStreamErrorCode::UserStopped.0 => CaptureEnd::Stopped,
            _ if self.window => CaptureEnd::SourceClosed,
            _ => CaptureEnd::Failed,
        };
        self.end(end);
    }

    /// A picture ScreenCaptureKit delivered.
    fn picture(self: &Arc<Self>, sample: &CMSampleBuffer) {
        if self.stopped() {
            return;
        }
        // SAFETY: ScreenCaptureKit's constant key, an NSString, which is
        // toll-free bridged to CFString.
        let key = ptr::from_ref::<NSString>(unsafe { SCStreamFrameInfoStatus }).cast::<CFString>();
        // SAFETY: `key` is a CFString.
        let status = unsafe { first_attachment(sample, key) }
            .and_then(|value| value.downcast_ref::<CFNumber>())
            .and_then(CFNumber::as_isize)
            .map(SCFrameStatus);
        match status {
            Some(SCFrameStatus::Complete) => {}
            Some(SCFrameStatus::Stopped) => return self.stopped_by_system(None),
            // Nothing new on the screen, or no picture yet.
            _ => return,
        }
        // SAFETY: reads the picture and the time of a valid, complete sample.
        let (Some(picture), time) =
            (unsafe { (sample.image_buffer(), sample.presentation_time_stamp()) })
        else {
            return;
        };
        let at_us = micros(time);
        let mut encoder = lock(&self.encoder);
        encoder.last_picture = Some(picture.clone());
        if !encoder.pacer.admit(at_us) {
            return;
        }
        let keyframe = self.keyframe_next.swap(false, Ordering::AcqRel);
        let encoded = encoder.encode(self, &picture, at_us, keyframe);
        drop(encoder);
        self.after_encode(encoded, keyframe);
    }

    /// Encodes the last picture again, as a keyframe: a viewer waits for
    /// one, and the screen may not change for a while.
    fn encode_last_picture(self: &Arc<Self>) {
        if self.stopped() {
            return;
        }
        let mut encoder = lock(&self.encoder);
        let Some(picture) = encoder.last_picture.clone() else {
            self.keyframe_next.store(true, Ordering::Release);
            return;
        };
        // SAFETY: reads the host clock, which always exists.
        let now = micros(unsafe { CMClock::host_time_clock().time() });
        let at_us = now.max(encoder.last_us + 1);
        let encoded = encoder.encode(self, &picture, at_us, true);
        drop(encoder);
        self.after_encode(encoded, true);
    }

    fn after_encode(&self, encoded: Result<bool, CaptureEnd>, keyframe: bool) {
        match encoded {
            Ok(true) => {}
            // A keyframe that did not go into the encoder is the next one.
            Ok(false) => {
                if keyframe {
                    self.keyframe_next.store(true, Ordering::Release);
                }
            }
            Err(end) => self.end(end),
        }
    }

    /// A frame the encoder made.
    pub(super) fn encoded(&self, status: i32, sample: *mut CMSampleBuffer) {
        if self.stopped() || status != 0 {
            return;
        }
        // SAFETY: VideoToolbox hands a valid sample buffer, or none for a
        // dropped frame, for the duration of this call.
        let Some(sample) = (unsafe { sample.as_ref() }) else {
            return;
        };
        let Some(frame) = annex_b_frame(sample) else {
            return;
        };
        if self.sink.video(frame) == FrameVerdict::KeyframeNext {
            self.keyframe_next.store(true, Ordering::Release);
        }
    }

    /// Sound ScreenCaptureKit delivered: 32-bit float at 48 kHz.
    fn sound(&self, sample: &CMSampleBuffer) {
        if self.stopped() {
            return;
        }
        let Some((pcm, at_us)) = sound_of(sample) else {
            return;
        };
        let mut sink = SoundSink(Arc::clone(&self.sink));
        lock(&self.sound).push(&pcm, at_us, &mut sink);
    }
}

/// The sound of `sample` as 16-bit stereo, and its time; `None` for sound
/// in any other format than the one asked for.
fn sound_of(sample: &CMSampleBuffer) -> Option<(Vec<i16>, u64)> {
    // SAFETY: reads the format and the time of a valid sample buffer.
    let (format, time) = unsafe {
        (
            sample.format_description()?,
            sample.presentation_time_stamp(),
        )
    };
    // SAFETY: an audio sample's format description is an audio one; the
    // description it points into lives as long as `format`, and is copied.
    let description = unsafe {
        CMAudioFormatDescriptionGetStreamBasicDescription(&format)
            .as_ref()
            .copied()
    }?;
    let float = description.mFormatFlags & kAudioFormatFlagIsFloat != 0;
    let planar = description.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0;
    let channels = usize::try_from(description.mChannelsPerFrame).ok()?;
    #[allow(clippy::cast_precision_loss)]
    let rate_matches = (description.mSampleRate - SOUND_SAMPLE_RATE as f64).abs() < 0.5;
    if description.mFormatID != kAudioFormatLinearPCM
        || !float
        || description.mBitsPerChannel != 32
        || !rate_matches
        || channels == 0
    {
        return None;
    }
    let mut needed = 0_usize;
    // SAFETY: asks only for the size of the buffer list, into a valid
    // out-pointer.
    unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            &raw mut needed,
            ptr::null_mut(),
            0,
            None,
            None,
            0,
            ptr::null_mut(),
        )
    };
    let words = needed
        .max(size_of::<AudioBufferList>())
        .div_ceil(size_of::<u64>());
    // Room for the list, aligned as it needs.
    let mut storage = vec![0_u64; words];
    let list = storage.as_mut_ptr().cast::<AudioBufferList>();
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: a buffer list of `needed` bytes, aligned for it, and a valid
    // out-pointer for the block buffer that keeps the samples alive.
    let status = unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            ptr::null_mut(),
            list,
            words * size_of::<u64>(),
            None,
            None,
            kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            &raw mut block,
        )
    };
    // SAFETY: on success the block buffer comes back retained once; it is
    // released when `_samples` drops, after the samples were read.
    let _samples = NonNull::new(block).map(|block| unsafe { CFRetained::from_raw(block) });
    if status != 0 {
        return None;
    }
    // SAFETY: the list was filled in: `mNumberBuffers` buffers follow its
    // head, inside `storage`.
    let buffers: &[AudioBuffer] = unsafe {
        let count = usize::try_from((*list).mNumberBuffers).ok()?;
        slice::from_raw_parts((&raw const (*list).mBuffers).cast::<AudioBuffer>(), count)
    };
    let planes: Vec<&[f32]> = buffers
        .iter()
        .filter(|buffer| !buffer.mData.is_null())
        .map(|buffer| {
            let samples = usize::try_from(buffer.mDataByteSize).unwrap_or(0) / size_of::<f32>();
            // SAFETY: each buffer holds `mDataByteSize` bytes of 32-bit
            // floats, aligned by the flag above, alive while `_samples` is.
            unsafe { slice::from_raw_parts(buffer.mData.cast::<f32>(), samples) }
        })
        .collect();
    let mut pcm = Vec::new();
    if planar {
        append_stereo_i16(FloatLayout::Planar(&planes), &mut pcm);
    } else if let Some(samples) = planes.first() {
        append_stereo_i16(FloatLayout::Interleaved { samples, channels }, &mut pcm);
    }
    Some((pcm, micros(time)))
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class
    // implements no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "HubScreenShareStreamOutput"]
    #[ivars = Arc<CaptureShared>]
    struct StreamOutput;

    // SAFETY: NSObject's protocol, which NSObject implements.
    unsafe impl NSObjectProtocol for StreamOutput {}

    // SAFETY: the selector and argument types are the protocol's, as
    // ScreenCaptureKit declares them; the stream calls it on the capture's
    // queue, with a sample buffer valid for the call.
    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            let shared = self.ivars();
            if kind == SCStreamOutputType::Screen {
                shared.picture(sample);
            } else if kind == SCStreamOutputType::Audio {
                shared.sound(sample);
            }
        }
    }

    // SAFETY: as above; the error is taken as optional, which has the same
    // encoding as the header's non-null one.
    unsafe impl SCStreamDelegate for StreamOutput {
        // The error may be missing, though the header says otherwise.
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: Option<&NSError>) {
            self.ivars().stopped_by_system(error);
        }
    }
);

impl StreamOutput {
    fn new(shared: Arc<CaptureShared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        // SAFETY: NSObject's `init` on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// A running capture (see the module doc).
pub(super) struct MacCapture {
    stream: Retained<SCStream>,
    output: Retained<StreamOutput>,
    queue: DispatchRetained<DispatchQueue>,
    shared: Arc<CaptureShared>,
}

// SAFETY: SCStream is driven from any thread (start, stop and update take
// completion handlers for that reason); the dispatch queue is thread-safe;
// the output object is only called by the stream, on the queue; the shared
// state is `Send + Sync`.
unsafe impl Send for MacCapture {}

/// Whether the stream started, from its start's completion.
pub(super) type Started = oneshot::Receiver<Result<(), CaptureFailure>>;

impl MacCapture {
    /// Sets up and starts a stream of `filter` at `config`; it runs once
    /// the answer says so.
    pub(super) fn start(
        filter: &SCContentFilter,
        config: CaptureConfig,
        sink: Arc<dyn CaptureSink>,
        window: bool,
    ) -> Result<(Self, Started), CaptureFailure> {
        let shared = Arc::new(CaptureShared {
            sink,
            stopped: AtomicBool::new(false),
            keyframe_next: AtomicBool::new(false),
            encoder: Mutex::new(Encoder::new(config)),
            sound: Mutex::new(FrameAssembler::default()),
            window,
        });
        // SAFETY: a new configuration object, set up before any stream uses
        // it.
        let configuration = unsafe {
            let configuration = SCStreamConfiguration::new();
            configuration.setWidth(usize::from(config.width));
            configuration.setHeight(usize::from(config.height));
            configuration.setMinimumFrameInterval(CMTime::new(1, i32::from(config.capture_fps)));
            configuration.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            configuration.setShowsCursor(true);
            configuration.setScalesToFit(true);
            configuration.setPreservesAspectRatio(true);
            configuration.setCapturesAudio(config.sound);
            if config.sound {
                configuration.setSampleRate(SOUND_SAMPLE_RATE);
                configuration.setChannelCount(SOUND_CHANNELS);
                configuration.setExcludesCurrentProcessAudio(true);
            }
            configuration
        };
        let output = StreamOutput::new(Arc::clone(&shared));
        let queue = DispatchQueue::new(
            "computer.iroh.hub.screen-capture",
            DispatchQueueAttr::SERIAL,
        );
        // SAFETY: a valid filter and configuration; the output object is the
        // delegate, which the capture keeps alive while the stream runs.
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                filter,
                &configuration,
                Some(ProtocolObject::from_ref(&*output)),
            )
        };
        let mut kinds = vec![SCStreamOutputType::Screen];
        if config.sound {
            kinds.push(SCStreamOutputType::Audio);
        }
        for kind in kinds {
            // SAFETY: the output object implements SCStreamOutput and lives
            // as long as the stream may call it; the queue is serial.
            unsafe {
                stream.addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    kind,
                    Some(&queue),
                )
            }
            .map_err(|_| CaptureFailure::Failed)?;
        }
        let (reply, started) = oneshot::channel();
        let reply = Mutex::new(Some(reply));
        let done = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: the completion's error is valid for the call, or none.
            let result = match unsafe { error.as_ref() } {
                None => Ok(()),
                Some(error) => Err(failure_of(error)),
            };
            if let Some(reply) = lock(&reply).take() {
                let _ = reply.send(result);
            }
        });
        // SAFETY: starting a set-up stream; the completion block is copied
        // and kept by ScreenCaptureKit until it was called.
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
        let capture = Self {
            stream,
            output,
            queue,
            shared,
        };
        Ok((capture, started))
    }
}

impl RunningCapture for MacCapture {
    fn set_rate(&self, rate: RateTargets) {
        let shared = Arc::clone(&self.shared);
        self.queue
            .exec_async(move || lock(&shared.encoder).set_rate(rate));
    }

    fn request_keyframe(&self) {
        let shared = Arc::clone(&self.shared);
        self.queue.exec_async(move || shared.encode_last_picture());
    }
}

impl Drop for MacCapture {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        // The stream may still call the output object until it stopped: the
        // stop's completion holds both, and releases them after the call.
        // Retain and release are thread-safe.
        let held = Mutex::new(Some(ThreadSafe((self.stream.clone(), self.output.clone()))));
        let done = RcBlock::new(move |_error: *mut NSError| {
            drop(lock(&held).take());
        });
        // SAFETY: stopping a stream, from any thread; a stream that stopped
        // already answers with an error, which is ignored.
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        // After every callback already queued, which see the capture stopped.
        let shared = Arc::clone(&self.shared);
        self.queue.exec_async(move || {
            let mut encoder = lock(&shared.encoder);
            encoder.close();
            encoder.last_picture = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use objc2::ProtocolType;
    use objc2_core_video::{CVPixelBuffer, CVPixelBufferCreate};
    use objc2_foundation::NSObject as Stand;
    use objc2_screen_capture_kit::SCStreamErrorDomain;

    use super::super::super::NativeFrame;
    use super::super::super::plan::AvcLevel;
    use super::*;

    /// A sink that keeps what the capture hands on, and answers frames with
    /// `verdict`.
    struct Recorder {
        frames: Mutex<mpsc::Sender<NativeFrame>>,
        ends: Mutex<Vec<CaptureEnd>>,
        verdict: FrameVerdict,
    }

    impl CaptureSink for Recorder {
        fn video(&self, frame: NativeFrame) -> FrameVerdict {
            let _ = lock(&self.frames).send(frame);
            self.verdict
        }

        fn audio(&self, _frame: SystemAudioFrame) {}

        fn ended(&self, end: CaptureEnd) {
            lock(&self.ends).push(end);
        }
    }

    fn recorder(verdict: FrameVerdict) -> (Arc<Recorder>, mpsc::Receiver<NativeFrame>) {
        let (frames, received) = mpsc::channel();
        let recorder = Arc::new(Recorder {
            frames: Mutex::new(frames),
            ends: Mutex::new(Vec::new()),
            verdict,
        });
        (recorder, received)
    }

    fn shared(sink: Arc<dyn CaptureSink>, window: bool) -> Arc<CaptureShared> {
        let config = CaptureConfig {
            width: 640,
            height: 360,
            capture_fps: 30,
            rate: RateTargets {
                bitrate_bps: 1_000_000,
                fps: 30,
            },
            level: AvcLevel::L3_0,
            sound: false,
        };
        Arc::new(CaptureShared {
            sink,
            stopped: AtomicBool::new(false),
            keyframe_next: AtomicBool::new(false),
            encoder: Mutex::new(Encoder::new(config)),
            sound: Mutex::new(FrameAssembler::default()),
            window,
        })
    }

    /// A 640 x 360 picture in the capture's format.
    fn picture() -> CFRetained<CVPixelBuffer> {
        let mut out: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: a valid size and format, no attributes, and a valid
        // out-pointer; the buffer comes back retained once.
        let status = unsafe {
            CVPixelBufferCreate(
                None,
                640,
                360,
                kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                None,
                NonNull::from(&mut out),
            )
        };
        assert_eq!(status, 0);
        // SAFETY: as above.
        unsafe { CFRetained::from_raw(NonNull::new(out).expect("a picture")) }
    }

    /// The NAL unit types of an Annex B frame, in order.
    fn nal_types(annex_b: &[u8]) -> Vec<u8> {
        annex_b
            .windows(5)
            .filter(|window| window[..4] == [0, 0, 0, 1])
            .map(|window| window[4] & 0x1f)
            .collect()
    }

    fn next(received: &mpsc::Receiver<NativeFrame>) -> NativeFrame {
        received
            .recv_timeout(Duration::from_secs(10))
            .expect("the encoder handed on a frame")
    }

    #[test]
    fn video_toolbox_encodes_annex_b_with_parameter_sets_on_every_keyframe() {
        let (sink, received) = recorder(FrameVerdict::Taken);
        let shared = shared(sink, false);
        let picture = picture();

        let first = lock(&shared.encoder).encode(&shared, &picture, 1_000_000, true);
        assert_eq!(first, Ok(true));
        let keyframe = next(&received);
        assert!(keyframe.keyframe);
        assert_eq!(keyframe.timestamp_us, 1_000_000);
        let units = nal_types(&keyframe.payload);
        assert_eq!(units[..2], [7, 8], "SPS and PPS lead: {units:?}");
        assert!(units.contains(&5), "an IDR slice: {units:?}");
        // The SPS says High (profile 100) at the level asked for (3.0).
        assert_eq!(keyframe.payload[4] & 0x1f, 7);
        assert_eq!((keyframe.payload[5], keyframe.payload[7]), (100, 30));

        let second = lock(&shared.encoder).encode(&shared, &picture, 1_033_333, false);
        assert_eq!(second, Ok(true));
        let delta = next(&received);
        assert!(!delta.keyframe);
        assert!(!nal_types(&delta.payload).contains(&7));

        // A picture not later than the last one is no new picture.
        let stale = lock(&shared.encoder).encode(&shared, &picture, 1_033_333, false);
        assert_eq!(stale, Ok(false));

        // A keyframe request encodes the last picture again.
        lock(&shared.encoder).last_picture = Some(picture.clone());
        shared.encode_last_picture();
        let again = next(&received);
        assert!(again.keyframe);
        assert_eq!(nal_types(&again.payload)[..2], [7, 8]);
        assert!(again.timestamp_us > 1_033_333);
        lock(&shared.encoder).close();
    }

    #[test]
    fn a_frame_the_share_turned_back_makes_the_next_picture_a_keyframe() {
        let (sink, received) = recorder(FrameVerdict::KeyframeNext);
        let shared = shared(sink, false);
        let picture = picture();
        let encoded = lock(&shared.encoder).encode(&shared, &picture, 2_000_000, true);
        assert_eq!(encoded, Ok(true));
        next(&received);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !shared.keyframe_next.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "asked for a keyframe");
            std::thread::sleep(Duration::from_millis(5));
        }
        lock(&shared.encoder).close();
    }

    #[test]
    fn a_stopped_capture_hands_nothing_on() {
        let (sink, received) = recorder(FrameVerdict::Taken);
        let shared = shared(sink, false);
        shared.stopped.store(true, Ordering::Release);
        lock(&shared.encoder).last_picture = Some(picture());
        shared.encode_last_picture();
        assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
    }

    /// A sample buffer of `frames` frames of 32-bit float sound at
    /// `sample_rate`, one plane a channel, as ScreenCaptureKit delivers it:
    /// the left plane holds `left`, the right `right`.
    fn sound_sample(
        frames: usize,
        sample_rate: f64,
        left: f32,
        right: f32,
        at: CMTime,
    ) -> CFRetained<CMSampleBuffer> {
        let description = objc2_core_audio_types::AudioStreamBasicDescription {
            mSampleRate: sample_rate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat
                | kAudioFormatFlagIsNonInterleaved
                | objc2_core_audio_types::kAudioFormatFlagIsPacked,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let mut format: *const objc2_core_media::CMFormatDescription = ptr::null();
        // SAFETY: a valid description, no layout, cookie or extensions, and a
        // valid out-pointer; the format comes back retained once.
        let status = unsafe {
            objc2_core_media::CMAudioFormatDescriptionCreate(
                None,
                NonNull::from(&description),
                0,
                ptr::null(),
                0,
                ptr::null(),
                None,
                NonNull::from(&mut format),
            )
        };
        assert_eq!(status, 0);
        // SAFETY: as above.
        let format = unsafe { CFRetained::from_raw(NonNull::new(format.cast_mut()).unwrap()) };
        let mut samples = vec![left; frames];
        samples.extend(std::iter::repeat_n(right, frames));
        let length = samples.len() * size_of::<f32>();
        let mut block: *mut CMBlockBuffer = ptr::null_mut();
        // SAFETY: CoreMedia allocates `length` bytes now, and the samples
        // are copied in; the block comes back retained once.
        let block = unsafe {
            let status = CMBlockBuffer::create_with_memory_block(
                None,
                ptr::null_mut(),
                length,
                None,
                ptr::null(),
                0,
                length,
                objc2_core_media::kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            );
            assert_eq!(status, 0);
            let block = CFRetained::from_raw(NonNull::new(block).unwrap());
            let source = NonNull::new(samples.as_mut_ptr()).unwrap().cast();
            assert_eq!(
                CMBlockBuffer::replace_data_bytes(source, &block, 0, length),
                0
            );
            block
        };
        let mut sample: *mut CMSampleBuffer = ptr::null_mut();
        // SAFETY: a filled block of `frames` frames in `format`, constant-size
        // packets so no packet descriptions, and a valid out-pointer.
        let status = unsafe {
            objc2_core_media::CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                None,
                &block,
                &format,
                isize::try_from(frames).unwrap(),
                at,
                ptr::null(),
                NonNull::from(&mut sample),
            )
        };
        assert_eq!(status, 0);
        // SAFETY: as above.
        unsafe { CFRetained::from_raw(NonNull::new(sample).unwrap()) }
    }

    #[test]
    fn screen_capture_kits_planar_float_sound_becomes_interleaved_16_bit_stereo() {
        let at = time_of_micros(2_000_000);
        let sample = sound_sample(480, 48_000.0, 0.5, -0.25, at);
        let (pcm, at_us) = sound_of(&sample).expect("sound in the asked-for format");
        assert_eq!(at_us, 2_000_000);
        assert_eq!(pcm.len(), 960);
        assert!(pcm.chunks(2).all(|frame| frame == [16_384, -8_192]));

        // Sound at another rate than the one asked for is left out.
        let other = sound_sample(441, 44_100.0, 0.5, 0.5, at);
        assert!(sound_of(&other).is_none());
    }

    #[test]
    fn the_capture_cuts_its_sound_into_20_ms_frames_for_the_share() {
        struct Sound(Mutex<Vec<SystemAudioFrame>>);
        impl CaptureSink for Sound {
            fn video(&self, _frame: NativeFrame) -> FrameVerdict {
                FrameVerdict::Taken
            }
            fn audio(&self, frame: SystemAudioFrame) {
                lock(&self.0).push(frame);
            }
            fn ended(&self, _end: CaptureEnd) {}
        }
        let sink = Arc::new(Sound(Mutex::new(Vec::new())));
        let shared = shared(Arc::clone(&sink) as Arc<dyn CaptureSink>, false);
        // Two 10 ms buffers make one 20 ms frame at the first one's time.
        shared.sound(&sound_sample(
            480,
            48_000.0,
            0.5,
            0.5,
            time_of_micros(5_000_000),
        ));
        shared.sound(&sound_sample(
            480,
            48_000.0,
            0.5,
            0.5,
            time_of_micros(5_010_000),
        ));
        let frames = lock(&sink.0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].capture_timestamp_us(), 5_000_000);
        assert_eq!(frames[0].pcm().len(), 1_920);
    }

    fn time_of_micros(micros: i64) -> CMTime {
        // SAFETY: CMTimeMake builds a plain value.
        unsafe { CMTime::new(micros, 1_000_000) }
    }

    fn stream_error(code: SCStreamErrorCode) -> Retained<NSError> {
        // SAFETY: ScreenCaptureKit's constant error domain, alive for the
        // process; no user info.
        unsafe { NSError::errorWithDomain_code_userInfo(SCStreamErrorDomain, code.0, None) }
    }

    /// Tells `output` the stream stopped with `error`, as ScreenCaptureKit
    /// does.
    fn stop(output: &StreamOutput, error: &NSError) {
        let stream = Stand::new();
        // SAFETY: the delegate's selector, with an error valid for the call;
        // the output reads no stream, so a plain object stands in for it.
        let () = unsafe { msg_send![output, stream: &*stream, didStopWithError: error] };
    }

    #[test]
    fn the_stream_output_conforms_and_says_why_the_stream_stopped_once() {
        // The system's "Stop sharing" is the person's own stop.
        let (sink, _received) = recorder(FrameVerdict::Taken);
        let output = StreamOutput::new(shared(Arc::clone(&sink) as Arc<dyn CaptureSink>, false));
        for protocol in [
            <dyn SCStreamOutput>::protocol(),
            <dyn SCStreamDelegate>::protocol(),
        ] {
            let protocol = protocol.expect("ScreenCaptureKit's protocol");
            assert!(output.conformsToProtocol(protocol));
        }
        stop(&output, &stream_error(SCStreamErrorCode::UserStopped));
        stop(&output, &stream_error(SCStreamErrorCode::InternalError));
        assert_eq!(*lock(&sink.ends), [CaptureEnd::Stopped]);

        // A window's stream that stops on its own: the window closed.
        let (sink, _received) = recorder(FrameVerdict::Taken);
        let output = StreamOutput::new(shared(Arc::clone(&sink) as Arc<dyn CaptureSink>, true));
        stop(
            &output,
            &stream_error(SCStreamErrorCode::FailedApplicationConnectionInterrupted),
        );
        assert_eq!(*lock(&sink.ends), [CaptureEnd::SourceClosed]);

        // A display's: the capture failed.
        let (sink, _received) = recorder(FrameVerdict::Taken);
        let output = StreamOutput::new(shared(Arc::clone(&sink) as Arc<dyn CaptureSink>, false));
        stop(
            &output,
            &stream_error(SCStreamErrorCode::SystemStoppedStream),
        );
        assert_eq!(*lock(&sink.ends), [CaptureEnd::Failed]);
    }
}

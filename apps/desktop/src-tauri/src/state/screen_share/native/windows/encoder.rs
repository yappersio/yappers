//! Media Foundation's H.264 encoder for the native capture on Windows: the
//! same stream the page's WebCodecs encoder makes
//! (`src/features/screenShare/screenSharePresets.ts`, `plan.rs`):
//!
//! - High profile at the plan's level, the plan's size and frame rate;
//! - the rate control the content wants ([`rate_control`]): constant bitrate
//!   with a short buffer for motion, so a keyframe never bursts past a
//!   quarter second of bitrate; peak-constrained variable bitrate (at most
//!   1.6 times the target) with a quantizer ceiling for sharp text, so text
//!   never blurs; low latency, no B-frames, no periodic keyframes (the GOP is
//!   as long as the encoder allows): a keyframe only on demand;
//! - BT.709 at studio range signalled in the stream ([`COLOR`]), as the
//!   converter makes it, so no decoder guesses another matrix;
//! - Annex B, with the parameter sets in front of every keyframe, so a viewer
//!   who joins needs nothing else.
//!
//! The hardware encoder comes first (the GPU vendor's MFT, asynchronous);
//! where there is none, or it does not take this stream, the software one
//! (Microsoft's, synchronous). A hardware encoder that is Direct3D 11 aware
//! takes the converted pictures as textures on the capture's device (a DXGI
//! device manager), so nothing is read back or uploaded again; the software
//! one takes them from memory. After each input the hardware encoder's
//! output is waited for a moment ([`OUTPUT_WAIT`]), so a frame leaves in the
//! step it was captured in rather than the next.
//!
//! The encoders are tried in order ([`ladder_after`]): a hardware encoder of
//! the capture's GPU fed its textures, a hardware encoder of any GPU fed
//! memory, the software one. One that fails, at the start or mid-stream,
//! gives way to the next, whose first frame is a keyframe: an error event
//! (`MEError`, or an event with a failed status) is a failure, and so is an
//! encoder that asks for no input within [`INPUT_WAIT`], so a stuck one never
//! holds the capture's thread.

use windows::{
    Win32::{
        Media::MediaFoundation::{
            CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMaxBitRate,
            CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
            CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
            CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVEncVideoMaxQP, CODECAPI_AVEncVideoMinQP,
            CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer, IMFActivate, IMFDXGIDeviceManager,
            IMFMediaEventGenerator, IMFSample, IMFTransform, MEError, METransformHaveOutput,
            METransformNeedInput, MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT,
            MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT, MF_MT_AVG_BITRATE,
            MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
            MF_MT_MAX_KEYFRAME_SPACING, MF_MT_MPEG2_LEVEL, MF_MT_MPEG2_PROFILE,
            MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
            MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_SA_D3D11_AWARE,
            MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFCreateAttributes, MFCreateDXGIDeviceManager,
            MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
            MFMediaType_Video, MFNominalRange_16_235, MFSTARTUP_LITE, MFSampleExtension_CleanPoint,
            MFShutdown, MFStartup, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID,
            MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
            MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
            MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER,
            MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO,
            MFTEnum2, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
            MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
            MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_CBR,
            eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncH264VProfile_High,
        },
        System::{Com::CoTaskMemFree, Variant::VARIANT},
    },
    core::{GUID, Interface},
};

use std::time::{Duration, Instant};

use windows::{
    Win32::Foundation::{E_FAIL, E_INVALIDARG},
    core::HRESULT,
};

use hub_app::ShareBestFor;

use super::super::{CaptureConfig, NativeFrame, RateTargets, plan::AvcLevel};
use super::capture::Encode;
use super::gpu::{Gpu, Nv12};
use windows::Win32::{
    Foundation::LUID,
    Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D},
};

/// How long the asynchronous encoder may take to ask for the next input.
pub(crate) const INPUT_WAIT: Duration = Duration::from_millis(500);
/// How long the asynchronous encoder's output is waited for after an input;
/// one that takes longer hands it over at the next step.
pub(crate) const OUTPUT_WAIT: Duration = Duration::from_millis(6);

/// What [`drive_events`] waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Until {
    /// A request for input; none within the wait is a failure.
    Input,
    /// One output; none within the wait is no failure.
    Output,
    /// Nothing: the pending events only.
    Pending,
}

/// One event of the asynchronous (hardware) encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MftEvent {
    NeedInput,
    HaveOutput,
    /// `MEError`, or any event whose status failed.
    Failed(HRESULT),
    Other,
}

/// Where the asynchronous encoder's events come from (the encoder itself; a
/// fake in the tests).
pub(crate) trait MftEvents {
    /// The next pending event, without waiting; `None` when there is none.
    fn poll(&self) -> windows::core::Result<Option<MftEvent>>;
}

impl MftEvents for IMFMediaEventGenerator {
    fn poll(&self) -> windows::core::Result<Option<MftEvent>> {
        // SAFETY: reads an event of this encoder without waiting.
        let event = match unsafe { self.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(event) => event,
            Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(None),
            Err(error) => return Err(error),
        };
        // SAFETY: reads the type and the status of that event.
        let (kind, status) = unsafe { (event.GetType()?, event.GetStatus()?) };
        Ok(Some(if status.is_err() {
            MftEvent::Failed(status)
        } else if kind == MEError.0 as u32 {
            MftEvent::Failed(E_FAIL)
        } else if kind == METransformNeedInput.0 as u32 {
            MftEvent::NeedInput
        } else if kind == METransformHaveOutput.0 as u32 {
            MftEvent::HaveOutput
        } else {
            MftEvent::Other
        }))
    }
}

/// Handles the asynchronous encoder's events until what `until` names (see
/// [`Until`]), waiting at most `wait`. `wanted` counts the inputs asked for;
/// `have_output` takes an output. A failed event is an error.
pub(crate) fn drive_events(
    events: &dyn MftEvents,
    wanted: &mut u32,
    until: Until,
    wait: Duration,
    mut have_output: impl FnMut() -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    let deadline = Instant::now() + wait;
    loop {
        if until == Until::Input && *wanted > 0 {
            return Ok(());
        }
        match events.poll()? {
            Some(MftEvent::NeedInput) => *wanted += 1,
            Some(MftEvent::HaveOutput) => {
                have_output()?;
                if until == Until::Output {
                    return Ok(());
                }
            }
            Some(MftEvent::Failed(code)) => return Err(windows::core::Error::from_hresult(code)),
            Some(MftEvent::Other) => {}
            None if until == Until::Pending => return Ok(()),
            None if Instant::now() >= deadline => {
                return match until {
                    Until::Input => Err(windows::core::Error::new(
                        E_FAIL,
                        "the hardware encoder asked for no input",
                    )),
                    _ => Ok(()),
                };
            }
            None => std::thread::sleep(Duration::from_micros(250)),
        }
    }
}

/// GOP lengths to ask for, longest first: keyframes only on demand. An
/// encoder that refuses one (some cap the value) is asked for the next.
const LONG_GOPS: [u32; 3] = [u32::MAX, i32::MAX as u32, 1 << 20];

/// Media Foundation's level number of `level` (`eAVEncH264VLevel`).
pub(crate) const fn level_number(level: AvcLevel) -> u32 {
    match level {
        AvcLevel::L3_0 => 30,
        AvcLevel::L3_1 => 31,
        AvcLevel::L3_2 => 32,
        AvcLevel::L4_0 => 40,
        AvcLevel::L4_1 => 41,
        AvcLevel::L4_2 => 42,
        AvcLevel::L5_0 => 50,
        AvcLevel::L5_1 => 51,
        AvcLevel::L5_2 => 52,
    }
}

/// Two 32-bit halves in one attribute value, high first (a frame size or a
/// frame rate).
pub(crate) const fn packed(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | low as u64
}

/// The NAL unit types of an Annex B stream, in order.
pub(crate) fn nal_types(stream: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut index = 0;
    while index + 3 <= stream.len() {
        let three = stream[index] == 0 && stream[index + 1] == 0 && stream[index + 2] == 1;
        if three {
            if let Some(header) = stream.get(index + 3) {
                types.push(header & 0x1F);
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    types
}

/// The parameter sets (SPS and PPS NAL units, with their start codes) at the
/// front of an Annex B keyframe; empty when it carries none.
pub(crate) fn parameter_sets(stream: &[u8]) -> Vec<u8> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 <= stream.len() {
        if stream[index] == 0 && stream[index + 1] == 0 && stream[index + 2] == 1 {
            // A four-byte start code begins one byte earlier.
            let start = if index > 0 && stream[index - 1] == 0 {
                index - 1
            } else {
                index
            };
            starts.push((
                start,
                stream.get(index + 3).map_or(0, |header| header & 0x1F),
            ));
            index += 3;
        } else {
            index += 1;
        }
    }
    let mut sets = Vec::new();
    for (position, (start, kind)) in starts.iter().enumerate() {
        if *kind == 7 || *kind == 8 {
            let end = starts.get(position + 1).map_or(stream.len(), |next| next.0);
            sets.extend_from_slice(&stream[*start..end]);
        }
    }
    sets
}

/// `frame` with `sets` in front when it is a keyframe that lacks them.
pub(crate) fn with_parameter_sets(frame: Vec<u8>, keyframe: bool, sets: &[u8]) -> Vec<u8> {
    if !keyframe || sets.is_empty() || nal_types(&frame).contains(&7) {
        return frame;
    }
    let mut whole = Vec::with_capacity(sets.len() + frame.len());
    whole.extend_from_slice(sets);
    whole.extend_from_slice(&frame);
    whole
}

/// Which encoder runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Hardware,
    Software,
}

/// The encoders of `kind` that take NV12 in and make H.264, best first.
///
/// With `adapter`, only the hardware encoders of that GPU (its LUID): the
/// capture's device can be shared only with an encoder on the same GPU (a
/// laptop's discrete GPU's encoder cannot take the integrated GPU's
/// textures).
fn encoders(kind: Kind, adapter: Option<LUID>) -> Vec<IMFActivate> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let flags = match kind {
        Kind::Hardware => MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0),
        Kind::Software => MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0),
    };
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: the enumeration hands back a CoTaskMem array of `count`
    // activation objects, each taken out once and the array freed.
    unsafe {
        let listed = match adapter {
            None => MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(&input),
                Some(&output),
                &mut list,
                &mut count,
            ),
            Some(luid) => {
                let mut attributes = None;
                let made = MFCreateAttributes(&mut attributes, 1).and_then(|()| {
                    let attributes = attributes
                        .as_ref()
                        .ok_or_else(windows::core::Error::empty)?;
                    let mut bytes = [0_u8; 8];
                    bytes[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
                    bytes[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
                    attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &bytes)
                });
                match (made, attributes) {
                    (Ok(()), Some(attributes)) => MFTEnum2(
                        MFT_CATEGORY_VIDEO_ENCODER,
                        flags,
                        Some(&input),
                        Some(&output),
                        &attributes,
                        &mut list,
                        &mut count,
                    ),
                    (Err(error), _) => Err(error),
                    (Ok(()), None) => Err(windows::core::Error::empty()),
                }
            }
        };
        if listed.is_err() || list.is_null() {
            return Vec::new();
        }
        let found = (0..count as usize)
            .filter_map(|index| (*list.add(index)).take())
            .collect();
        CoTaskMemFree(Some(list.cast()));
        found
    }
}

/// A picture for the encoder: in memory, or a texture on the capture's device.
#[derive(Clone, Copy)]
pub(crate) enum Input<'a> {
    Memory(&'a Nv12),
    Texture(&'a ID3D11Texture2D),
}

/// Hands `device` to a Direct3D 11 aware encoder through a DXGI device
/// manager; `None` when it does not take it (it then reads memory).
fn share_device(transform: &IMFTransform, device: &ID3D11Device) -> Option<IMFDXGIDeviceManager> {
    let mut token = 0;
    let mut manager = None;
    // SAFETY: a device manager over a live device, handed to the encoder by
    // its documented message; the encoder keeps its own reference.
    unsafe {
        MFCreateDXGIDeviceManager(&mut token, &mut manager).ok()?;
        let manager = manager?;
        manager.ResetDevice(device, token).ok()?;
        transform
            .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
            .ok()?;
        Some(manager)
    }
}

/// The colour the converter makes, as the stream signals it (its VUI):
/// BT.709 primaries, transfer and matrix, studio range.
pub(crate) const COLOR: [(GUID, u32); 4] = [
    (MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32),
    (MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32),
    (MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32),
    (MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32),
];

/// How much a motion share's encoder may run ahead of its bitrate: a
/// quarter second, so one keyframe never fills the share's lanes.
pub(crate) const MOTION_BUFFER_MS: u32 = 250;
/// A sharp-text share's buffer: a second of its ceiling, so a keyframe of
/// text stays sharp.
pub(crate) const TEXT_BUFFER_MS: u32 = 1_000;
/// The coarsest quantizer a sharp-text share may use: text stays readable;
/// the bitrate goes over the target instead, up to its ceiling.
pub(crate) const TEXT_MAX_QP: u32 = 34;
/// The finest quantizer a sharp-text share spends bits on (libwebrtc's
/// screenshare floor): a still page does not eat the bitrate.
pub(crate) const TEXT_MIN_QP: u32 = 15;

/// The encoder's rate control for one share (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RateControl {
    pub(crate) mode: i32,
    pub(crate) mean_bps: u32,
    pub(crate) max_bps: u32,
    /// The buffer (VBV) in bits.
    pub(crate) buffer_bits: u32,
    /// Quantizer bounds; `None` leaves the encoder's.
    pub(crate) qp: Option<(u32, u32)>,
}

/// The rate control of a share of `best_for` content at `rate`.
pub(crate) fn rate_control(best_for: ShareBestFor, rate: RateTargets) -> RateControl {
    let bits_in = |bps: u32, ms: u32| {
        u32::try_from(u64::from(bps) * u64::from(ms) / 1_000).unwrap_or(u32::MAX)
    };
    match best_for {
        ShareBestFor::Motion => RateControl {
            mode: eAVEncCommonRateControlMode_CBR.0,
            mean_bps: rate.bitrate_bps,
            max_bps: rate.bitrate_bps,
            buffer_bits: bits_in(rate.bitrate_bps, MOTION_BUFFER_MS),
            qp: None,
        },
        ShareBestFor::Text => RateControl {
            mode: eAVEncCommonRateControlMode_PeakConstrainedVBR.0,
            mean_bps: rate.bitrate_bps,
            max_bps: rate.ceiling_bps(),
            buffer_bits: bits_in(rate.ceiling_bps(), TEXT_BUFFER_MS),
            qp: Some((TEXT_MIN_QP, TEXT_MAX_QP)),
        },
    }
}

/// Sets `control` on `codec`; each value best effort (an encoder without one
/// keeps its default).
fn apply_rate(codec: &ICodecAPI, control: RateControl, with_mode: bool) {
    if with_mode {
        let _ = set_u32(
            codec,
            &CODECAPI_AVEncCommonRateControlMode,
            control.mode as u32,
        );
    }
    let _ = set_u32(codec, &CODECAPI_AVEncCommonMeanBitRate, control.mean_bps);
    let _ = set_u32(codec, &CODECAPI_AVEncCommonMaxBitRate, control.max_bps);
    let _ = set_u32(codec, &CODECAPI_AVEncCommonBufferSize, control.buffer_bits);
    if let Some((min, max)) = control.qp {
        let _ = set_u32(codec, &CODECAPI_AVEncVideoMinQP, min);
        let _ = set_u32(codec, &CODECAPI_AVEncVideoMaxQP, max);
    }
}

fn set_u32(codec: &ICodecAPI, api: &GUID, value: u32) -> windows::core::Result<()> {
    let value = VARIANT::from(value);
    // SAFETY: a codec property and a VARIANT that outlives the call.
    unsafe { codec.SetValue(api, &value) }
}

/// One running Media Foundation encoder.
struct Mft {
    kind: Kind,
    /// Its activation object, shut down with it: a hardware encoder's session
    /// is let go only then.
    activate: IMFActivate,
    transform: IMFTransform,
    codec: Option<ICodecAPI>,
    /// The hardware encoder's events; `None` for the synchronous one.
    events: Option<IMFMediaEventGenerator>,
    /// Inputs the asynchronous encoder asked for and has not had yet.
    wanted: u32,
    /// The capture's device, shared with a Direct3D 11 aware encoder: it
    /// takes textures.
    manager: Option<IMFDXGIDeviceManager>,
    provides_samples: bool,
    output_size: u32,
    frame_us: u64,
}

impl Mft {
    /// The encoder of `activate`, set up for `config`; an encoder that does
    /// not take the stream is shut down, which lets a hardware session go.
    fn new(
        kind: Kind,
        activate: &IMFActivate,
        config: CaptureConfig,
        device: Option<&ID3D11Device>,
    ) -> windows::core::Result<Self> {
        let made = Self::set_up(kind, activate, config, device);
        if made.is_err() {
            // SAFETY: lets go of an encoder this call activated.
            let _ = unsafe { activate.ShutdownObject() };
        }
        made
    }

    fn set_up(
        kind: Kind,
        activate: &IMFActivate,
        config: CaptureConfig,
        device: Option<&ID3D11Device>,
    ) -> windows::core::Result<Self> {
        // SAFETY: Media Foundation calls on objects this function owns.
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let (events, manager) = match kind {
                Kind::Hardware => {
                    let attributes = transform.GetAttributes()?;
                    attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    let aware = attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) != 0;
                    let manager = device
                        .filter(|_| aware)
                        .and_then(|device| share_device(&transform, device));
                    (Some(transform.cast::<IMFMediaEventGenerator>()?), manager)
                }
                Kind::Software => (None, None),
            };
            let codec = transform.cast::<ICodecAPI>().ok();
            let (width, height) = (u32::from(config.width), u32::from(config.height));
            let fps = u32::from(config.capture_fps);

            // The rate control and the GOP before the media types: encoders read
            // them when the types are set.
            if let Some(codec) = codec.as_ref() {
                // Each is best effort: an encoder without one keeps its default.
                let _ = set_u32(codec, &CODECAPI_AVLowLatencyMode, 1);
                apply_rate(codec, rate_control(config.best_for, config.rate), true);
                let _ = set_u32(codec, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
                for gop in LONG_GOPS {
                    if set_u32(codec, &CODECAPI_AVEncMPVGOPSize, gop).is_ok() {
                        break;
                    }
                }
            }

            let output = MFCreateMediaType()?;
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, config.rate.bitrate_bps)?;
            output.SetUINT64(&MF_MT_FRAME_SIZE, packed(width, height))?;
            output.SetUINT64(&MF_MT_FRAME_RATE, packed(fps, 1))?;
            output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, packed(1, 1))?;
            output.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            output.SetUINT32(&MF_MT_MPEG2_LEVEL, level_number(config.level))?;
            for (key, value) in COLOR {
                output.SetUINT32(&key, value)?;
            }
            // No periodic keyframes; an encoder without the attribute ignores it.
            let _ = output.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, LONG_GOPS[1]);
            transform.SetOutputType(0, &output, 0)?;

            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            input.SetUINT64(&MF_MT_FRAME_SIZE, packed(width, height))?;
            input.SetUINT64(&MF_MT_FRAME_RATE, packed(fps, 1))?;
            input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, packed(1, 1))?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            for (key, value) in COLOR {
                input.SetUINT32(&key, value)?;
            }
            transform.SetInputType(0, &input, 0)?;

            let info = transform.GetOutputStreamInfo(0)?;
            transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                kind,
                activate: activate.clone(),
                transform,
                codec,
                events,
                wanted: 0,
                manager,
                provides_samples: info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0,
                output_size: info
                    .cbSize
                    .max(u32::from(config.width) * u32::from(config.height)),
                frame_us: 1_000_000 / u64::from(config.capture_fps.max(1)),
            })
        }
    }

    fn set_rate(&self, best_for: ShareBestFor, rate: RateTargets) {
        if let Some(codec) = self.codec.as_ref() {
            // The mode is fixed once streaming: only the amounts move.
            apply_rate(codec, rate_control(best_for, rate), false);
        }
    }

    /// A memory sample of `picture` at `timestamp_us`. A picture past what one Media Foundation
    /// buffer holds (`u32` bytes) is refused rather than copied into a shorter buffer.
    fn sample(&self, picture: &Nv12, timestamp_us: u64) -> windows::core::Result<IMFSample> {
        let length = u32::try_from(picture.data.len())
            .map_err(|_| windows::core::Error::from(E_INVALIDARG))?;
        // SAFETY: a buffer of `length` bytes, exactly `picture.data.len()`, written only while
        // locked.
        unsafe {
            let buffer = MFCreateMemoryBuffer(length)?;
            let mut bytes = std::ptr::null_mut();
            buffer.Lock(&mut bytes, None, None)?;
            std::ptr::copy_nonoverlapping(picture.data.as_ptr(), bytes, picture.data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            // Media Foundation counts in 100 ns.
            sample.SetSampleTime(i64::try_from(timestamp_us * 10).unwrap_or(i64::MAX))?;
            sample.SetSampleDuration(i64::try_from(self.frame_us * 10).unwrap_or(i64::MAX))?;
            Ok(sample)
        }
    }

    /// Which rung of [`ladder_after`] this encoder is.
    fn choice(&self) -> Choice {
        match (self.kind, self.manager.is_some()) {
            (Kind::Software, _) => Choice::Software,
            (Kind::Hardware, true) => Choice::HardwareTextures,
            (Kind::Hardware, false) => Choice::HardwareMemory,
        }
    }

    /// A sample of the NV12 `texture`, on the device shared with the encoder,
    /// at `timestamp_us`.
    fn texture_sample(
        &self,
        texture: &ID3D11Texture2D,
        timestamp_us: u64,
    ) -> windows::core::Result<IMFSample> {
        // SAFETY: a buffer over a live texture of the shared device, its
        // length the one it reports.
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            let length = buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?;
            buffer.SetCurrentLength(length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(i64::try_from(timestamp_us * 10).unwrap_or(i64::MAX))?;
            sample.SetSampleDuration(i64::try_from(self.frame_us * 10).unwrap_or(i64::MAX))?;
            Ok(sample)
        }
    }

    /// Takes every output ready now.
    fn drain(&mut self, into: &mut Vec<(bool, u64, Vec<u8>)>) -> windows::core::Result<()> {
        loop {
            match self.output()? {
                Some(frame) => into.push(frame),
                None => return Ok(()),
            }
        }
    }

    /// One output: whether it is a keyframe, its time, its bytes; `None`
    /// when the encoder needs more input.
    fn output(&mut self) -> windows::core::Result<Option<(bool, u64, Vec<u8>)>> {
        // SAFETY: an output buffer with a sample this function made (or the
        // encoder's own), released after reading.
        unsafe {
            let provided = if self.provides_samples {
                None
            } else {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(self.output_size)?)?;
                Some(sample)
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(provided),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0;
            let produced = self.transform.ProcessOutput(0, &mut buffers, &mut status);
            let [buffer] = buffers;
            let sample = std::mem::ManuallyDrop::into_inner(buffer.pSample);
            drop(std::mem::ManuallyDrop::into_inner(buffer.pEvents));
            match produced {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // The encoder settled its output type: take it as it is.
                    let kind = self.transform.GetOutputAvailableType(0, 0)?;
                    self.transform.SetOutputType(0, &kind, 0)?;
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
            let Some(sample) = sample else {
                return Ok(None);
            };
            let keyframe = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let time = sample.GetSampleTime().unwrap_or(0).max(0) as u64 / 10;
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut bytes = std::ptr::null_mut();
            let mut length = 0;
            buffer.Lock(&mut bytes, None, Some(&mut length))?;
            // An empty buffer may lock to a null pointer, which a slice may never hold.
            let data = if bytes.is_null() || length == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(bytes, length as usize).to_vec()
            };
            buffer.Unlock()?;
            let keyframe = keyframe || nal_types(&data).contains(&5);
            Ok(Some((keyframe, time, data)))
        }
    }

    /// Encodes `input`; what the encoder hands back now.
    fn encode(
        &mut self,
        input: Input<'_>,
        timestamp_us: u64,
        keyframe: bool,
    ) -> windows::core::Result<Vec<(bool, u64, Vec<u8>)>> {
        if keyframe && let Some(codec) = self.codec.as_ref() {
            let _ = set_u32(codec, &CODECAPI_AVEncVideoForceKeyFrame, 1);
        }
        let sample = match input {
            Input::Memory(picture) => self.sample(picture, timestamp_us)?,
            Input::Texture(texture) => self.texture_sample(texture, timestamp_us)?,
        };
        let mut out = Vec::new();
        match self.events.clone() {
            None => {
                // SAFETY: an input sample this function made.
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
                self.drain(&mut out)?;
            }
            Some(events) => {
                // The hardware encoder says when it takes input and when output is ready.
                let mut wanted = self.wanted;
                drive_events(&events, &mut wanted, Until::Input, INPUT_WAIT, || {
                    if let Some(frame) = self.output()? {
                        out.push(frame);
                    }
                    Ok(())
                })?;
                self.wanted = wanted - 1;
                // SAFETY: as above.
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
                // Its output, if it comes within a moment: the frame leaves
                // this step; then anything else pending.
                let mut wanted = self.wanted;
                for until in [Until::Output, Until::Pending] {
                    drive_events(&events, &mut wanted, until, OUTPUT_WAIT, || {
                        if let Some(frame) = self.output()? {
                            out.push(frame);
                        }
                        Ok(())
                    })?;
                }
                self.wanted = wanted;
            }
        }
        Ok(out)
    }
}

/// Media Foundation started on this thread; stopped when dropped.
struct MediaFoundation;

impl MediaFoundation {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: balanced by MFShutdown in drop.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: balances the startup in `start`.
        let _ = unsafe { MFShutdown() };
    }
}

/// The encoder a native capture feeds: Media Foundation's H.264.
pub(crate) struct MfEncoder {
    config: CaptureConfig,
    /// The capture's device and its GPU, for an encoder that takes textures.
    device: ID3D11Device,
    adapter: Option<LUID>,
    rate: RateTargets,
    mft: Mft,
    /// The parameter sets of the last keyframe that carried them.
    sets: Vec<u8>,
    /// Last, so it stops after the encoder is let go.
    _media: MediaFoundation,
}

/// The encoders a capture tries, in order (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    /// A hardware encoder of the capture's GPU, fed its textures.
    HardwareTextures,
    /// A hardware encoder of any GPU, fed pictures in memory.
    HardwareMemory,
    Software,
}

/// What is tried after `current` failed (`None`: at the start).
pub(crate) const fn ladder_after(current: Option<Choice>) -> &'static [Choice] {
    match current {
        None => &[
            Choice::HardwareTextures,
            Choice::HardwareMemory,
            Choice::Software,
        ],
        Some(Choice::HardwareTextures) => &[Choice::HardwareMemory, Choice::Software],
        Some(Choice::HardwareMemory) => &[Choice::Software],
        Some(Choice::Software) => &[],
    }
}

impl MfEncoder {
    /// Starts Media Foundation on this thread and the best encoder that
    /// takes `config` ([`ladder_after`]).
    pub(crate) fn new(config: CaptureConfig, gpu: &Gpu) -> windows::core::Result<Self> {
        let media = MediaFoundation::start()?;
        let device = gpu.device.clone();
        let adapter = gpu.adapter_luid();
        let mft = Self::first(config, None, &device, adapter)?;
        Ok(Self {
            config,
            rate: config.rate,
            device,
            adapter,
            mft,
            sets: Vec::new(),
            _media: media,
        })
    }

    /// The first encoder after `current` that takes `config`.
    fn first(
        config: CaptureConfig,
        current: Option<Choice>,
        device: &ID3D11Device,
        adapter: Option<LUID>,
    ) -> windows::core::Result<Mft> {
        let mut last = windows::core::Error::empty();
        for choice in ladder_after(current) {
            let made = match choice {
                Choice::HardwareTextures => match adapter {
                    Some(luid) => Self::best(config, Kind::Hardware, Some(luid), Some(device)),
                    None => continue,
                },
                Choice::HardwareMemory => Self::best(config, Kind::Hardware, None, None),
                Choice::Software => Self::best(config, Kind::Software, None, None),
            };
            match made {
                Ok(mft) => return Ok(mft),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    fn best(
        config: CaptureConfig,
        kind: Kind,
        adapter: Option<LUID>,
        device: Option<&ID3D11Device>,
    ) -> windows::core::Result<Mft> {
        let mut last = windows::core::Error::empty();
        for activate in encoders(kind, adapter) {
            // The encoder keeps its activation object and shuts it down when
            // dropped; one that did not take the stream is shut down already.
            match Mft::new(kind, &activate, config, device) {
                Ok(mft) => return Ok(mft),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
}

impl Encode for MfEncoder {
    fn encode(
        &mut self,
        input: Input<'_>,
        timestamp_us: u64,
        keyframe: bool,
    ) -> windows::core::Result<Vec<NativeFrame>> {
        let made = match self.mft.encode(input, timestamp_us, keyframe) {
            Ok(made) => made,
            Err(error) if self.mft.choice() != Choice::Software => {
                let current = self.mft.choice();
                tracing::warn!(%error, ?current, "screen share: the encoder failed, the next one takes over");
                let mut config = self.config;
                config.rate = self.rate;
                self.mft = Self::first(config, Some(current), &self.device, self.adapter)?;
                // Its keyframe carries its own parameter sets.
                self.sets.clear();
                // It reads memory: a texture is not encoded, the capture hands
                // it pictures from the next step on (`takes_textures`).
                match input {
                    Input::Memory(_) => self.mft.encode(input, timestamp_us, true)?,
                    Input::Texture(_) => Vec::new(),
                }
            }
            Err(error) => return Err(error),
        };
        Ok(made
            .into_iter()
            .map(|(keyframe, time, data)| {
                if keyframe {
                    let sets = parameter_sets(&data);
                    if !sets.is_empty() {
                        self.sets = sets;
                    }
                }
                NativeFrame {
                    keyframe,
                    capture_unix_us: 0,
                    timestamp_us: if time == 0 { timestamp_us } else { time },
                    payload: with_parameter_sets(data, keyframe, &self.sets),
                }
            })
            .collect())
    }

    fn set_rate(&mut self, rate: RateTargets) {
        self.rate = rate;
        self.mft.set_rate(self.config.best_for, rate);
    }

    fn hardware(&self) -> bool {
        self.mft.kind == Kind::Hardware
    }

    fn takes_textures(&self) -> bool {
        self.mft.manager.is_some()
    }
}

impl Drop for Mft {
    fn drop(&mut self) {
        // SAFETY: tells the encoder its stream is over, then shuts down the
        // object that made it, which lets a hardware session go.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::VecDeque};

    use super::*;

    /// Events a test lines up; nothing more after them.
    struct FakeEvents(RefCell<VecDeque<MftEvent>>);

    impl FakeEvents {
        fn of(events: &[MftEvent]) -> Self {
            Self(RefCell::new(events.iter().copied().collect()))
        }
    }

    impl MftEvents for FakeEvents {
        fn poll(&self) -> windows::core::Result<Option<MftEvent>> {
            Ok(self.0.borrow_mut().pop_front())
        }
    }

    #[test]
    fn an_error_event_fails_the_wait_for_input_at_once() {
        let events = FakeEvents::of(&[MftEvent::HaveOutput, MftEvent::Failed(E_FAIL)]);
        let mut wanted = 0;
        let mut outputs = 0;
        let started = Instant::now();
        let waited = drive_events(
            &events,
            &mut wanted,
            Until::Input,
            Duration::from_secs(5),
            || {
                outputs += 1;
                Ok(())
            },
        );
        assert!(waited.is_err());
        assert_eq!(outputs, 1);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "no wait for the deadline"
        );
    }

    #[test]
    fn an_encoder_that_asks_for_nothing_fails_after_the_wait() {
        let events = FakeEvents::of(&[]);
        let mut wanted = 0;
        let started = Instant::now();
        let waited = drive_events(
            &events,
            &mut wanted,
            Until::Input,
            Duration::from_millis(30),
            || Ok(()),
        );
        assert!(waited.is_err());
        assert!(started.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn a_request_for_input_ends_the_wait_and_pending_outputs_are_taken() {
        let events = FakeEvents::of(&[MftEvent::Other, MftEvent::NeedInput, MftEvent::HaveOutput]);
        let mut wanted = 0;
        let mut outputs = 0;
        drive_events(&events, &mut wanted, Until::Input, INPUT_WAIT, || {
            outputs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!((wanted, outputs), (1, 0));
        // After the input: everything pending, then no waiting.
        drive_events(&events, &mut wanted, Until::Pending, INPUT_WAIT, || {
            outputs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!((wanted, outputs), (1, 1));
    }

    #[test]
    fn the_output_wait_ends_at_the_first_output_and_a_late_one_is_no_failure() {
        let events = FakeEvents::of(&[
            MftEvent::NeedInput,
            MftEvent::HaveOutput,
            MftEvent::HaveOutput,
        ]);
        let mut wanted = 0;
        let mut outputs = 0;
        drive_events(&events, &mut wanted, Until::Output, OUTPUT_WAIT, || {
            outputs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!((wanted, outputs), (1, 1));
        // The second output is pending, then nothing comes within the wait.
        drive_events(&events, &mut wanted, Until::Output, OUTPUT_WAIT, || {
            outputs += 1;
            Ok(())
        })
        .unwrap();
        let started = Instant::now();
        drive_events(&events, &mut wanted, Until::Output, OUTPUT_WAIT, || {
            outputs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(outputs, 2);
        assert!(started.elapsed() >= OUTPUT_WAIT);
    }

    #[test]
    fn motion_runs_at_a_constant_rate_with_a_short_buffer_and_text_keeps_its_quantizer() {
        let rate = RateTargets {
            bitrate_bps: 7_000_000,
            fps: 60,
        };
        let motion = rate_control(ShareBestFor::Motion, rate);
        assert_eq!(motion.mode, eAVEncCommonRateControlMode_CBR.0);
        assert_eq!((motion.mean_bps, motion.max_bps), (7_000_000, 7_000_000));
        assert_eq!(motion.buffer_bits, 1_750_000);
        assert_eq!(motion.qp, None);
        let text = rate_control(ShareBestFor::Text, rate);
        assert_eq!(text.mode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0);
        assert_eq!(text.max_bps, rate.ceiling_bps());
        assert_eq!(text.buffer_bits, rate.ceiling_bps());
        assert_eq!(text.qp, Some((TEXT_MIN_QP, TEXT_MAX_QP)));
    }

    #[test]
    fn the_stream_signals_the_converters_bt709_studio_range() {
        let value = |key: GUID| {
            COLOR
                .iter()
                .find(|(each, _)| *each == key)
                .map(|(_, value)| *value)
        };
        assert_eq!(
            value(MF_MT_YUV_MATRIX),
            Some(MFVideoTransferMatrix_BT709.0 as u32)
        );
        assert_eq!(
            value(MF_MT_VIDEO_PRIMARIES),
            Some(MFVideoPrimaries_BT709.0 as u32)
        );
        assert_eq!(
            value(MF_MT_TRANSFER_FUNCTION),
            Some(MFVideoTransFunc_709.0 as u32)
        );
        assert_eq!(
            value(MF_MT_VIDEO_NOMINAL_RANGE),
            Some(MFNominalRange_16_235.0 as u32)
        );
    }

    #[test]
    fn a_failed_encoder_gives_way_to_the_next_rung_never_back() {
        assert_eq!(
            ladder_after(None),
            [
                Choice::HardwareTextures,
                Choice::HardwareMemory,
                Choice::Software
            ]
        );
        // A hardware encoder that fails on textures tries memory before software.
        assert_eq!(
            ladder_after(Some(Choice::HardwareTextures)),
            [Choice::HardwareMemory, Choice::Software]
        );
        assert_eq!(
            ladder_after(Some(Choice::HardwareMemory)),
            [Choice::Software]
        );
        assert!(ladder_after(Some(Choice::Software)).is_empty());
    }

    #[test]
    fn the_levels_are_media_foundations_numbers() {
        assert_eq!(level_number(AvcLevel::L3_1), 31);
        assert_eq!(level_number(AvcLevel::L4_2), 42);
        assert_eq!(level_number(AvcLevel::L5_1), 51);
    }

    #[test]
    fn a_size_packs_width_high_and_height_low() {
        assert_eq!(packed(1920, 1080), (1920_u64 << 32) | 1080);
        assert_eq!(packed(60, 1), (60_u64 << 32) | 1);
    }

    const SPS: [u8; 7] = [0, 0, 0, 1, 0x67, 0x64, 0x00];
    const PPS: [u8; 6] = [0, 0, 0, 1, 0x68, 0xEE];
    const IDR: [u8; 6] = [0, 0, 1, 0x65, 0x88, 0x84];
    const DELTA: [u8; 6] = [0, 0, 0, 1, 0x41, 0x9A];

    #[test]
    fn the_nal_types_are_read_after_three_and_four_byte_start_codes() {
        let stream = [&SPS[..], &PPS[..], &IDR[..]].concat();
        assert_eq!(nal_types(&stream), [7, 8, 5]);
        assert_eq!(nal_types(&DELTA), [1]);
    }

    #[test]
    fn the_parameter_sets_are_taken_from_a_keyframe_with_their_start_codes() {
        let stream = [&SPS[..], &PPS[..], &IDR[..]].concat();
        assert_eq!(parameter_sets(&stream), [&SPS[..], &PPS[..]].concat());
        assert!(parameter_sets(&IDR).is_empty());
    }

    #[test]
    fn a_keyframe_without_parameter_sets_gets_the_last_ones_in_front() {
        let sets = [&SPS[..], &PPS[..]].concat();
        assert_eq!(
            with_parameter_sets(IDR.to_vec(), true, &sets),
            [&SPS[..], &PPS[..], &IDR[..]].concat()
        );
        // A keyframe that has them, and a delta frame, stay as they are.
        let whole = [&SPS[..], &PPS[..], &IDR[..]].concat();
        assert_eq!(with_parameter_sets(whole.clone(), true, &sets), whole);
        assert_eq!(
            with_parameter_sets(DELTA.to_vec(), false, &sets),
            DELTA.to_vec()
        );
    }
}

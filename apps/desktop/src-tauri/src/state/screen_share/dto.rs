//! What crosses the bridge for screen sharing (T13, SS3): the requests the
//! webview sends, the settings and state it reads, and the events a share and
//! a watch send it. Shapes are camelCase; a closed value is a snake_case
//! string; a share's generation is a decimal string, since it is a random
//! `u64` that a JS number cannot hold. `src/bridge/screenShareBridge.ts`
//! mirrors and checks every one of them.

use hub_app::{
    CameraEncoding, ControlAvailability, ControlEnd, ControlStatus, DrawPoint, DrawStatus, Drawers,
    DrawnStroke, EncoderTargets, LiveShare, LiveViewer, PeerVolume, RelaySettings,
    ScreenShareState, ShareBestFor, ShareEnd, ShareFrameRate, ShareQuality, ShareResolution,
    ShareSettings, SharerEvent, SharerNotice, StreamInfo, StreamPeer, StreamSettings, StrokeInput,
    TrackKind, VideoDecoders, ViewerNotice, WatchAsk, WatchEnd, WatchStatus,
};
use hub_core::{
    ids::{AccountId, DeviceId},
    video_media::StreamServing,
    wire::AudioCodecProfile,
};
use serde::{Deserialize, Serialize};

use crate::state::{DesktopStateError, device::parse_device_id, encode_id, parse_account_id};

use super::ScreenShareErrorKind;

// -- Closed values --

/// A size preset (`ShareResolution`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionDto {
    /// A camera's main encoding at 640 x 360; not a screen preset.
    P360,
    P720,
    P1080,
    P1440,
    Source,
}

/// The screen's bitrate column: Smooth motion or Sharp text (`ShareBestFor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BestForDto {
    Motion,
    Text,
}

/// A video codec (`AudioCodecProfile`'s two video entries).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodecDto {
    H264Annexb,
    Vp8,
}

impl From<ResolutionDto> for ShareResolution {
    fn from(resolution: ResolutionDto) -> Self {
        match resolution {
            ResolutionDto::P360 => Self::P360,
            ResolutionDto::P720 => Self::P720,
            ResolutionDto::P1080 => Self::P1080,
            ResolutionDto::P1440 => Self::P1440,
            ResolutionDto::Source => Self::Source,
        }
    }
}

impl From<ShareResolution> for ResolutionDto {
    fn from(resolution: ShareResolution) -> Self {
        match resolution {
            ShareResolution::P360 => Self::P360,
            ShareResolution::P720 => Self::P720,
            ShareResolution::P1080 => Self::P1080,
            ShareResolution::P1440 => Self::P1440,
            ShareResolution::Source => Self::Source,
        }
    }
}

impl From<BestForDto> for ShareBestFor {
    fn from(best_for: BestForDto) -> Self {
        match best_for {
            BestForDto::Motion => Self::Motion,
            BestForDto::Text => Self::Text,
        }
    }
}

impl From<ShareBestFor> for BestForDto {
    fn from(best_for: ShareBestFor) -> Self {
        match best_for {
            ShareBestFor::Motion => Self::Motion,
            ShareBestFor::Text => Self::Text,
        }
    }
}

impl From<CodecDto> for AudioCodecProfile {
    fn from(codec: CodecDto) -> Self {
        match codec {
            CodecDto::H264Annexb => Self::H264_ANNEXB,
            CodecDto::Vp8 => Self::VP8,
        }
    }
}

impl From<AudioCodecProfile> for CodecDto {
    /// A stream's codec is a video one, and the two video codecs are these.
    fn from(codec: AudioCodecProfile) -> Self {
        if codec == AudioCodecProfile::H264_ANNEXB {
            Self::H264Annexb
        } else {
            Self::Vp8
        }
    }
}

/// The frame rate presets, as the frame rate a share is asked for.
const FRAME_RATES: [ShareFrameRate; 3] = [
    ShareFrameRate::Fps15,
    ShareFrameRate::Fps30,
    ShareFrameRate::Fps60,
];

const RESOLUTIONS: [ShareResolution; 4] = [
    ShareResolution::P720,
    ShareResolution::P1080,
    ShareResolution::P1440,
    ShareResolution::Source,
];

fn frame_rate_of(fps: u8) -> Result<ShareFrameRate, DesktopStateError> {
    FRAME_RATES
        .into_iter()
        .find(|rate| rate.fps() == fps)
        .ok_or(DesktopStateError::ScreenShare(
            ScreenShareErrorKind::InvalidSettings,
        ))
}

/// A share's generation, as JSON carries it: decimal text.
fn generation_text(generation: u64) -> String {
    generation.to_string()
}

// -- Requests --

/// The Go Live modal's quality: a size preset, a frame rate (15, 30 or 60)
/// and the bitrate column.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShareQualityInput {
    resolution: ResolutionDto,
    frame_rate: u8,
    best_for: BestForDto,
}

impl ShareQualityInput {
    pub(super) fn into_hub(self) -> Result<ShareQuality, DesktopStateError> {
        Ok(ShareQuality {
            resolution: self.resolution.into(),
            frame_rate: frame_rate_of(self.frame_rate)?,
            best_for: self.best_for.into(),
        })
    }
}

/// A publication's track, as a command names it. The hub's `TrackKind` may
/// name a code this build does not know; that never reaches this enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackDto {
    Camera,
    Screen,
}

impl TrackDto {
    /// `track`, when the page can name it.
    pub(super) fn of(track: TrackKind) -> Option<Self> {
        if track.is_camera() {
            Some(Self::Camera)
        } else if track.is_screen() {
            Some(Self::Screen)
        } else {
            None
        }
    }

    pub(super) const fn into_hub(self) -> TrackKind {
        match self {
            Self::Camera => TrackKind::CAMERA,
            Self::Screen => TrackKind::SCREEN,
        }
    }
}

/// What the encoder produces.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StreamSettingsInput {
    codec: CodecDto,
    width: u16,
    height: u16,
    fps: u8,
    audio: bool,
    /// A camera publishes its low encoding beside the main one.
    low: bool,
}

/// One encoder of a share, for the log (test 0.0.1 #47): its WebCodecs
/// codec string and the hardware answer.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncoderEncodingInput {
    id: u8,
    codec_string: String,
    hardware_asked: bool,
    hardware_supported: bool,
}

/// Where a camera's frames are read (MD-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraFramePathDto {
    /// The encode worker's own `MediaStreamTrackProcessor`.
    Worker,
    /// The page's `MediaStreamTrackProcessor`.
    Page,
    /// The `requestVideoFrameCallback` fallback.
    Video,
}

impl CameraFramePathDto {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Page => "page",
            Self::Video => "video",
        }
    }
}

/// The encoders a share runs on and where its camera frames are read, as the
/// page reports them for the log.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncoderReportInput {
    encodings: Vec<EncoderEncodingInput>,
    camera_frames: CameraFramePathDto,
}

impl EncoderReportInput {
    /// Logs each encoding a share goes live on, and the camera frame path.
    pub fn log(&self) {
        for encoding in &self.encodings {
            tracing::info!(
                encoding = encoding.id,
                codec = %encoding.codec_string,
                hardware_asked = encoding.hardware_asked,
                hardware_supported = encoding.hardware_supported,
                "screen share: the page encodes"
            );
        }
        tracing::info!(
            camera_frames = self.camera_frames.as_str(),
            "screen share: camera frames"
        );
    }
}

/// Where a media error the page saw came from (slice M0).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaErrorSourceDto {
    Camera,
    Microphone,
    Screen,
    Encoder,
    Decoder,
}

impl MediaErrorSourceDto {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Screen => "screen",
            Self::Encoder => "encoder",
            Self::Decoder => "decoder",
        }
    }
}

/// One page media error for the lifecycle log: a closed source, the error's
/// DOM name and its numeric code. The message never crosses the bridge: it is
/// page text and may name a device.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaErrorInput {
    source: MediaErrorSourceDto,
    name: String,
    code: Option<String>,
}

impl MediaErrorInput {
    /// The longest a name or a code may be, and no byte outside a short
    /// token: these reach a log line, so they stay a token, never text.
    const TOKEN_BYTES: usize = 64;

    pub(crate) fn validate(&self) -> Result<(), DesktopStateError> {
        let token = |value: &str| {
            !value.is_empty()
                && value.len() <= Self::TOKEN_BYTES
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        };
        if !token(&self.name) || self.code.as_deref().is_some_and(|code| !token(code)) {
            return Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::InvalidMediaReport,
            ));
        }
        Ok(())
    }

    /// Logs the error without page text, keys or content.
    pub(crate) fn log(&self) {
        tracing::info!(
            source = self.source.as_str(),
            name = %self.name,
            code = self.code.as_deref().unwrap_or(""),
            "media: page error"
        );
    }
}

/// What going live, or changing a live share, asks for.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShareSettingsInput {
    quality: ShareQualityInput,
    stream: StreamSettingsInput,
}

impl ShareSettingsInput {
    /// The settings as the share takes them for `track`; the share checks the
    /// sizes.
    pub(super) fn into_hub(self, track: TrackKind) -> Result<ShareSettings, DesktopStateError> {
        Ok(ShareSettings {
            quality: self.quality.into_hub()?,
            stream: StreamSettings {
                codec: self.stream.codec.into(),
                width: self.stream.width,
                height: self.stream.height,
                fps: self.stream.fps,
                audio: self.stream.audio,
                source: track,
                low: self.stream.low,
            },
        })
    }
}

/// A participant device of the call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StreamPeerDto {
    account_id: String,
    device_id: String,
}

impl StreamPeerDto {
    pub(super) fn of(peer: StreamPeer) -> Self {
        Self {
            account_id: encode_id(peer.account_id.as_bytes()),
            device_id: encode_id(peer.device_id.as_bytes()),
        }
    }

    pub(super) fn into_hub(self) -> Result<StreamPeer, DesktopStateError> {
        Ok(StreamPeer {
            account_id: parse_account_id(&self.account_id)?,
            device_id: parse_device_id(&self.device_id)?,
        })
    }
}

/// What a subscription asks for, as the page sends it: the encoding (`null`
/// keeps the place and sends no video), the temporal limit and the tile
/// height.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchWantInput {
    pub(super) encoding: Option<u8>,
    pub(super) max_temporal: u8,
    pub(super) max_height: u16,
}

impl WatchWantInput {
    pub(super) fn into_hub(self, h264_level: u8) -> Result<WatchAsk, DesktopStateError> {
        if self.encoding.is_some_and(|encoding| encoding > 1)
            || self.max_temporal > 2
            || self.max_height > 4_096
        {
            return Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::InvalidSettings,
            ));
        }
        Ok(WatchAsk {
            encoding: self.encoding,
            max_temporal: self.max_temporal,
            max_height: self.max_height,
            h264_level,
        })
    }
}

/// One subscription's decoder numbers in an acknowledgement.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecoderQueueInput {
    pub(super) subscription: u32,
    pub(super) queued: u16,
    pub(super) decoded: u16,
}

/// `screen_share_subscribe`'s answer: the host-made subscription number.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareSubscribedResponse {
    pub(super) subscription: u32,
}

/// The codecs a viewer device decodes.
pub(super) fn decoders_of(codecs: &[CodecDto]) -> VideoDecoders {
    codecs
        .iter()
        .fold(VideoDecoders::NONE, |decoders, codec| match codec {
            CodecDto::H264Annexb => decoders | VideoDecoders::H264_ANNEXB,
            CodecDto::Vp8 => decoders | VideoDecoders::VP8,
        })
}

// -- Settings --

/// One quality the Go Live modal offers, with what it costs.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenSharePresetDto {
    resolution: ResolutionDto,
    frame_rate: u8,
    /// The largest size the preset encodes at, keeping the aspect and never
    /// upscaling.
    max_width: u16,
    max_height: u16,
    /// The bitrate the preset aims for in the Smooth motion column, in bits a
    /// second.
    target_bps: u32,
    /// The bitrate the preset aims for in the Sharp text column.
    sharp_text_bps: u32,
    /// How many viewers this device's upload feeds directly at it.
    direct_viewers: u8,
}

/// How loud the sound of a watched stream plays, apart from every voice.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StreamVolumeDto {
    /// Percent of the sound as sent, `0..=200`.
    gain_percent: u16,
    muted: bool,
}

/// How this device captures the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureDto {
    /// The webview captures and encodes, its guard installed (Windows,
    /// Linux).
    Webview,
    /// Rust captures and encodes (macOS 14 and later, SS8).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Native,
    /// No capture: "Share screen" is hidden.
    None,
}

/// Who chooses what a share shows, which shapes the Go Live modal's cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PickerDto {
    /// The app's own picker lists the screens and windows (Windows' native
    /// capture): Screen or Window, then one listed source.
    List,
    /// The app asks Screen or Window, then the system's picker lists that
    /// kind (macOS' native capture: `SCContentSharingPicker` opens for one
    /// kind of source at a time).
    Kind,
    /// The system's picker asks for everything (the webview's capture).
    System,
}

/// The picker of a device that captures through `capture`.
const fn picker_of(capture: CaptureDto) -> PickerDto {
    if !capture_is_native(capture) {
        PickerDto::System
    } else if cfg!(target_os = "windows") {
        PickerDto::List
    } else {
        PickerDto::Kind
    }
}

/// The screen share settings (`screen_share_settings`).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareSettingsResponse {
    /// "Help relay calls and streams" (Settings > Voice): this device passes streams on
    /// to other viewers. On by default, and kept per device.
    help_relay: bool,
    /// Privacy mode sends everything through relays.
    privacy_mode: bool,
    /// What this device's upload is taken to carry, in bits a second.
    upload_estimate_bps: u64,
    /// How this device captures the screen; `none` hides "Share screen".
    capture: CaptureDto,
    /// Whether this platform captures the system's sound without this app's
    /// own: `false` hides "Include sound".
    stream_audio: bool,
    /// How loud every stream this device watches plays.
    stream_volume: StreamVolumeDto,
    /// Every combination of a size preset and a frame rate, in order.
    presets: Vec<ScreenSharePresetDto>,
    /// The camera's two encodings, main first: the fixed shape the page
    /// encodes at.
    camera_encodings: Vec<CameraEncodingDto>,
    /// Whether the webview may send its camera (a call's camera, and a video
    /// device streamed through Go live) on Windows, Android, Apple platforms,
    /// and on Linux when a video input exists. The frontend still probes frame
    /// capture and the encoder. `false` hides "Camera".
    camera: bool,
    /// Who chooses the source: the Go Live modal's cards follow it.
    picker: PickerDto,
    /// Settings > Voice's switch of the built-in capture (Windows): whether
    /// it is on; `None` where there is none to switch.
    native_capture: Option<bool>,
}

/// Whether `capture` is the native one.
const fn capture_is_native(capture: CaptureDto) -> bool {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        matches!(capture, CaptureDto::Native)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = capture;
        false
    }
}

/// Whether this platform's webview may send a camera: always on Windows,
/// Android and Apple platforms; on Linux only when a video input exists.
fn camera_allowed() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_video_input()
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(
            target_os = "windows",
            target_os = "android",
            target_os = "macos",
            target_os = "ios"
        ))
    }
}

/// Whether Linux lists a video input: a V4L2 node `/dev/videoN` (a camera, or
/// v4l2loopback's virtual one that OBS Virtual Camera uses).
#[cfg(target_os = "linux")]
fn linux_video_input() -> bool {
    std::fs::read_dir("/dev").is_ok_and(|entries| {
        has_video_node(
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned()),
        )
    })
}

/// Whether `names` (the entries of `/dev`) hold a V4L2 video node: `video`
/// followed by its number.
#[cfg(any(target_os = "linux", test))]
fn has_video_node(names: impl IntoIterator<Item = String>) -> bool {
    names.into_iter().any(|name| {
        name.strip_prefix("video").is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
    })
}

/// One camera encoding's fixed shape, from hub-app's own table.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraEncodingDto {
    id: u8,
    width: u16,
    height: u16,
    fps: u8,
    target_bps: u32,
    floor_bps: u32,
}

impl CameraEncodingDto {
    const fn of(encoding: CameraEncoding) -> Self {
        Self {
            id: encoding.id,
            width: encoding.width,
            height: encoding.height,
            fps: encoding.fps,
            target_bps: encoding.bitrate_bps,
            floor_bps: encoding.floor_bps,
        }
    }
}

impl ScreenShareSettingsResponse {
    pub(super) fn new(
        relay: RelaySettings,
        capture: CaptureDto,
        stream_audio: bool,
        stream_volume: PeerVolume,
        native_capture: Option<bool>,
    ) -> Self {
        let presets = RESOLUTIONS
            .into_iter()
            .flat_map(|resolution| {
                FRAME_RATES.into_iter().map(move |frame_rate| {
                    let quality = ShareQuality {
                        resolution,
                        frame_rate,
                        best_for: ShareBestFor::Motion,
                    };
                    let (max_width, max_height) = resolution.size_cap();
                    ScreenSharePresetDto {
                        resolution: resolution.into(),
                        frame_rate: frame_rate.fps(),
                        max_width,
                        max_height,
                        target_bps: quality.target_bps(),
                        sharp_text_bps: quality.sharp_text_bps(),
                        direct_viewers: quality.direct_viewers(relay.upload_estimate_bps),
                    }
                })
            })
            .collect();
        Self {
            help_relay: relay.help_relay,
            privacy_mode: relay.privacy_mode,
            upload_estimate_bps: relay.upload_estimate_bps,
            capture,
            stream_audio,
            stream_volume: StreamVolumeDto {
                gain_percent: stream_volume.gain_percent,
                muted: stream_volume.muted,
            },
            presets,
            camera_encodings: hub_app::camera_encodings()
                .into_iter()
                .map(CameraEncodingDto::of)
                .collect(),
            camera: camera_allowed(),
            picker: picker_of(capture),
            native_capture,
        }
    }
}

// -- State --

/// One encoding of a stream (`EncodingInfo`).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncodingDto {
    id: u8,
    codec: CodecDto,
    width: u16,
    height: u16,
    fps: u8,
    bitrate_kbps: u16,
    temporal_layers: u8,
}

impl EncodingDto {
    fn of(info: &hub_core::video_media::EncodingInfo) -> Self {
        Self {
            id: info.id,
            codec: info.codec.into(),
            width: info.width,
            height: info.height,
            fps: info.fps,
            bitrate_kbps: info.bitrate_kbps,
            temporal_layers: info.temporal_layers,
        }
    }
}

/// The stream a peer announced (`StreamInfo`).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfoDto {
    generation: String,
    sound: bool,
    encodings: Vec<EncodingDto>,
}

impl StreamInfoDto {
    fn of(info: &StreamInfo) -> Self {
        Self {
            generation: generation_text(info.generation),
            sound: info.sound,
            encodings: info
                .encodings
                .as_slice()
                .iter()
                .map(EncodingDto::of)
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ShareQualityDto {
    resolution: ResolutionDto,
    frame_rate: u8,
    best_for: BestForDto,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct StreamSettingsDto {
    codec: CodecDto,
    width: u16,
    height: u16,
    fps: u8,
    audio: bool,
    /// A camera publishes its low encoding beside the main one.
    low: bool,
}

/// One viewer of this device's share, and where the relay tree placed it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct LiveViewerDto {
    peer: StreamPeerDto,
    /// The relaying viewer that feeds it, `null` for this device itself.
    parent: Option<StreamPeerDto>,
    /// Hops from this device.
    depth: u8,
}

impl LiveViewerDto {
    fn of(viewer: &LiveViewer) -> Self {
        Self {
            peer: StreamPeerDto::of(viewer.peer),
            parent: viewer.parent.map(StreamPeerDto::of),
            depth: viewer.depth,
        }
    }
}

/// One publication of this device, as its sharer sees it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct LiveShareDto {
    track: TrackDto,
    generation: String,
    quality: ShareQualityDto,
    stream: StreamSettingsDto,
    viewers: Vec<LiveViewerDto>,
}

impl LiveShareDto {
    fn of(track: TrackKind, live: &LiveShare) -> Option<Self> {
        let ShareSettings { quality, stream } = live.settings;
        Some(Self {
            track: TrackDto::of(track)?,
            generation: generation_text(live.generation),
            quality: ShareQualityDto {
                resolution: quality.resolution.into(),
                frame_rate: quality.frame_rate.fps(),
                best_for: quality.best_for.into(),
            },
            stream: StreamSettingsDto {
                codec: stream.codec.into(),
                width: stream.width,
                height: stream.height,
                fps: stream.fps,
                audio: stream.audio,
                low: stream.low,
            },
            viewers: live.viewers.iter().map(LiveViewerDto::of).collect(),
        })
    }
}

/// One publication this device watches.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct WatchingDto {
    sharer: StreamPeerDto,
    track: TrackDto,
}

/// A peer of the call that announced it is live.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AnnouncedStreamDto {
    sharer: StreamPeerDto,
    track: TrackDto,
    info: StreamInfoDto,
}

impl AnnouncedStreamDto {
    fn of(sharer: StreamPeer, track: TrackKind, info: &StreamInfo) -> Option<Self> {
        Some(Self {
            sharer: StreamPeerDto::of(sharer),
            track: TrackDto::of(track)?,
            info: StreamInfoDto::of(info),
        })
    }
}

/// Screen sharing in this device's call now: the `screen_share_state`
/// answer, and the `screen-share-changed` event's payload.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareStateResponse {
    /// Every publication of this device, by track.
    live: Vec<LiveShareDto>,
    /// Every publication this device watches.
    watching: Vec<WatchingDto>,
    /// The call's peers that announced they are live.
    streams: Vec<AnnouncedStreamDto>,
}

impl ScreenShareStateResponse {
    /// Whether this device publishes a screen now, so the draw overlay has
    /// an owner.
    #[cfg(desktop)]
    pub(crate) fn shares_screen(&self) -> bool {
        self.live.iter().any(|live| live.track == TrackDto::Screen)
    }

    pub(super) fn of(state: &ScreenShareState) -> Self {
        Self {
            live: state
                .live
                .iter()
                .filter_map(|(track, live)| LiveShareDto::of(*track, live))
                .collect(),
            watching: state
                .watching
                .iter()
                .filter_map(|(sharer, track)| {
                    Some(WatchingDto {
                        sharer: StreamPeerDto::of(*sharer),
                        track: TrackDto::of(*track)?,
                    })
                })
                .collect(),
            streams: state
                .streams
                .iter()
                .filter_map(|((sharer, track), info)| AnnouncedStreamDto::of(*sharer, *track, info))
                .collect(),
        }
    }
}

/// One subscription's path, counts and measured bitrate: the stats of M6.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionStatusDto {
    sharer: StreamPeerDto,
    track: TrackDto,
    generation: Option<String>,
    /// The relaying viewer that feeds this device, `null` for the publisher
    /// itself.
    parent: Option<StreamPeerDto>,
    depth: Option<u8>,
    /// `direct`, `relay` or `unknown`, from the link's own reading.
    path: Option<&'static str>,
    parent_rtt_ms: Option<u64>,
    measured_bps: Option<u64>,
    /// The sharer sent a frame newer than the last one this device's page
    /// was handed: the picture is stuck, not still.
    behind: bool,
    totals: WatchTotalsDto,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct WatchTotalsDto {
    received_frames: u64,
    received_bytes: u64,
    skipped_frames: u64,
    late_frames: u64,
    reparents: u32,
    relayed_frames: u64,
    relay_dropped: u64,
    relay_skips: u64,
}

impl SubscriptionStatusDto {
    pub(super) fn of(status: WatchStatus) -> Self {
        let parent = match status.parent {
            Some(hub_app::WatchParent::Relay(relay)) => Some(StreamPeerDto::of(relay)),
            Some(hub_app::WatchParent::Sharer) | None => None,
        };
        let path = status.parent_path.map(|path| match path {
            hub_net::HubTransportPath::Direct => "direct",
            hub_net::HubTransportPath::Relay => "relay",
            hub_net::HubTransportPath::Unknown => "unknown",
        });
        Self {
            sharer: StreamPeerDto::of(status.sharer),
            track: TrackDto::of(status.track).unwrap_or(TrackDto::Screen),
            generation: status.generation.map(generation_text),
            parent,
            depth: status.depth,
            path,
            parent_rtt_ms: status
                .parent_rtt
                .map(|rtt| u64::try_from(rtt.as_millis()).unwrap_or(u64::MAX)),
            measured_bps: status.measured_bps,
            behind: status.behind,
            totals: WatchTotalsDto {
                received_frames: status.totals.received_frames,
                received_bytes: status.totals.received_bytes,
                skipped_frames: status.totals.skipped_frames,
                late_frames: status.totals.late_frames,
                reparents: status.totals.reparents,
                relayed_frames: status.totals.relayed_frames,
                relay_dropped: status.totals.relay_dropped,
                relay_skips: status.totals.relay_skips,
            },
        }
    }
}

/// Where the link to a subscription's parent runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatsPathDto {
    Direct,
    Relay,
    Unknown,
}

/// The 10 s lifecycle line of one track or subscription (design 4.13):
/// numbers and closed words only, never text.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaStatsInput {
    track: TrackDto,
    /// The encoding these numbers are for, for a publisher.
    encoding: Option<u8>,
    capture_fps: u16,
    encode_fps: u16,
    encode_ms: u16,
    bitrate_bps: u32,
    keyframes: u32,
    dropped_frames: u32,
    /// The capture's delivered size, when it reports one.
    delivered_width: Option<u16>,
    delivered_height: Option<u16>,
    /// The size the encoding aims at.
    asked_width: u16,
    asked_height: u16,
    /// Frames turned back by the encoder's queue, the page's pipeline and the
    /// host.
    dropped_encoder_queue: u32,
    dropped_pipeline: u32,
    dropped_host: u32,
    /// The measured bitrate over the encoding's pixels a second.
    bits_per_pixel: f32,
    received_fps: u16,
    decoded_fps: u16,
    delay_ms: u32,
    frozen_ms: u32,
    frozen_count: u16,
    path: Option<StatsPathDto>,
    /// What a watch's page did about a picture that stood still: keyframes
    /// it asked for, how many came and the longest wait for one, decoder
    /// failures, frames the decode side turned back, batches it could not
    /// read and watches made again. A publisher has none of them.
    #[serde(default)]
    keyframes_asked: u32,
    #[serde(default)]
    keyframes_answered: u32,
    #[serde(default)]
    keyframe_wait_ms: u32,
    #[serde(default)]
    decoder_errors: u32,
    #[serde(default)]
    dropped_decode: u32,
    #[serde(default)]
    dropped_batches: u32,
    #[serde(default)]
    rewatches: u32,
}

impl MediaStatsInput {
    pub(crate) fn validate(&self) -> Result<(), DesktopStateError> {
        let delivered = match (self.delivered_width, self.delivered_height) {
            (Some(width), Some(height)) => {
                (1..=4_096).contains(&width) && (1..=4_096).contains(&height)
            }
            (None, None) => true,
            _ => false,
        };
        let bounded = self.encoding.is_none_or(|encoding| encoding < 2)
            && self.capture_fps <= 240
            && self.encode_fps <= 240
            && self.received_fps <= 240
            && self.decoded_fps <= 240
            && self.encode_ms <= 60_000
            && self.bitrate_bps <= 100_000_000
            && self.keyframes <= 1_000_000
            && self.dropped_frames <= 1_000_000
            && self.delay_ms <= 3_600_000
            && self.frozen_ms <= 3_600_000
            && delivered
            && (1..=4_096).contains(&self.asked_width)
            && (1..=4_096).contains(&self.asked_height)
            && self.dropped_encoder_queue <= 1_000_000
            && self.dropped_pipeline <= 1_000_000
            && self.dropped_host <= 1_000_000
            && self.keyframe_wait_ms <= 3_600_000
            && [
                self.keyframes_asked,
                self.keyframes_answered,
                self.decoder_errors,
                self.dropped_decode,
                self.dropped_batches,
                self.rewatches,
            ]
            .into_iter()
            .all(|count| count <= 1_000_000)
            && self.bits_per_pixel.is_finite()
            && (0.0..=100.0).contains(&self.bits_per_pixel);
        if bounded {
            Ok(())
        } else {
            Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::InvalidStats,
            ))
        }
    }

    /// Writes one info line of short numbers, without content.
    pub(crate) fn log(&self) {
        tracing::info!(
            track = ?self.track,
            encoding = self.encoding,
            capture_fps = self.capture_fps,
            encode_fps = self.encode_fps,
            encode_ms = self.encode_ms,
            bitrate_bps = self.bitrate_bps,
            keyframes = self.keyframes,
            dropped_frames = self.dropped_frames,
            delivered_width = self.delivered_width,
            delivered_height = self.delivered_height,
            asked_width = self.asked_width,
            asked_height = self.asked_height,
            dropped_encoder_queue = self.dropped_encoder_queue,
            dropped_pipeline = self.dropped_pipeline,
            dropped_host = self.dropped_host,
            bits_per_pixel = self.bits_per_pixel,
            received_fps = self.received_fps,
            decoded_fps = self.decoded_fps,
            delay_ms = self.delay_ms,
            frozen_ms = self.frozen_ms,
            frozen_count = self.frozen_count,
            keyframes_asked = self.keyframes_asked,
            keyframes_answered = self.keyframes_answered,
            keyframe_wait_ms = self.keyframe_wait_ms,
            decoder_errors = self.decoder_errors,
            dropped_decode = self.dropped_decode,
            dropped_batches = self.dropped_batches,
            rewatches = self.rewatches,
            path = ?self.path,
            "media: stats"
        );
    }
}

/// Who shares their screen in one voice channel.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareStreamersResponse {
    streamers: Vec<StreamPeerDto>,
}

impl ScreenShareStreamersResponse {
    pub(super) fn of(streamers: Vec<(AccountId, DeviceId)>) -> Self {
        Self {
            streamers: streamers
                .into_iter()
                .map(|(account_id, device_id)| {
                    StreamPeerDto::of(StreamPeer {
                        account_id,
                        device_id,
                    })
                })
                .collect(),
        }
    }
}

// -- Answers --

/// `screen_share_start`'s answer: the number of the share, a decimal string.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareStartedResponse {
    generation: String,
}

impl ScreenShareStartedResponse {
    pub(super) fn of(generation: u64) -> Self {
        Self {
            generation: generation_text(generation),
        }
    }
}

/// What became of one pushed frame. `Stale` is a frame of a share that is not
/// the live one: the encoder stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PushOutcomeDto {
    Accepted,
    /// Turned back: the encoder's next frame should be a keyframe, and the
    /// frames before it are of no use.
    Dropped,
    Stale,
}

// -- Events --

/// What a share tells its sharer, on the share's channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SharerEventDto {
    /// What the encoder aims for now, for one encoding.
    Targets {
        encoding: u8,
        bitrate_bps: u32,
        fps: u8,
        resolution: ResolutionDto,
    },
    /// Encode the next frame of `encoding` as a keyframe.
    KeyframeWanted { encoding: u8 },
    /// The measured reason for a screen-share quality warning.
    Notice { notice: SharerNoticeDto },
    /// Who asks to draw on this screen, oldest first, and who draws now.
    Drawers {
        requests: Vec<StreamPeerDto>,
        drawing: Vec<DrawerDto>,
    },
    /// A stroke batch an allowed viewer drew, for the overlay.
    Stroke { stroke: DrawnStrokeDto },
    /// Who asks to control this screen, who controls it now, and whether
    /// this device can inject input here.
    Controls {
        requests: Vec<StreamPeerDto>,
        controller: Option<StreamPeerDto>,
        allow_shortcuts: bool,
        availability: ControlAvailabilityDto,
    },
    /// Remote control ended, for the notice after it.
    ControlEnded { reason: ControlEndDto },
    /// A remote event was refused by a local defence.
    ControlBlocked { reason: ControlBlockedDto },
    /// Everyone who watches now, relayed viewers included.
    Viewers { viewers: Vec<StreamPeerDto> },
    /// The native capture stopped on its own; the share stops next (SS8).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    CaptureEnded { reason: CaptureEndDto },
    /// The share's sound heard nothing while other apps played: most likely
    /// "System Audio Recording Only" refused or taken back (macOS).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    SoundBlocked,
    /// A native capture's numbers over its last stats window (Windows): the
    /// share's Stats show them.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    NativeStats {
        window_ms: u32,
        captured: u32,
        encoded: u32,
        repeated: u32,
        sent: u32,
        way: NativeWayDto,
        encoder: NativeEncoderDto,
    },
    /// The share ended; the channel closes after it.
    Ended { reason: ShareEndDto },
}

/// How a native capture took its pictures over a stats window.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeWayDto {
    /// A screen, whole.
    Monitor,
    /// A window, cropped from its screen.
    Crop,
    /// A window, through its own capture.
    Window,
}

/// Which encoder a native capture runs.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeEncoderDto {
    Hardware,
    Software,
}

/// Why a native capture stopped on its own.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureEndDto {
    /// The person stopped it from the system's own controls.
    Stopped,
    /// The shared window closed.
    SourceClosed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SharerNoticeDto {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    CaptureLimited,
    ViewerSkips,
    PathPressure,
    RelayPressure,
    RelayBudget,
}

/// Whether this device can inject remote input here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAvailabilityDto {
    Ready,
    /// macOS: Accessibility permission is missing.
    Accessibility,
    /// Wayland without an accepted portal crate.
    Wayland,
    /// Not verified on this platform yet.
    Unverified,
    /// Yappers runs elevated; it refuses to inject.
    Elevated,
    Unsupported,
}

impl ControlAvailabilityDto {
    pub(super) const fn of(availability: ControlAvailability) -> Self {
        match availability {
            ControlAvailability::Ready => Self::Ready,
            ControlAvailability::Accessibility => Self::Accessibility,
            ControlAvailability::Wayland => Self::Wayland,
            ControlAvailability::Unverified => Self::Unverified,
            ControlAvailability::Elevated => Self::Elevated,
            ControlAvailability::Unsupported => Self::Unsupported,
        }
    }
}

/// Why remote control ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlEndDto {
    Released,
    Revoked,
    ControllerLeft,
    Idle,
    Flood,
    AppLocked,
    ChatLocked,
    ScreenLocked,
    ShareEnded,
    Replaced,
    Hotkey,
    HookLost,
}

/// Why remote input was refused locally.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlBlockedDto {
    /// The target runs elevated.
    Elevated,
    /// A Yappers window, which never takes remote input.
    AppWindow,
}

impl ControlBlockedDto {
    pub(super) const fn of(reason: hub_app::ControlBlocked) -> Self {
        match reason {
            hub_app::ControlBlocked::Elevated => Self::Elevated,
            hub_app::ControlBlocked::AppWindow => Self::AppWindow,
        }
    }
}

impl ControlEndDto {
    pub(super) const fn of(end: ControlEnd) -> Self {
        match end {
            ControlEnd::Released => Self::Released,
            ControlEnd::Revoked => Self::Revoked,
            ControlEnd::ControllerLeft => Self::ControllerLeft,
            ControlEnd::Idle => Self::Idle,
            ControlEnd::Flood => Self::Flood,
            ControlEnd::AppLocked => Self::AppLocked,
            ControlEnd::ChatLocked => Self::ChatLocked,
            ControlEnd::ScreenLocked => Self::ScreenLocked,
            ControlEnd::ShareEnded => Self::ShareEnded,
            ControlEnd::Replaced => Self::Replaced,
            ControlEnd::Hotkey => Self::Hotkey,
            ControlEnd::HookLost => Self::HookLost,
        }
    }
}

/// Why a share ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareEndDto {
    Stopped,
    ListenStanding,
    CallLeft,
    AppLocked,
}

impl SharerEventDto {
    pub(super) fn of(event: SharerEvent) -> Self {
        match event {
            SharerEvent::Targets(EncoderTargets {
                encoding,
                bitrate_bps,
                fps,
                resolution,
            }) => Self::Targets {
                encoding,
                bitrate_bps,
                fps,
                resolution: resolution.into(),
            },
            SharerEvent::KeyframeWanted { encoding } => Self::KeyframeWanted { encoding },
            SharerEvent::Notice(notice) => Self::Notice {
                notice: match notice {
                    SharerNotice::ViewerSkips => SharerNoticeDto::ViewerSkips,
                    SharerNotice::PathPressure => SharerNoticeDto::PathPressure,
                    SharerNotice::RelayPressure => SharerNoticeDto::RelayPressure,
                    SharerNotice::RelayBudget => SharerNoticeDto::RelayBudget,
                },
            },
            SharerEvent::Viewers(viewers) => Self::Viewers {
                viewers: viewers.into_iter().map(StreamPeerDto::of).collect(),
            },
            SharerEvent::Drawers(Drawers { requests, drawing }) => Self::Drawers {
                requests: requests.into_iter().map(StreamPeerDto::of).collect(),
                drawing: drawing
                    .into_iter()
                    .map(|(peer, color)| DrawerDto {
                        peer: StreamPeerDto::of(peer),
                        color,
                    })
                    .collect(),
            },
            SharerEvent::Stroke(stroke) => Self::Stroke {
                stroke: DrawnStrokeDto::of(stroke),
            },
            SharerEvent::Controls {
                controls,
                availability,
            } => Self::Controls {
                requests: controls
                    .requests
                    .into_iter()
                    .map(StreamPeerDto::of)
                    .collect(),
                controller: controls.controller.map(StreamPeerDto::of),
                allow_shortcuts: controls.allow_shortcuts,
                availability: ControlAvailabilityDto::of(availability),
            },
            SharerEvent::ControlEnded(reason) => Self::ControlEnded {
                reason: ControlEndDto::of(reason),
            },
            SharerEvent::ControlBlocked(reason) => Self::ControlBlocked {
                reason: ControlBlockedDto::of(reason),
            },
            SharerEvent::Ended(end) => Self::Ended {
                reason: match end {
                    ShareEnd::Stopped => ShareEndDto::Stopped,
                    ShareEnd::ListenStanding => ShareEndDto::ListenStanding,
                    ShareEnd::CallLeft => ShareEndDto::CallLeft,
                    ShareEnd::AppLocked => ShareEndDto::AppLocked,
                },
            },
        }
    }
}

/// What a watch tells its viewer, as a JSON message on the watch's channel;
/// frames are the channel's other kind of message (`frame.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ViewerEventDto {
    /// The stream this watch gets: at the start and at every change.
    Info { info: StreamInfoDto },
    /// `reconnecting` or `catching_up`.
    Notice { notice: ViewerNoticeDto },
    /// The publisher now serves this encoding, when it differs from the ask.
    Serving {
        generation: String,
        encoding: Option<u8>,
        reason: u16,
    },
    /// The publisher's answer to this device's request to draw, or a change
    /// of it; `color` is the palette index while granted.
    Draw { status: DrawStatusDto, color: u8 },
    /// A stroke batch another viewer drew, relayed by the publisher.
    Stroke { stroke: DrawnStrokeDto },
    /// This device's control of the screen, or who controls it now.
    Control {
        status: ControlStatusDto,
        controller: Option<StreamPeerDto>,
        allow_shortcuts: bool,
    },
    /// The watch ended; the channel closes after it.
    Ended { reason: WatchEndDto },
}

/// What became of this device's control of a screen, or who controls it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlStatusDto {
    Available,
    Unavailable,
    Granted,
    Declined,
    Revoked,
    Expired,
    Activity,
}

/// What became of this device's request to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawStatusDto {
    Granted,
    Declined,
    Revoked,
    Expired,
}

/// One allowed drawer and its palette colour.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawerDto {
    peer: StreamPeerDto,
    color: u8,
}

/// One stroke batch to show. `points` is flat, x then y, each `0..=65535`
/// across the shared frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawnStrokeDto {
    drawer: StreamPeerDto,
    color: u8,
    stroke: u32,
    width: u8,
    end: bool,
    points: Vec<u16>,
}

impl DrawnStrokeDto {
    pub(super) fn of(stroke: DrawnStroke) -> Self {
        Self {
            drawer: StreamPeerDto::of(stroke.drawer),
            color: stroke.color,
            stroke: stroke.stroke,
            width: stroke.width,
            end: stroke.end,
            points: stroke
                .points
                .into_iter()
                .flat_map(|point| [point.x, point.y])
                .collect(),
        }
    }
}

/// One remote input event as the page sends it. The page sends at most a
/// batch's worth; anything past the bounds is refused whole.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlEventInput {
    kind: u8,
    modifiers: u8,
    x: i32,
    y: i32,
    code: u16,
    text: String,
}

impl ControlEventInput {
    /// The event, or `None` when it is outside the wire's product bounds.
    pub(crate) fn into_hub(self) -> Option<hub_core::video_media::ControlEvent> {
        use hub_core::limits::CONTROL_TEXT_MAX_BYTES;
        if self.text.len() > CONTROL_TEXT_MAX_BYTES
            || self.text.chars().count() > hub_core::limits::CONTROL_TEXT_MAX_CHARS
        {
            return None;
        }
        Some(hub_core::video_media::ControlEvent {
            kind: self.kind,
            modifiers: self.modifiers,
            x: self.x,
            y: self.y,
            code: self.code,
            text: hub_core::bounded::BoundedString::new(self.text).ok()?,
        })
    }
}

/// Whether this device can inject remote input, and the monitor it maps to.
#[cfg(desktop)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareControlStateResponse {
    /// `ready`, `accessibility`, `wayland`, `elevated` or `unsupported`.
    pub availability: &'static str,
    /// The share is a monitor and its bounds are known.
    pub monitor: bool,
}

#[cfg(desktop)]
impl ScreenShareControlStateResponse {
    pub(crate) fn of(availability: hub_app::ControlAvailability, monitor: bool) -> Self {
        Self {
            availability: match availability {
                hub_app::ControlAvailability::Ready => "ready",
                hub_app::ControlAvailability::Accessibility => "accessibility",
                hub_app::ControlAvailability::Wayland => "wayland",
                hub_app::ControlAvailability::Unverified => "unverified",
                hub_app::ControlAvailability::Elevated => "elevated",
                hub_app::ControlAvailability::Unsupported => "unsupported",
            },
            monitor,
        }
    }
}

/// One batch of a stroke this device draws, as the page sends it: `points`
/// flat, x then y.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StrokeInputDto {
    stroke: u32,
    width: u8,
    end: bool,
    points: Vec<u16>,
}

impl StrokeInputDto {
    pub(super) fn into_hub(self) -> Result<StrokeInput, DesktopStateError> {
        if self.points.is_empty()
            || !self.points.len().is_multiple_of(2)
            || self.points.len() > 2 * hub_core::limits::DRAW_BATCH_MAX_POINTS
        {
            return Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::NotDrawing,
            ));
        }
        Ok(StrokeInput {
            stroke: self.stroke,
            width: self.width,
            end: self.end,
            points: self
                .points
                .chunks_exact(2)
                .map(|pair| DrawPoint {
                    x: pair[0],
                    y: pair[1],
                })
                .collect(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewerNoticeDto {
    Reconnecting,
    CatchingUp,
}

/// Why a watch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchEndDto {
    StreamEnded,
    Full,
    NotLive,
    UnsupportedCodec,
    Unavailable,
    LinkLost,
    Blocked,
    Stopped,
    CallLeft,
    AppLocked,
}

impl ViewerEventDto {
    pub(super) fn info(info: StreamInfo) -> Self {
        Self::Info {
            info: StreamInfoDto::of(&info),
        }
    }

    pub(super) fn notice(notice: ViewerNotice) -> Self {
        Self::Notice {
            notice: match notice {
                ViewerNotice::Reconnecting => ViewerNoticeDto::Reconnecting,
                ViewerNotice::CatchingUp => ViewerNoticeDto::CatchingUp,
            },
        }
    }

    pub(super) fn serving(serving: StreamServing) -> Self {
        Self::Serving {
            generation: generation_text(serving.generation),
            encoding: serving.encoding,
            reason: serving.reason,
        }
    }

    pub(super) fn draw(status: DrawStatus) -> Self {
        let (status, color) = match status {
            DrawStatus::Granted { color } => (DrawStatusDto::Granted, color),
            DrawStatus::Declined => (DrawStatusDto::Declined, 0),
            DrawStatus::Revoked => (DrawStatusDto::Revoked, 0),
            DrawStatus::Expired => (DrawStatusDto::Expired, 0),
        };
        Self::Draw { status, color }
    }

    pub(super) fn stroke(stroke: DrawnStroke) -> Self {
        Self::Stroke {
            stroke: DrawnStrokeDto::of(stroke),
        }
    }

    pub(super) fn control(status: ControlStatus) -> Self {
        let (status, controller, allow_shortcuts) = match status {
            ControlStatus::Available => (ControlStatusDto::Available, None, false),
            ControlStatus::Unavailable => (ControlStatusDto::Unavailable, None, false),
            ControlStatus::Granted { allow_shortcuts } => {
                (ControlStatusDto::Granted, None, allow_shortcuts)
            }
            ControlStatus::Declined => (ControlStatusDto::Declined, None, false),
            ControlStatus::Revoked => (ControlStatusDto::Revoked, None, false),
            ControlStatus::Expired => (ControlStatusDto::Expired, None, false),
            ControlStatus::Activity { controller } => (
                ControlStatusDto::Activity,
                controller.map(StreamPeerDto::of),
                false,
            ),
        };
        Self::Control {
            status,
            controller,
            allow_shortcuts,
        }
    }

    pub(super) fn ended(end: WatchEnd) -> Self {
        Self::Ended {
            reason: match end {
                WatchEnd::StreamEnded => WatchEndDto::StreamEnded,
                WatchEnd::Full => WatchEndDto::Full,
                WatchEnd::NotLive => WatchEndDto::NotLive,
                WatchEnd::UnsupportedCodec => WatchEndDto::UnsupportedCodec,
                WatchEnd::Unavailable => WatchEndDto::Unavailable,
                WatchEnd::LinkLost => WatchEndDto::LinkLost,
                WatchEnd::Blocked => WatchEndDto::Blocked,
                WatchEnd::Stopped => WatchEndDto::Stopped,
                WatchEnd::CallLeft => WatchEndDto::CallLeft,
                WatchEnd::AppLocked => WatchEndDto::AppLocked,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn peer(byte: u8) -> StreamPeer {
        StreamPeer {
            account_id: AccountId::from_bytes([byte; 32]),
            device_id: DeviceId::from_bytes([byte + 1; 32]),
        }
    }

    fn info() -> StreamInfo {
        StreamInfo {
            generation: u64::MAX - 1,
            sound: false,
            encodings: hub_core::bounded::BoundedVec::new(vec![
                hub_core::video_media::EncodingInfo {
                    id: 0,
                    codec: AudioCodecProfile::H264_ANNEXB,
                    width: 1_920,
                    height: 1_080,
                    fps: 30,
                    bitrate_kbps: 2_500,
                    temporal_layers: 0,
                    ext: Default::default(),
                },
            ])
            .unwrap(),
            ext: Default::default(),
        }
    }

    fn settings_input() -> serde_json::Value {
        json!({
            "quality": { "resolution": "p1080", "frameRate": 30, "bestFor": "motion" },
            "stream": {
                "codec": "h264_annexb", "width": 1920, "height": 1080, "fps": 30, "audio": false,
                "low": true
            }
        })
    }

    /// Mac QA 2026-12-04: macOS' native capture opens the system's picker for
    /// one kind of source, so the modal must ask Screen or Window first; only
    /// Windows lists the sources itself, and the webview's capture asks the
    /// system for everything.
    #[test]
    fn the_picker_follows_the_capture() {
        assert_eq!(picker_of(CaptureDto::Webview), PickerDto::System);
        assert_eq!(picker_of(CaptureDto::None), PickerDto::System);
        #[cfg(target_os = "windows")]
        assert_eq!(picker_of(CaptureDto::Native), PickerDto::List);
        #[cfg(target_os = "macos")]
        assert_eq!(picker_of(CaptureDto::Native), PickerDto::Kind);
        assert_eq!(json!(PickerDto::Kind), json!("kind"));
    }

    #[test]
    fn a_media_error_report_is_a_closed_source_and_short_tokens() {
        let input = |name: &str, code: Option<&str>| {
            serde_json::from_value::<MediaErrorInput>(json!({
                "source": "camera",
                "name": name,
                "code": code,
            }))
            .unwrap()
        };
        input("NotAllowedError", Some("0")).validate().unwrap();
        input("NotFoundError", None).validate().unwrap();
        for name in ["", "a b", "a/b", "ünïcode", &"a".repeat(65)] {
            assert!(input(name, None).validate().is_err(), "{name:?}");
        }
        for code in ["", "1 2", "a/b", &"9".repeat(65)] {
            assert!(
                input("AbortError", Some(code)).validate().is_err(),
                "{code:?}"
            );
        }
        assert!(
            serde_json::from_value::<MediaErrorInput>(json!({
                "source": "window", "name": "AbortError"
            }))
            .is_err(),
            "a source outside the registry does not parse"
        );
        assert!(
            serde_json::from_value::<MediaErrorInput>(json!({
                "source": "camera", "name": "AbortError", "message": "secret"
            }))
            .is_err(),
            "the page's message text is not part of the report"
        );
    }

    #[test]
    fn an_encoder_report_names_each_encoding_and_where_camera_frames_are_read() {
        let input: EncoderReportInput = serde_json::from_value(json!({
            "encodings": [
                { "id": 0, "codecString": "avc1.64001f", "hardwareAsked": true, "hardwareSupported": true },
                { "id": 1, "codecString": "avc1.64001e", "hardwareAsked": false, "hardwareSupported": false },
            ],
            "cameraFrames": "worker"
        }))
        .unwrap();
        assert_eq!(input.encodings.len(), 2);
        assert_eq!(input.encodings[1].id, 1);
        assert_eq!(input.encodings[0].codec_string, "avc1.64001f");
        assert!(input.encodings[0].hardware_supported);
        assert!(!input.encodings[1].hardware_asked);
        assert_eq!(input.camera_frames, CameraFramePathDto::Worker);
        assert!(
            serde_json::from_value::<EncoderReportInput>(json!({
                "encodings": [],
                "cameraFrames": "callbacks"
            }))
            .is_err(),
            "a frame path outside the registry does not parse"
        );
    }

    #[test]
    fn share_settings_read_as_the_share_takes_them() {
        let input: ShareSettingsInput = serde_json::from_value(settings_input()).unwrap();
        let settings = input.into_hub(TrackKind::CAMERA).unwrap();
        assert_eq!(settings.quality.resolution, ShareResolution::P1080);
        assert_eq!(settings.quality.frame_rate, ShareFrameRate::Fps30);
        assert_eq!(settings.quality.best_for, ShareBestFor::Motion);
        assert_eq!(settings.stream.codec, AudioCodecProfile::H264_ANNEXB);
        assert_eq!(
            (settings.stream.width, settings.stream.height),
            (1_920, 1_080)
        );
        assert_eq!(settings.stream.fps, 30);
        assert!(!settings.stream.audio);
        assert!(settings.stream.low);
        assert_eq!(settings.stream.source, TrackKind::CAMERA);
    }

    #[test]
    fn every_size_preset_and_codec_round_trips_by_name() {
        for (name, resolution) in [
            ("p360", ShareResolution::P360),
            ("p720", ShareResolution::P720),
            ("p1080", ShareResolution::P1080),
            ("p1440", ShareResolution::P1440),
            ("source", ShareResolution::Source),
        ] {
            let dto: ResolutionDto = serde_json::from_value(json!(name)).unwrap();
            assert_eq!(ShareResolution::from(dto), resolution);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(name));
        }
        for (name, best_for) in [
            ("motion", ShareBestFor::Motion),
            ("text", ShareBestFor::Text),
        ] {
            let dto: BestForDto = serde_json::from_value(json!(name)).unwrap();
            assert_eq!(ShareBestFor::from(dto), best_for);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(name));
        }
        for (name, codec) in [
            ("h264_annexb", AudioCodecProfile::H264_ANNEXB),
            ("vp8", AudioCodecProfile::VP8),
        ] {
            let dto: CodecDto = serde_json::from_value(json!(name)).unwrap();
            assert_eq!(AudioCodecProfile::from(dto), codec);
            assert_eq!(CodecDto::from(codec), dto);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(name));
        }
    }

    #[test]
    fn a_frame_rate_outside_the_presets_is_invalid_settings() {
        for fps in [0, 1, 24, 45, 120] {
            let mut input = settings_input();
            input["quality"]["frameRate"] = json!(fps);
            let input: ShareSettingsInput = serde_json::from_value(input).unwrap();
            assert!(matches!(
                input.into_hub(TrackKind::SCREEN),
                Err(DesktopStateError::ScreenShare(
                    ScreenShareErrorKind::InvalidSettings
                ))
            ));
        }
        for fps in [15, 30, 60] {
            let mut input = settings_input();
            input["quality"]["frameRate"] = json!(fps);
            let input: ShareSettingsInput = serde_json::from_value(input).unwrap();
            assert!(input.into_hub(TrackKind::SCREEN).is_ok());
        }
    }

    #[test]
    fn settings_with_an_unknown_name_or_key_do_not_parse() {
        for (path, value) in [
            ("/quality/resolution", json!("p4k")),
            ("/stream/codec", json!("av1")),
            ("/stream/width", json!(70_000)),
            ("/stream/audio", json!("yes")),
        ] {
            let mut input = settings_input();
            *input.pointer_mut(path).unwrap() = value;
            assert!(
                serde_json::from_value::<ShareSettingsInput>(input).is_err(),
                "{path}"
            );
        }
        let mut input = settings_input();
        input["stream"]["source"] = json!("screen");
        assert!(serde_json::from_value::<ShareSettingsInput>(input).is_err());
    }

    #[test]
    fn a_peer_is_two_hex_ids_and_reads_back() {
        let dto = StreamPeerDto::of(peer(0xab));
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            json!({ "accountId": "ab".repeat(32), "deviceId": "ac".repeat(32) })
        );
        assert_eq!(dto.into_hub().unwrap(), peer(0xab));

        let bad_account = StreamPeerDto {
            account_id: "zz".repeat(32),
            device_id: "ac".repeat(32),
        };
        assert!(matches!(
            bad_account.into_hub(),
            Err(DesktopStateError::InvalidAccountId)
        ));
        for device_id in ["ac".repeat(31), "AC".repeat(32), String::new()] {
            let bad_device = StreamPeerDto {
                account_id: "ab".repeat(32),
                device_id,
            };
            assert!(matches!(
                bad_device.into_hub(),
                Err(DesktopStateError::InvalidDeviceId)
            ));
        }
    }

    #[test]
    fn decoders_are_the_codecs_named() {
        assert_eq!(decoders_of(&[]), VideoDecoders::NONE);
        assert_eq!(decoders_of(&[CodecDto::Vp8]), VideoDecoders::VP8);
        assert_eq!(
            decoders_of(&[CodecDto::H264Annexb, CodecDto::Vp8, CodecDto::Vp8]),
            VideoDecoders::H264_ANNEXB | VideoDecoders::VP8
        );
    }

    #[test]
    fn the_settings_list_every_preset_with_its_cost() {
        let relay = RelaySettings {
            help_relay: false,
            privacy_mode: true,
            upload_estimate_bps: 10_000_000,
        };
        let volume = PeerVolume {
            gain_percent: 150,
            muted: true,
        };
        let response =
            ScreenShareSettingsResponse::new(relay, CaptureDto::Webview, false, volume, None);
        assert_eq!(
            serde_json::to_value(&response).unwrap()["nativeCapture"],
            json!(null)
        );
        assert_eq!(response.presets.len(), 12);
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["helpRelay"], json!(false));
        assert_eq!(value["privacyMode"], json!(true));
        assert_eq!(value["uploadEstimateBps"], json!(10_000_000));
        assert_eq!(value["capture"], json!("webview"));
        assert_eq!(value["streamAudio"], json!(false));
        assert_eq!(value["camera"], json!(camera_allowed()));
        assert_eq!(
            value["streamVolume"],
            json!({ "gainPercent": 150, "muted": true })
        );
        // 1080p at 30 fps: the design's 2.5 Mbit/s, a size cap of 1920 x 1080,
        // and the 80% of a 10 Mbit/s upload that video may take over the bitrate.
        assert_eq!(
            value["presets"][4],
            json!({
                "resolution": "p1080", "frameRate": 30, "maxWidth": 1920, "maxHeight": 1080,
                "targetBps": 4_500_000, "sharpTextBps": 2_500_000, "directViewers": 1
            })
        );
        // The order: sizes ascending, each with 15, 30 and 60 fps.
        let order: Vec<(String, u64)> = value["presets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|preset| {
                (
                    preset["resolution"].as_str().unwrap().to_owned(),
                    preset["frameRate"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(order[0], ("p720".to_owned(), 15));
        assert_eq!(order[2], ("p720".to_owned(), 60));
        assert_eq!(order[11], ("source".to_owned(), 60));
        assert_eq!(value["presets"][11]["maxWidth"], json!(2_560));
        assert_eq!(value["presets"][11]["targetBps"], json!(10_000_000));
        assert_eq!(value["presets"][11]["sharpTextBps"], json!(6_000_000));
        assert_eq!(value["presets"][0]["sharpTextBps"], json!(900_000));
    }

    #[test]
    fn the_state_names_a_generation_as_text() {
        let state = ScreenShareState {
            live: BTreeMap::from([(
                TrackKind::SCREEN,
                LiveShare {
                    generation: u64::MAX,
                    settings: settings_input_hub(),
                    viewers: vec![LiveViewer {
                        peer: peer(1),
                        parent: Some(peer(2)),
                        depth: 2,
                    }],
                },
            )]),
            watching: BTreeSet::from([(peer(3), TrackKind::SCREEN)]),
            streams: BTreeMap::from([((peer(4), TrackKind::SCREEN), info())]),
        };
        let value = serde_json::to_value(ScreenShareStateResponse::of(&state)).unwrap();
        assert_eq!(value["live"][0]["track"], json!("screen"));
        assert_eq!(
            value["live"][0]["generation"],
            json!("18446744073709551615")
        );
        assert_eq!(
            value["live"][0]["quality"],
            json!({ "resolution": "p720", "frameRate": 15, "bestFor": "motion" })
        );
        assert_eq!(
            value["live"][0]["stream"],
            json!({
                "codec": "vp8", "width": 1280, "height": 720, "fps": 15, "audio": true,
                "low": false
            })
        );
        assert_eq!(value["live"][0]["viewers"][0]["depth"], json!(2));
        assert_eq!(
            value["live"][0]["viewers"][0]["parent"]["accountId"],
            json!("02".repeat(32))
        );
        assert_eq!(
            value["watching"][0],
            json!({
                "sharer": { "accountId": "03".repeat(32), "deviceId": "04".repeat(32) },
                "track": "screen"
            })
        );
        assert_eq!(value["streams"][0]["track"], json!("screen"));
        assert_eq!(
            value["streams"][0]["info"],
            json!({
                "generation": "18446744073709551614", "sound": false,
                "encodings": [{
                    "id": 0, "codec": "h264_annexb", "width": 1920, "height": 1080,
                    "fps": 30, "bitrateKbps": 2500, "temporalLayers": 0
                }]
            })
        );

        let idle = ScreenShareStateResponse::of(&ScreenShareState::default());
        assert_eq!(
            serde_json::to_value(idle).unwrap(),
            json!({ "live": [], "watching": [], "streams": [] })
        );
    }

    fn settings_input_hub() -> ShareSettings {
        ShareSettings {
            quality: ShareQuality {
                resolution: ShareResolution::P720,
                frame_rate: ShareFrameRate::Fps15,
                best_for: ShareBestFor::Motion,
            },
            stream: StreamSettings {
                codec: AudioCodecProfile::VP8,
                width: 1_280,
                height: 720,
                fps: 15,
                audio: true,
                source: TrackKind::SCREEN,
                low: false,
            },
        }
    }

    #[test]
    fn a_push_outcome_is_a_word() {
        for (outcome, word) in [
            (PushOutcomeDto::Accepted, "accepted"),
            (PushOutcomeDto::Dropped, "dropped"),
            (PushOutcomeDto::Stale, "stale"),
        ] {
            assert_eq!(serde_json::to_value(outcome).unwrap(), json!(word));
        }
    }

    #[test]
    fn a_sharer_event_is_a_tagged_camel_case_message() {
        let cases = [
            (
                SharerEvent::Targets(EncoderTargets {
                    encoding: 0,
                    bitrate_bps: 2_125_000,
                    fps: 30,
                    resolution: ShareResolution::Source,
                }),
                json!({
                    "type": "targets", "encoding": 0, "bitrateBps": 2_125_000, "fps": 30,
                    "resolution": "source"
                }),
            ),
            (
                SharerEvent::KeyframeWanted { encoding: 0 },
                json!({ "type": "keyframe_wanted", "encoding": 0 }),
            ),
            (
                SharerEvent::Notice(SharerNotice::RelayBudget),
                json!({ "type": "notice", "notice": "relay_budget" }),
            ),
            (
                SharerEvent::Notice(SharerNotice::ViewerSkips),
                json!({ "type": "notice", "notice": "viewer_skips" }),
            ),
            (
                SharerEvent::Notice(SharerNotice::PathPressure),
                json!({ "type": "notice", "notice": "path_pressure" }),
            ),
            (
                SharerEvent::Notice(SharerNotice::RelayPressure),
                json!({ "type": "notice", "notice": "relay_pressure" }),
            ),
            (
                SharerEvent::Viewers(vec![peer(5)]),
                json!({
                    "type": "viewers",
                    "viewers": [{ "accountId": "05".repeat(32), "deviceId": "06".repeat(32) }]
                }),
            ),
        ];
        for (event, expected) in cases {
            assert_eq!(
                serde_json::to_value(SharerEventDto::of(event)).unwrap(),
                expected
            );
        }
        for (end, word) in [
            (ShareEnd::Stopped, "stopped"),
            (ShareEnd::ListenStanding, "listen_standing"),
            (ShareEnd::CallLeft, "call_left"),
            (ShareEnd::AppLocked, "app_locked"),
        ] {
            assert_eq!(
                serde_json::to_value(SharerEventDto::of(SharerEvent::Ended(end))).unwrap(),
                json!({ "type": "ended", "reason": word })
            );
        }
    }

    #[test]
    fn a_serving_event_names_the_generation_encoding_and_reason() {
        let serving = StreamServing {
            generation: 7,
            encoding: Some(1),
            reason: StreamServing::UPLOAD,
            ext: hub_core::codec::OpaqueExtensions::empty(),
        };
        assert_eq!(
            serde_json::to_value(ViewerEventDto::serving(serving.clone())).unwrap(),
            json!({
                "type": "serving", "generation": "7", "encoding": 1,
                "reason": StreamServing::UPLOAD
            })
        );
        let paused = StreamServing {
            generation: 7,
            encoding: None,
            reason: StreamServing::RELAY_BUDGET,
            ext: hub_core::codec::OpaqueExtensions::empty(),
        };
        assert_eq!(
            serde_json::to_value(ViewerEventDto::serving(paused)).unwrap(),
            json!({
                "type": "serving", "generation": "7", "encoding": null,
                "reason": StreamServing::RELAY_BUDGET
            })
        );
    }

    #[test]
    fn a_viewer_event_is_a_tagged_camel_case_message() {
        assert_eq!(
            serde_json::to_value(ViewerEventDto::info(info())).unwrap(),
            json!({
                "type": "info",
                "info": {
                    "generation": "18446744073709551614", "sound": false,
                    "encodings": [{
                        "id": 0, "codec": "h264_annexb", "width": 1920, "height": 1080,
                        "fps": 30, "bitrateKbps": 2500, "temporalLayers": 0
                    }]
                }
            })
        );
        for (notice, word) in [
            (ViewerNotice::Reconnecting, "reconnecting"),
            (ViewerNotice::CatchingUp, "catching_up"),
        ] {
            assert_eq!(
                serde_json::to_value(ViewerEventDto::notice(notice)).unwrap(),
                json!({ "type": "notice", "notice": word })
            );
        }
        for (end, word) in [
            (WatchEnd::StreamEnded, "stream_ended"),
            (WatchEnd::Full, "full"),
            (WatchEnd::NotLive, "not_live"),
            (WatchEnd::UnsupportedCodec, "unsupported_codec"),
            (WatchEnd::Unavailable, "unavailable"),
            (WatchEnd::LinkLost, "link_lost"),
            (WatchEnd::Blocked, "blocked"),
            (WatchEnd::Stopped, "stopped"),
            (WatchEnd::CallLeft, "call_left"),
            (WatchEnd::AppLocked, "app_locked"),
        ] {
            assert_eq!(
                serde_json::to_value(ViewerEventDto::ended(end)).unwrap(),
                json!({ "type": "ended", "reason": word })
            );
        }
    }

    #[test]
    fn a_streamers_answer_lists_the_devices() {
        let streamers = vec![(
            AccountId::from_bytes([7; 32]),
            DeviceId::from_bytes([8; 32]),
        )];
        assert_eq!(
            serde_json::to_value(ScreenShareStreamersResponse::of(streamers)).unwrap(),
            json!({
                "streamers": [{ "accountId": "07".repeat(32), "deviceId": "08".repeat(32) }]
            })
        );
        assert_eq!(
            serde_json::to_value(ScreenShareStartedResponse::of(12)).unwrap(),
            json!({ "generation": "12" })
        );
    }

    #[test]
    fn a_linux_video_input_is_a_numbered_v4l2_node() {
        let names = |list: &[&str]| {
            list.iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(has_video_node(names(&["null", "video0"])));
        assert!(has_video_node(names(&["video12"])));
        assert!(!has_video_node(names(&["null", "tty0", "snd"])));
        assert!(!has_video_node(names(&["video", "videodev", "video0a"])));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn camera_is_allowed_on_windows_android_and_apple_platforms() {
        assert_eq!(
            camera_allowed(),
            cfg!(any(
                target_os = "windows",
                target_os = "android",
                target_os = "macos",
                target_os = "ios"
            ))
        );
    }
}

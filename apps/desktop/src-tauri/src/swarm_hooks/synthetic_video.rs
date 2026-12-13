//! A screen share with no capture, for the bot swarm (test-only, under
//! `swarm-hooks`): a bot "goes live" in the call it is in with a moving test
//! pattern rendered in process -- colour bars, a bouncing box, the wall clock
//! and a frame counter -- encoded as real H.264 (Annex B) that any decoder
//! plays, so a person in the call can press Watch and see it.
//!
//! The encoder is the smallest one that is still a real stream: a constrained
//! baseline SPS/PPS, IDR pictures whose macroblocks are all `I_PCM` (raw
//! samples, no transform), and P pictures that skip every macroblock that did
//! not change and send the changed ones as `I_PCM`. Skipped macroblocks copy
//! the reference unchanged (their predicted motion is always zero here, since
//! every inter macroblock is a skip with zero motion), so the picture a
//! decoder shows is exactly the one rendered. Every frame carries a
//! `user_data_unregistered` SEI with its frame number and capture time, which
//! the bot viewer ([`watch`]) reads to count gaps and measure latency.
//!
//! The frames go through hub-app's share ([`hub_app::ScreenShareUseCases`]):
//! the same signing, sealing, relay tree and viewer path a webview's encoder
//! feeds. Nothing here is in a product build.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use hub_app::{
    EncodedVideoFrame, PushOutcome, ShareBestFor, ShareFrameRate, ShareQuality, ShareResolution,
    ShareSettings, SharerEvent, StreamPeer, StreamSettings, TrackKind, VideoDecoders, ViewerEvent,
    WatchAsk,
};
use hub_core::{sync::LockExt, wire::AudioCodecProfile};
use serde_json::{Value, json};

use crate::state::{DesktopState, encode_id};

/// The picture size: 20 x 12 macroblocks.
pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 192;
const MB_COLS: usize = WIDTH / 16;
const MB_ROWS: usize = HEIGHT / 16;
/// A keyframe at least this often, so a relayed viewer never waits long.
const KEYFRAME_EVERY: Duration = Duration::from_secs(5);
/// The SEI's UUID: "yappers-busy-vid".
pub const SEI_UUID: [u8; 16] = *b"yappers-busy-vid";

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
        })
}

fn now_ms() -> u64 {
    now_us() / 1_000
}

// -- Bits -------------------------------------------------------------------

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    current: u8,
    used: u8,
}

impl Bits {
    fn bit(&mut self, bit: bool) {
        self.current = (self.current << 1) | u8::from(bit);
        self.used += 1;
        if self.used == 8 {
            self.bytes.push(self.current);
            self.current = 0;
            self.used = 0;
        }
    }

    fn bits(&mut self, value: u64, count: u32) {
        for shift in (0..count).rev() {
            self.bit((value >> shift) & 1 == 1);
        }
    }

    fn ue(&mut self, value: u64) {
        let coded = value + 1;
        let length = 64 - coded.leading_zeros();
        self.bits(0, length - 1);
        self.bits(coded, length);
    }

    fn se(&mut self, value: i64) {
        let mapped = if value > 0 {
            u64::try_from(2 * value - 1).unwrap_or(0)
        } else {
            u64::try_from(-2 * value).unwrap_or(0)
        };
        self.ue(mapped);
    }

    fn aligned(&self) -> bool {
        self.used == 0
    }

    fn align_zero(&mut self) {
        while !self.aligned() {
            self.bit(false);
        }
    }

    fn byte(&mut self, byte: u8) {
        if self.aligned() {
            self.bytes.push(byte);
        } else {
            self.bits(u64::from(byte), 8);
        }
    }

    fn trailing(mut self) -> Vec<u8> {
        self.bit(true);
        self.align_zero();
        self.bytes
    }
}

/// Appends one NAL unit with its start code, emulation prevention applied.
fn nal(out: &mut Vec<u8>, ref_idc: u8, kind: u8, rbsp: &[u8]) {
    out.extend_from_slice(&[0, 0, 0, 1, (ref_idc << 5) | kind]);
    let mut zeros = 0;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
}

/// Removes emulation prevention bytes from a NAL payload.
fn unescape(ebsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ebsp.len());
    let mut zeros = 0;
    for &byte in ebsp {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// The NAL units of an Annex B stream: `(nal_unit_type, ebsp)`.
pub fn nal_units(stream: &[u8]) -> Vec<(u8, &[u8])> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 <= stream.len() {
        if stream[index] == 0 && stream[index + 1] == 0 && stream[index + 2] == 1 {
            starts.push(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    let mut units = Vec::new();
    for (position, &start) in starts.iter().enumerate() {
        let mut end = starts
            .get(position + 1)
            .map_or(stream.len(), |next| next - 3);
        while end > start && stream[end - 1] == 0 {
            end -= 1;
        }
        if start < end {
            units.push((stream[start] & 0x1f, &stream[start + 1..end]));
        }
    }
    units
}

// -- The encoder ------------------------------------------------------------

const LOG2_MAX_FRAME_NUM: u32 = 8;

fn sps() -> Vec<u8> {
    let mut bits = Bits::default();
    bits.bits(66, 8); // profile_idc: baseline
    bits.bits(0xC0, 8); // constraint_set0 and set1: constrained baseline
    bits.bits(30, 8); // level 3.0
    bits.ue(0); // seq_parameter_set_id
    bits.ue(u64::from(LOG2_MAX_FRAME_NUM - 4));
    bits.ue(2); // pic_order_cnt_type: output order is decode order
    bits.ue(1); // max_num_ref_frames
    bits.bit(false); // gaps_in_frame_num_value_allowed_flag
    bits.ue((MB_COLS - 1) as u64);
    bits.ue((MB_ROWS - 1) as u64);
    bits.bit(true); // frame_mbs_only_flag
    bits.bit(true); // direct_8x8_inference_flag
    bits.bit(false); // frame_cropping_flag
    bits.bit(false); // vui_parameters_present_flag
    bits.trailing()
}

fn pps() -> Vec<u8> {
    let mut bits = Bits::default();
    bits.ue(0); // pic_parameter_set_id
    bits.ue(0); // seq_parameter_set_id
    bits.bit(false); // entropy_coding_mode_flag: CAVLC
    bits.bit(false); // bottom_field_pic_order_in_frame_present_flag
    bits.ue(0); // num_slice_groups_minus1
    bits.ue(0); // num_ref_idx_l0_default_active_minus1
    bits.ue(0); // num_ref_idx_l1_default_active_minus1
    bits.bit(false); // weighted_pred_flag
    bits.bits(0, 2); // weighted_bipred_idc
    bits.se(0); // pic_init_qp_minus26
    bits.se(0); // pic_init_qs_minus26
    bits.se(0); // chroma_qp_index_offset
    bits.bit(true); // deblocking_filter_control_present_flag
    bits.bit(false); // constrained_intra_pred_flag
    bits.bit(false); // redundant_pic_cnt_present_flag
    bits.trailing()
}

fn sei(sequence: u64, capture_unix_us: u64) -> Vec<u8> {
    let mut rbsp = vec![5, 32]; // user_data_unregistered, 32 bytes
    rbsp.extend_from_slice(&SEI_UUID);
    rbsp.extend_from_slice(&sequence.to_be_bytes());
    rbsp.extend_from_slice(&capture_unix_us.to_be_bytes());
    rbsp.push(0x80);
    rbsp
}

/// A YUV 4:2:0 picture.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

impl Picture {
    fn blank() -> Self {
        Self {
            y: vec![16; WIDTH * HEIGHT],
            u: vec![128; WIDTH * HEIGHT / 4],
            v: vec![128; WIDTH * HEIGHT / 4],
        }
    }

    fn mb_equal(&self, other: &Self, col: usize, row: usize) -> bool {
        (0..16).all(|line| {
            let at = (row * 16 + line) * WIDTH + col * 16;
            self.y[at..at + 16] == other.y[at..at + 16]
        }) && (0..8).all(|line| {
            let at = (row * 8 + line) * (WIDTH / 2) + col * 8;
            self.u[at..at + 8] == other.u[at..at + 8] && self.v[at..at + 8] == other.v[at..at + 8]
        })
    }

    /// The macroblock's samples as `I_PCM` writes them (never 0).
    fn pcm(&self, bits: &mut Bits, col: usize, row: usize) {
        for line in 0..16 {
            let at = (row * 16 + line) * WIDTH + col * 16;
            for &sample in &self.y[at..at + 16] {
                bits.byte(sample.max(1));
            }
        }
        for plane in [&self.u, &self.v] {
            for line in 0..8 {
                let at = (row * 8 + line) * (WIDTH / 2) + col * 8;
                for &sample in &plane[at..at + 8] {
                    bits.byte(sample.max(1));
                }
            }
        }
    }
}

/// The encoder's state: the reference picture and the frame numbers.
pub struct Encoder {
    reference: Option<Picture>,
    frame_num: u64,
    idr_id: u64,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    #[must_use]
    pub fn new() -> Self {
        Self {
            reference: None,
            frame_num: 0,
            idr_id: 0,
        }
    }

    /// Encodes `picture`; a keyframe when asked or when there is no
    /// reference. Answers the Annex B access unit and whether it is a
    /// keyframe.
    pub fn encode(
        &mut self,
        picture: &Picture,
        keyframe: bool,
        sequence: u64,
        capture_unix_us: u64,
    ) -> (Vec<u8>, bool) {
        let keyframe = keyframe || self.reference.is_none();
        let mut out = Vec::new();
        if keyframe {
            nal(&mut out, 3, 7, &sps());
            nal(&mut out, 3, 8, &pps());
        }
        nal(&mut out, 0, 6, &sei(sequence, capture_unix_us));
        let mut bits = Bits::default();
        bits.ue(0); // first_mb_in_slice
        bits.ue(if keyframe { 7 } else { 5 }); // I or P, every slice
        bits.ue(0); // pic_parameter_set_id
        if keyframe {
            self.frame_num = 0;
        } else {
            self.frame_num = (self.frame_num + 1) % (1 << LOG2_MAX_FRAME_NUM);
        }
        bits.bits(self.frame_num, LOG2_MAX_FRAME_NUM);
        if keyframe {
            bits.ue(self.idr_id % 65_536);
            self.idr_id += 1;
        } else {
            bits.bit(false); // num_ref_idx_active_override_flag
            bits.bit(false); // ref_pic_list_modification_flag_l0
        }
        if keyframe {
            bits.bit(false); // no_output_of_prior_pics_flag
            bits.bit(false); // long_term_reference_flag
        } else {
            bits.bit(false); // adaptive_ref_pic_marking_mode_flag
        }
        bits.se(0); // slice_qp_delta
        bits.ue(1); // disable_deblocking_filter_idc
        let reference = self.reference.take();
        let mut skipped = 0_u64;
        for row in 0..MB_ROWS {
            for col in 0..MB_COLS {
                let same = !keyframe
                    && reference
                        .as_ref()
                        .is_some_and(|reference| picture.mb_equal(reference, col, row));
                if same {
                    skipped += 1;
                    continue;
                }
                if !keyframe {
                    bits.ue(skipped);
                    skipped = 0;
                    bits.ue(5 + 25); // I_PCM in a P slice
                } else {
                    bits.ue(25); // I_PCM
                }
                bits.align_zero();
                picture.pcm(&mut bits, col, row);
            }
        }
        if !keyframe && skipped > 0 {
            bits.ue(skipped);
        }
        nal(
            &mut out,
            if keyframe { 3 } else { 2 },
            if keyframe { 5 } else { 1 },
            &bits.trailing(),
        );
        self.reference = Some(picture.clone());
        (out, keyframe)
    }
}

/// The frame number and capture time an access unit's SEI carries.
#[must_use]
pub fn read_sei(access_unit: &[u8]) -> Option<(u64, u64)> {
    nal_units(access_unit)
        .into_iter()
        .filter(|(kind, _)| *kind == 6)
        .find_map(|(_, ebsp)| {
            let rbsp = unescape(ebsp);
            let body = rbsp.get(2..34)?;
            (rbsp[0] == 5 && rbsp[1] == 32 && body[..16] == SEI_UUID).then(|| {
                let mut sequence = [0; 8];
                sequence.copy_from_slice(&body[16..24]);
                let mut at = [0; 8];
                at.copy_from_slice(&body[24..32]);
                (u64::from_be_bytes(sequence), u64::from_be_bytes(at))
            })
        })
}

// -- The picture -------------------------------------------------------------

/// 3 x 5 glyphs, one byte per row, bit 2 the left column.
fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        ':' => [0, 2, 0, 2, 0],
        '.' => [0, 0, 0, 0, 2],
        '-' => [0, 0, 7, 0, 0],
        '/' => [1, 1, 2, 4, 4],
        ' ' => [0; 5],
        _ => [7, 1, 2, 0, 2],
    }
}

/// Colour bars' (Y, U, V), BT.601 limited range.
const BARS: [(u8, u8, u8); 8] = [
    (180, 128, 128),
    (168, 44, 136),
    (145, 147, 44),
    (133, 63, 52),
    (63, 193, 204),
    (51, 109, 212),
    (28, 212, 120),
    (16, 128, 128),
];

fn fill(picture: &mut Picture, x0: usize, y0: usize, w: usize, h: usize, (y, u, v): (u8, u8, u8)) {
    for row in y0..(y0 + h).min(HEIGHT) {
        for col in x0..(x0 + w).min(WIDTH) {
            picture.y[row * WIDTH + col] = y;
        }
    }
    for row in (y0 / 2)..((y0 + h).min(HEIGHT) / 2) {
        for col in (x0 / 2)..((x0 + w).min(WIDTH) / 2) {
            picture.u[row * (WIDTH / 2) + col] = u;
            picture.v[row * (WIDTH / 2) + col] = v;
        }
    }
}

fn text(picture: &mut Picture, x: usize, y: usize, scale: usize, line: &str) {
    for (index, c) in line.chars().enumerate() {
        let rows = glyph(c);
        for (dy, bits) in rows.iter().enumerate() {
            for dx in 0..3 {
                if bits & (4 >> dx) != 0 {
                    fill(
                        picture,
                        x + (index * 4 + dx) * scale,
                        y + dy * scale,
                        scale,
                        scale,
                        (235, 128, 128),
                    );
                }
            }
        }
    }
}

/// Where a bounce over `span` is at step `step`.
fn bounce(step: u64, span: u64) -> usize {
    let period = span * 2;
    let at = step % period.max(1);
    usize::try_from(if at < span { at } else { period - at }).unwrap_or(0)
}

/// The test pattern at frame `frame`, captured at `unix_us`.
#[must_use]
pub fn render(label: &str, frame: u64, unix_us: u64) -> Picture {
    let mut picture = Picture::blank();
    for (index, colour) in BARS.iter().enumerate() {
        fill(&mut picture, index * 40, 64, 40, 128, *colour);
    }
    // The text panel, black.
    fill(&mut picture, 0, 0, WIDTH, 64, (16, 128, 128));
    let seconds = unix_us / 1_000_000;
    let clock = format!(
        "{:02}:{:02}:{:02}.{}",
        (seconds / 3_600) % 24,
        (seconds / 60) % 60,
        seconds % 60,
        (unix_us / 100_000) % 10
    );
    text(&mut picture, 4, 4, 2, &format!("{label} LIVE"));
    text(&mut picture, 4, 20, 3, &clock);
    text(&mut picture, 4, 42, 3, &format!("F {frame:07}"));
    // The bouncing box, over the bars.
    let x = bounce(frame * 5, (WIDTH - 32) as u64);
    let y = 64 + bounce(frame * 3, (HEIGHT - 64 - 32) as u64);
    fill(&mut picture, x, y, 32, 32, (235, 128, 128));
    fill(&mut picture, x + 8, y + 8, 16, 16, (82, 90, 240));
    picture
}

// -- Sharing ------------------------------------------------------------------

#[derive(Default)]
struct ShareCounters {
    pushed: AtomicU64,
    accepted: AtomicU64,
    dropped: AtomicU64,
    keyframes: AtomicU64,
    keyframes_wanted: AtomicU64,
    bytes: AtomicU64,
    viewers: AtomicU64,
    max_viewers: AtomicU64,
}

struct Share {
    generation: u64,
    started: Instant,
    stop: Arc<AtomicBool>,
    counters: Arc<ShareCounters>,
    ended: Arc<Mutex<Option<String>>>,
}

#[derive(Default)]
struct WatchStats {
    frames: u64,
    keyframes: u64,
    bad_payload: u64,
    gaps: u64,
    skipped_frames: u64,
    last_sequence: Option<u64>,
    first_frame_at: Option<u64>,
    latencies_ms: VecDeque<u64>,
    notices: u64,
    ended: Option<String>,
    ended_at: Option<u64>,
    sharer: String,
    width: u64,
    height: u64,
    bytes: u64,
    last_frame_at: Option<u64>,
    /// The longest wait between two frames, and how many waits were over a
    /// second (stalls).
    max_gap_ms: u64,
    stalls: u64,
    /// The encoding the publisher serves, when it said (`Serving`).
    serving: Option<String>,
}

struct Watching {
    id: u64,
    started: u64,
    stats: Arc<Mutex<WatchStats>>,
}

#[derive(Default)]
struct Video {
    share: Option<Share>,
    watching: Option<Watching>,
}

static VIDEO: Mutex<Option<Video>> = Mutex::new(None);

fn with_video<T>(f: impl FnOnce(&mut Video) -> T) -> T {
    let mut guard = VIDEO.lock_unpoisoned();
    f(guard.get_or_insert_with(Video::default))
}

fn share_json(share: &Share) -> Value {
    let c = &share.counters;
    json!({
        "live": share.ended.lock_unpoisoned().is_none() && !share.stop.load(Ordering::Acquire),
        "generation": share.generation.to_string(),
        "seconds": share.started.elapsed().as_secs(),
        "pushed": c.pushed.load(Ordering::Acquire),
        "accepted": c.accepted.load(Ordering::Acquire),
        "dropped": c.dropped.load(Ordering::Acquire),
        "keyframes": c.keyframes.load(Ordering::Acquire),
        "keyframesWanted": c.keyframes_wanted.load(Ordering::Acquire),
        "bytes": c.bytes.load(Ordering::Acquire),
        "viewers": c.viewers.load(Ordering::Acquire),
        "maxViewers": c.max_viewers.load(Ordering::Acquire),
        "ended": share.ended.lock_unpoisoned().clone(),
    })
}

/// Goes live in this device's call with the test pattern, labelled `label`,
/// at `fps` (1..=15).
pub async fn video_start(
    state: &DesktopState,
    label: &str,
    fps: u8,
    upload_estimate_bps: Option<u64>,
) -> Result<Value, String> {
    // A smaller upload than the network gives makes the share place viewers
    // under relaying viewers sooner: the relay tree under test.
    if let Some(upload) = upload_estimate_bps {
        let share = state.app().screen_share();
        let mut settings = share.relay_settings();
        settings.upload_estimate_bps = upload;
        share.set_relay_settings(settings);
    }
    if let Some(stats) = with_video(|video| video.share.as_ref().map(share_json))
        && stats["live"] == true
    {
        return Ok(json!({ "alreadyLive": true, "share": stats }));
    }
    hub_app::swarm_hooks::reset_screen_refusals();
    let fps = fps.clamp(1, 15);
    let share = state.app().screen_share();
    let session = share
        .start(ShareSettings {
            quality: ShareQuality {
                resolution: ShareResolution::P720,
                frame_rate: ShareFrameRate::Fps15,
                best_for: ShareBestFor::Text,
            },
            stream: StreamSettings {
                codec: AudioCodecProfile::H264_ANNEXB,
                width: WIDTH as u16,
                height: HEIGHT as u16,
                fps,
                audio: false,
                source: TrackKind::SCREEN,
                low: false,
            },
        })
        .await
        .map_err(|error| format!("screen_share_start: {error:?}"))?;
    let generation = session.generation;
    let stop = Arc::new(AtomicBool::new(false));
    let counters = Arc::new(ShareCounters::default());
    let ended = Arc::new(Mutex::new(None));
    let keyframe = Arc::new(AtomicBool::new(true));
    let target_fps = Arc::new(AtomicU64::new(u64::from(fps)));
    // The share's events: keyframe requests, targets, viewers, its end.
    {
        let mut events = session.events;
        let keyframe = Arc::clone(&keyframe);
        let counters = Arc::clone(&counters);
        let ended = Arc::clone(&ended);
        let stop = Arc::clone(&stop);
        let target_fps = Arc::clone(&target_fps);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                match event {
                    SharerEvent::KeyframeWanted { .. } => {
                        counters.keyframes_wanted.fetch_add(1, Ordering::AcqRel);
                        keyframe.store(true, Ordering::Release);
                    }
                    SharerEvent::Targets(targets) => {
                        target_fps.store(u64::from(targets.fps.clamp(1, fps)), Ordering::Release);
                    }
                    SharerEvent::Viewers(viewers) => {
                        let count = viewers.len() as u64;
                        counters.viewers.store(count, Ordering::Release);
                        counters.max_viewers.fetch_max(count, Ordering::AcqRel);
                    }
                    SharerEvent::Ended(end) => {
                        *ended.lock_unpoisoned() = Some(format!("{end:?}"));
                        break;
                    }
                    _ => {}
                }
            }
            stop.store(true, Ordering::Release);
        });
    }
    // The capture clock.
    {
        let app = Arc::clone(state.app());
        let stop = Arc::clone(&stop);
        let counters = Arc::clone(&counters);
        let ended = Arc::clone(&ended);
        let label = label.to_uppercase();
        tokio::spawn(async move {
            let mut encoder = Encoder::new();
            let mut frame: u64 = 0;
            let mut last_key = Instant::now();
            let started = Instant::now();
            while !stop.load(Ordering::Acquire) {
                let fps = target_fps.load(Ordering::Acquire).max(1);
                let unix_us = now_us();
                let picture = render(&label, frame, unix_us);
                let want_key =
                    keyframe.swap(false, Ordering::AcqRel) || last_key.elapsed() >= KEYFRAME_EVERY;
                let (payload, was_key) = encoder.encode(&picture, want_key, frame, unix_us);
                if was_key {
                    last_key = Instant::now();
                    counters.keyframes.fetch_add(1, Ordering::AcqRel);
                }
                counters.pushed.fetch_add(1, Ordering::AcqRel);
                let bytes = payload.len() as u64;
                let outcome = app.screen_share().push_frame(EncodedVideoFrame {
                    track: TrackKind::SCREEN,
                    encoding: 0,
                    temporal: 0,
                    keyframe: was_key,
                    capture_timestamp_us: u64::try_from(started.elapsed().as_micros())
                        .unwrap_or(u64::MAX),
                    capture_unix_us: unix_us,
                    codec: AudioCodecProfile::H264_ANNEXB,
                    payload,
                });
                match outcome {
                    Ok(PushOutcome::Accepted) => {
                        counters.accepted.fetch_add(1, Ordering::AcqRel);
                        counters.bytes.fetch_add(bytes, Ordering::AcqRel);
                    }
                    Ok(_) => {
                        counters.dropped.fetch_add(1, Ordering::AcqRel);
                        keyframe.store(true, Ordering::Release);
                    }
                    Err(error) => {
                        ended
                            .lock_unpoisoned()
                            .get_or_insert_with(|| format!("push: {error:?}"));
                        break;
                    }
                }
                frame += 1;
                tokio::time::sleep(Duration::from_millis(1_000 / fps)).await;
            }
        });
    }
    let record = Share {
        generation,
        started: Instant::now(),
        stop,
        counters,
        ended,
    };
    let answer = share_json(&record);
    with_video(|video| video.share = Some(record));
    Ok(json!({ "started": true, "share": answer }))
}

/// Stops the share; answers its counters.
pub async fn video_stop(state: &DesktopState) -> Result<Value, String> {
    let stats = with_video(|video| {
        video.share.take().map(|share| {
            share.stop.store(true, Ordering::Release);
            share_json(&share)
        })
    });
    let stopped = state.app().screen_share().stop(TrackKind::SCREEN).await;
    Ok(json!({
        "share": stats,
        "stopError": stopped.err().map(|error| format!("{error:?}")),
    }))
}

fn watch_json(watching: &Watching) -> Value {
    let stats = watching.stats.lock_unpoisoned();
    let mut sorted: Vec<u64> = stats.latencies_ms.iter().copied().collect();
    sorted.sort_unstable();
    let quantile = |q: f64| -> Option<u64> {
        if sorted.is_empty() {
            return None;
        }
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let index = ((sorted.len() - 1) as f64 * q).round() as usize;
        sorted.get(index).copied()
    };
    json!({
        "sharer": stats.sharer,
        "startedMs": watching.started,
        "firstFrameMs": stats.first_frame_at,
        "frames": stats.frames,
        "keyframes": stats.keyframes,
        "badPayload": stats.bad_payload,
        "gaps": stats.gaps,
        "skippedFrames": stats.skipped_frames,
        "lastSequence": stats.last_sequence,
        "latencyP50Ms": quantile(0.5),
        "latencyP95Ms": quantile(0.95),
        "bytes": stats.bytes,
        "lastFrameMs": stats.last_frame_at,
        "maxGapMs": stats.max_gap_ms,
        "stalls": stats.stalls,
        "serving": stats.serving,
        "notices": stats.notices,
        "ended": stats.ended,
        "endedMs": stats.ended_at,
        "width": stats.width,
        "height": stats.height,
    })
}

/// This device's share's relay tree: every viewer with its parent (`null`:
/// fed by this device) and depth.
#[must_use]
pub fn video_tree(state: &DesktopState) -> Value {
    let share = state.app().screen_share().state();
    let viewers: Vec<Value> = share
        .live
        .get(&TrackKind::SCREEN)
        .map(|live| {
            live.viewers
                .iter()
                .map(|viewer| {
                    json!({
                        "accountId": encode_id(viewer.peer.account_id.as_bytes()),
                        "deviceId": encode_id(viewer.peer.device_id.as_bytes()),
                        "parentDeviceId": viewer
                            .parent
                            .map(|parent| encode_id(parent.device_id.as_bytes())),
                        "depth": viewer.depth,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "live": share.live.contains_key(&TrackKind::SCREEN), "viewers": viewers,
        "refusedWithRoom": hub_app::swarm_hooks::screen_refusals() })
}

/// Who streams in this device's call now: `[{accountId, deviceId}]`.
#[must_use]
pub fn video_streams(state: &DesktopState) -> Value {
    let streams: Vec<Value> = state
        .app()
        .screen_share()
        .state()
        .streams
        .keys()
        .filter(|(_, track)| *track == TrackKind::SCREEN)
        .map(|(peer, _)| {
            json!({
                "accountId": encode_id(peer.account_id.as_bytes()),
                "deviceId": encode_id(peer.device_id.as_bytes()),
            })
        })
        .collect();
    json!({ "streams": streams })
}

fn select_streamer(
    peers: impl IntoIterator<Item = StreamPeer>,
    account: Option<&str>,
    device: Option<&str>,
) -> Option<StreamPeer> {
    peers.into_iter().find(|peer| {
        account.is_none_or(|id| encode_id(peer.account_id.as_bytes()) == id)
            && device.is_none_or(|id| encode_id(peer.device_id.as_bytes()) == id)
    })
}

/// Watches the screen of `sharer_account` (or the first screen live in the
/// call), counting what arrives.
pub async fn video_watch(
    state: &DesktopState,
    sharer_account: Option<&str>,
    sharer_device: Option<&str>,
    channel: Option<(&str, &str)>,
) -> Result<Value, String> {
    if let Some(current) = with_video(|video| video.watching.as_ref().map(watch_json))
        && current["ended"].is_null()
    {
        return Ok(json!({ "alreadyWatching": true, "watch": current }));
    }
    let share = state.app().screen_share();
    let peer = match channel {
        Some((space, channel)) => select_streamer(
            crate::state::swarm_coverage::live_screens(state, space, channel)?,
            sharer_account,
            sharer_device,
        ),
        None => select_streamer(
            share
                .state()
                .streams
                .keys()
                .filter(|(_, track)| *track == TrackKind::SCREEN)
                .map(|(peer, _)| *peer),
            sharer_account,
            sharer_device,
        ),
    }
    .ok_or_else(|| "video_no_stream".to_owned())?;
    let session = share
        .watch(
            peer,
            TrackKind::SCREEN,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await
        .map_err(|error| match error {
            hub_app::ScreenShareError::SharerUnreachable => "video_link_pending".to_owned(),
            _ => format!("screen_share_watch: {error:?}"),
        })?;
    let stats = Arc::new(Mutex::new(WatchStats {
        sharer: encode_id(peer.account_id.as_bytes()),
        ..WatchStats::default()
    }));
    let id = session.id;
    {
        let stats = Arc::clone(&stats);
        let app = Arc::clone(state.app());
        let mut events = session.events;
        tokio::spawn(async move {
            let mut decoded_since = 0_u16;
            let mut last_report = Instant::now();
            while let Some(event) = events.recv().await {
                let mut stats = stats.lock_unpoisoned();
                match event {
                    ViewerEvent::Frame(frame) => {
                        stats.frames += 1;
                        stats.bytes += frame.payload.len() as u64;
                        let at = now_ms();
                        if let Some(last) = stats.last_frame_at {
                            let gap = at.saturating_sub(last);
                            stats.max_gap_ms = stats.max_gap_ms.max(gap);
                            if gap > 1_000 {
                                stats.stalls += 1;
                            }
                        }
                        stats.last_frame_at = Some(at);
                        decoded_since = decoded_since.saturating_add(1);
                        if frame.keyframe {
                            stats.keyframes += 1;
                        }
                        stats.first_frame_at.get_or_insert_with(now_ms);
                        match read_sei(&frame.payload) {
                            Some((sequence, captured)) => {
                                if let Some(last) = stats.last_sequence
                                    && sequence != last + 1
                                {
                                    stats.gaps += 1;
                                    stats.skipped_frames += sequence.saturating_sub(last + 1);
                                }
                                stats.last_sequence = Some(sequence);
                                let latency = now_us().saturating_sub(captured) / 1_000;
                                if stats.latencies_ms.len() >= 2_000 {
                                    stats.latencies_ms.pop_front();
                                }
                                stats.latencies_ms.push_back(latency);
                            }
                            None => stats.bad_payload += 1,
                        }
                    }
                    ViewerEvent::Info(info) => {
                        if let Some(encoding) = info.encodings.as_slice().first() {
                            stats.width = u64::from(encoding.width);
                            stats.height = u64::from(encoding.height);
                        }
                    }
                    ViewerEvent::Notice(_) => stats.notices += 1,
                    ViewerEvent::Serving(serving) => {
                        stats.serving = Some(format!(
                            "encoding {:?} reason {}",
                            serving.encoding, serving.reason
                        ));
                    }
                    ViewerEvent::Ended(end) => {
                        stats.ended = Some(format!("{end:?}"));
                        stats.ended_at = Some(now_ms());
                        break;
                    }
                    _ => {}
                }
                drop(stats);
                if last_report.elapsed() >= Duration::from_secs(1) {
                    app.screen_share()
                        .report_decoder_queue(id, 0, decoded_since);
                    decoded_since = 0;
                    last_report = Instant::now();
                }
            }
            let mut stats = stats.lock_unpoisoned();
            if stats.ended.is_none() {
                stats.ended = Some("channel_closed".to_owned());
                stats.ended_at = Some(now_ms());
            }
        });
    }
    let watching = Watching {
        id,
        started: now_ms(),
        stats,
    };
    let answer = watch_json(&watching);
    with_video(|video| video.watching = Some(watching));
    Ok(json!({ "watching": true, "watch": answer }))
}

/// Stops watching; answers what arrived.
pub async fn video_unwatch(state: &DesktopState) -> Result<Value, String> {
    let Some((id, stats)) = with_video(|video| {
        video
            .watching
            .take()
            .map(|watching| (watching.id, watch_json(&watching)))
    }) else {
        return Ok(json!({ "watch": null }));
    };
    let stopped = state.app().screen_share().unwatch(id).await;
    Ok(json!({
        "watch": stats,
        "stopError": stopped.err().map(|error| format!("{error:?}")),
    }))
}

/// The share's and the watch's counters now.
#[must_use]
pub fn video_stats() -> Value {
    with_video(|video| {
        json!({
            "share": video.share.as_ref().map(share_json),
            "watch": video.watching.as_ref().map(watch_json),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_badge_can_start_a_watch_before_any_link_announces_the_stream() {
        use hub_core::ids::{AccountId, DeviceId};
        let first = StreamPeer {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
        };
        let second = StreamPeer {
            device_id: DeviceId::from_bytes([3; 32]),
            ..first
        };
        let account = encode_id(first.account_id.as_bytes());
        let device = encode_id(second.device_id.as_bytes());
        assert_eq!(
            select_streamer([first, second], Some(&account), Some(&device)),
            Some(second)
        );
        assert_eq!(
            select_streamer([first], Some(&account), Some(&device)),
            None
        );
    }

    /// Reads Exp-Golomb and fixed fields back, as a decoder's parser would.
    struct Reader<'a> {
        bytes: &'a [u8],
        at: usize,
    }

    impl Reader<'_> {
        fn bit(&mut self) -> u64 {
            let byte = self.bytes[self.at / 8];
            let bit = (byte >> (7 - self.at % 8)) & 1;
            self.at += 1;
            u64::from(bit)
        }

        fn bits(&mut self, count: u32) -> u64 {
            (0..count).fold(0, |value, _| (value << 1) | self.bit())
        }

        fn ue(&mut self) -> u64 {
            let mut zeros = 0;
            while self.bit() == 0 {
                zeros += 1;
            }
            (1 << zeros) - 1 + self.bits(zeros)
        }
    }

    #[test]
    fn exp_golomb_round_trips() {
        let mut bits = Bits::default();
        for value in [0, 1, 2, 3, 7, 24, 25, 30, 239, 65_535] {
            bits.ue(value);
        }
        let bytes = bits.trailing();
        let mut reader = Reader {
            bytes: &bytes,
            at: 0,
        };
        for value in [0, 1, 2, 3, 7, 24, 25, 30, 239, 65_535] {
            assert_eq!(reader.ue(), value);
        }
    }

    #[test]
    fn the_sps_names_the_picture_size() {
        let sps = sps();
        let mut reader = Reader { bytes: &sps, at: 0 };
        assert_eq!(reader.bits(8), 66);
        assert_eq!(reader.bits(8), 0xC0);
        assert_eq!(reader.bits(8), 30);
        assert_eq!(reader.ue(), 0);
        assert_eq!(reader.ue(), u64::from(LOG2_MAX_FRAME_NUM - 4));
        assert_eq!(reader.ue(), 2);
        assert_eq!(reader.ue(), 1);
        assert_eq!(reader.bit(), 0);
        assert_eq!(reader.ue(), (MB_COLS - 1) as u64);
        assert_eq!(reader.ue(), (MB_ROWS - 1) as u64);
    }

    #[test]
    fn a_keyframe_carries_parameter_sets_and_every_macroblock() {
        let mut encoder = Encoder::new();
        let picture = render("BZ00", 0, 1_700_000_000_000_000);
        let (unit, keyframe) = encoder.encode(&picture, false, 0, 1_700_000_000_000_000);
        assert!(keyframe, "the first frame has no reference");
        let kinds: Vec<u8> = nal_units(&unit).iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, vec![7, 8, 6, 5]);
        // Every macroblock's raw samples are there.
        assert!(unit.len() > MB_COLS * MB_ROWS * 384);
        assert_eq!(read_sei(&unit), Some((0, 1_700_000_000_000_000)));
    }

    #[test]
    fn a_p_frame_sends_only_what_moved() {
        let mut encoder = Encoder::new();
        let at = 1_700_000_000_000_000;
        let first = render("BZ00", 0, at);
        let _ = encoder.encode(&first, true, 0, at);
        let (same, keyframe) = encoder.encode(&first, false, 1, at);
        assert!(!keyframe);
        assert!(same.len() < 100, "an unchanged picture is all skips");
        let next = render("BZ00", 1, at + 66_000);
        let (moved, _) = encoder.encode(&next, false, 2, at + 66_000);
        let kinds: Vec<u8> = nal_units(&moved).iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, vec![6, 1]);
        assert!(moved.len() > 384, "the box and the counter moved");
        assert!(moved.len() < MB_COLS * MB_ROWS * 384 / 3);
        assert_eq!(read_sei(&moved), Some((2, at + 66_000)));
    }

    #[test]
    fn emulation_prevention_hides_start_codes() {
        let mut out = Vec::new();
        nal(&mut out, 0, 6, &[0, 0, 1, 0, 0, 0, 0, 3]);
        assert_eq!(&out[5..], &[0, 0, 3, 1, 0, 0, 3, 0, 0, 3, 3]);
        assert_eq!(unescape(&out[5..]), vec![0, 0, 1, 0, 0, 0, 0, 3]);
    }
}

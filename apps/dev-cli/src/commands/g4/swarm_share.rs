//! `g4 share`: a headless synthetic sharer for a fully automated swarm run
//! (`docs/operations/g4-real-network-kit.md`, "Swarm watch"). It sits muted
//! in a Space's voice channel like `g4 watch`, goes live through the
//! product's own share hub, and feeds it synthetic H.264-labelled frames
//! sized to the targets the share sets, a keyframe first and whenever the
//! share asks for one. Each frame's capture stamp is this machine's wall
//! clock in microseconds, so a bot on an NTP-synced machine can take its
//! one-way latency. Once a second it logs the relay tree and the targets to
//! `share-log.jsonl` in its directory. The payload is not a real picture: a
//! desktop viewer of this stream shows no image.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufWriter, Write},
    sync::Arc,
    time::Duration,
};

use clap::{Args, ValueEnum};
use hub_app::{
    EncodedVideoFrame, EncoderTargets, LiveAudioMediaHandle, LiveViewer, PushOutcome,
    ScreenShareUseCases, ShareBestFor, ShareEnd, ShareFrameRate, ShareQuality, ShareResolution,
    ShareSettings, SharerEvent, SharerNotice, StreamSettings, TrackKind,
};
use hub_core::{limits::VIDEO_FRAME_PAYLOAD_MAX_BYTES, wire::AudioCodecProfile};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, Interval, MissedTickBehavior, interval, sleep_until},
};

use super::{
    G4Error, ms_since, stopped,
    swarm::{
        Bot, BotHeader, SwarmArgs, every_second, stop_on_ctrl_c, take_seat, unix_us, write_result,
    },
};
use crate::commands::encode_id;

/// The per-second log of the tree and the targets.
pub const SHARE_LOG_FILE: &str = "share-log.jsonl";
/// What the result says the capture stamps are.
pub const CAPTURE_CLOCK_UNIX_US: &str = "unix-us";
/// A keyframe is this many times a frame's share of the bitrate.
const KEYFRAME_FACTOR: usize = 4;
/// The smallest frame the encoder hands over.
const MIN_FRAME_BYTES: usize = 64;
/// Most target changes a result lists.
const MAX_TARGET_CHANGES: usize = 500;

#[derive(Debug, Args)]
pub struct ShareArgs {
    #[command(flatten)]
    pub swarm: SwarmArgs,
    /// The Go Live quality the share asks for.
    #[arg(long, value_enum, default_value = "1080p30")]
    pub quality: QualityArg,
}

/// The Go Live modal's qualities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum QualityArg {
    #[value(name = "720p30")]
    P720Fps30,
    #[value(name = "720p60")]
    P720Fps60,
    #[value(name = "1080p30")]
    P1080Fps30,
    #[value(name = "1080p60")]
    P1080Fps60,
    #[value(name = "1440p30")]
    P1440Fps30,
}

impl QualityArg {
    const fn quality(self) -> ShareQuality {
        let (resolution, frame_rate) = match self {
            Self::P720Fps30 => (ShareResolution::P720, ShareFrameRate::Fps30),
            Self::P720Fps60 => (ShareResolution::P720, ShareFrameRate::Fps60),
            Self::P1080Fps30 => (ShareResolution::P1080, ShareFrameRate::Fps30),
            Self::P1080Fps60 => (ShareResolution::P1080, ShareFrameRate::Fps60),
            Self::P1440Fps30 => (ShareResolution::P1440, ShareFrameRate::Fps30),
        };
        ShareQuality {
            resolution,
            frame_rate,
            best_for: ShareBestFor::Motion,
        }
    }
}

const fn resolution_name(resolution: ShareResolution) -> &'static str {
    match resolution {
        ShareResolution::P360 => "360p",
        ShareResolution::P720 => "720p",
        ShareResolution::P1080 => "1080p",
        ShareResolution::P1440 => "1440p",
        ShareResolution::Source => "source",
    }
}

const fn share_end_name(end: ShareEnd) -> &'static str {
    match end {
        ShareEnd::Stopped => "stopped",
        ShareEnd::ListenStanding => "listen-standing",
        ShareEnd::CallLeft => "call-left",
        ShareEnd::AppLocked => "app-locked",
    }
}

const fn notice_name(notice: SharerNotice) -> &'static str {
    match notice {
        SharerNotice::PathPressure => "path-pressure",
        SharerNotice::RelayPressure => "relay-pressure",
        SharerNotice::ViewerSkips => "viewer-skips",
        SharerNotice::RelayBudget => "relay-budget",
    }
}

/// One viewer in the relay tree, as the sharer placed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeViewer {
    pub account_id: String,
    /// The relaying viewer's account id; `None` when the sharer feeds it.
    pub parent_account_id: Option<String>,
    pub depth: u8,
}

impl TreeViewer {
    fn new(viewer: &LiveViewer) -> Self {
        Self {
            account_id: encode_id(viewer.peer.account_id.as_bytes()),
            parent_account_id: viewer
                .parent
                .map(|parent| encode_id(parent.account_id.as_bytes())),
            depth: viewer.depth,
        }
    }
}

/// One target change the share made.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TargetChange {
    pub at_ms: u64,
    pub bitrate_bps: u32,
    pub fps: u8,
    pub resolution: String,
}

impl TargetChange {
    fn new(at_ms: u64, targets: EncoderTargets) -> Self {
        Self {
            at_ms,
            bitrate_bps: targets.bitrate_bps,
            fps: targets.fps,
            resolution: resolution_name(targets.resolution).to_owned(),
        }
    }
}

/// One line of `share-log.jsonl`.
#[derive(Serialize)]
struct ShareSample<'a> {
    at_ms: u64,
    unix_ms: u64,
    bitrate_bps: u32,
    fps: u8,
    resolution: &'static str,
    frames_pushed: u64,
    frames_dropped: u64,
    viewers: &'a [TreeViewer],
}

/// The sharer's `result.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShareResult {
    #[serde(flatten)]
    pub header: BotHeader,
    pub join_ms: Option<u64>,
    pub measured_ms: u64,
    pub interrupted: bool,
    pub error: Option<String>,
    /// What the frames' capture stamps count: `unix-us`.
    pub capture_clock: String,
    pub quality: String,
    pub generation: Option<u64>,
    pub frames_pushed: u64,
    pub frames_dropped: u64,
    pub keyframes_pushed: u64,
    pub bytes_pushed: u64,
    pub keyframes_wanted: u64,
    pub targets: Vec<TargetChange>,
    pub notices: BTreeMap<String, u64>,
    pub end: Option<String>,
    pub max_viewers: usize,
    /// The tree at the end, as the sharer placed it.
    pub viewers: Vec<TreeViewer>,
}

/// Everything the sharer counted.
#[derive(Default)]
struct ShareRecord {
    join_ms: Option<u64>,
    measured_ms: u64,
    generation: Option<u64>,
    frames_pushed: u64,
    frames_dropped: u64,
    keyframes_pushed: u64,
    bytes_pushed: u64,
    keyframes_wanted: u64,
    targets: Vec<TargetChange>,
    notices: BTreeMap<String, u64>,
    end: Option<String>,
    max_viewers: usize,
    viewers: Vec<TreeViewer>,
}

pub async fn run_share(args: ShareArgs) -> Result<(), G4Error> {
    let mut bot = Bot::start(&args.swarm, "share").await?;
    let stop = Arc::new(watch::Sender::new(false));
    let interrupter = stop_on_ctrl_c(&stop);
    let mut record = ShareRecord::default();
    let measured = Box::pin(measure(&mut bot, &args, &stop, &mut record)).await;
    interrupter.abort();
    let Bot { node, dir, header } = bot;
    node.shutdown().await;
    let result = ShareResult {
        header,
        join_ms: record.join_ms,
        measured_ms: record.measured_ms,
        interrupted: *stop.borrow(),
        error: measured.as_ref().err().map(ToString::to_string),
        capture_clock: CAPTURE_CLOCK_UNIX_US.to_owned(),
        quality: args
            .quality
            .to_possible_value()
            .map_or_else(String::new, |value| value.get_name().to_owned()),
        generation: record.generation,
        frames_pushed: record.frames_pushed,
        frames_dropped: record.frames_dropped,
        keyframes_pushed: record.keyframes_pushed,
        bytes_pushed: record.bytes_pushed,
        keyframes_wanted: record.keyframes_wanted,
        targets: record.targets,
        notices: record.notices,
        end: record.end,
        max_viewers: record.max_viewers,
        viewers: record.viewers,
    };
    write_result(&dir, &result)?;
    println!(
        "g4: shared {} frames ({} dropped), at most {} viewer(s), {} at the end",
        result.frames_pushed,
        result.frames_dropped,
        result.max_viewers,
        result.viewers.len()
    );
    measured
}

/// Sits in the channel, goes live and feeds the share until the run's end.
async fn measure(
    bot: &mut Bot,
    args: &ShareArgs,
    stop: &watch::Sender<bool>,
    record: &mut ShareRecord,
) -> Result<(), G4Error> {
    let mut setup_stop = stop.subscribe();
    let seat = take_seat(&mut bot.node, &args.swarm, &mut setup_stop).await?;
    record.join_ms = Some(seat.join_ms);
    let shared = async {
        let mut log = BufWriter::new(File::create(bot.dir.join(SHARE_LOG_FILE))?);
        let quality = args.quality.quality();
        let (width, height) = quality.resolution.size_cap();
        let settings = ShareSettings {
            quality,
            stream: StreamSettings {
                codec: AudioCodecProfile::H264_ANNEXB,
                width,
                height,
                fps: quality.frame_rate.fps(),
                audio: false,
                source: TrackKind::SCREEN,
                low: false,
            },
        };
        let screen = bot.node.app.screen_share();
        let session = screen.start(settings).await?;
        record.generation = Some(session.generation);
        println!("g4: live, generation {}", session.generation);
        let start = Instant::now();
        let feed = Feed {
            screen: &screen,
            media: &seat.media,
            start,
            deadline: start + Duration::from_secs(bot.header.planned_duration_s),
        };
        let fed = feed
            .run(session.events, quality, stop.subscribe(), &mut log, record)
            .await;
        record.measured_ms = ms_since(start);
        if record.end.is_none() {
            let _ = screen.stop(TrackKind::SCREEN).await;
        }
        log.flush()?;
        fed
    }
    .await;
    seat.leave(&bot.node);
    shared
}

/// The synthetic encoder behind one share.
struct Feed<'a> {
    screen: &'a ScreenShareUseCases,
    media: &'a LiveAudioMediaHandle,
    start: Instant,
    deadline: Instant,
}

impl Feed<'_> {
    /// Pushes frames, follows the share's events and logs the tree once a
    /// second, until the share or the run ends.
    async fn run(
        &self,
        mut events: mpsc::Receiver<SharerEvent>,
        quality: ShareQuality,
        mut stop: watch::Receiver<bool>,
        log: &mut BufWriter<File>,
        record: &mut ShareRecord,
    ) -> Result<(), G4Error> {
        let mut targets = EncoderTargets {
            encoding: 0,
            bitrate_bps: quality.target_bps(),
            fps: quality.frame_rate.fps(),
            resolution: quality.resolution,
        };
        record.targets.push(TargetChange::new(0, targets));
        let mut frames = frame_ticks(targets.fps);
        let mut second = every_second();
        let mut keyframe = true;
        loop {
            tokio::select! {
                biased;
                () = stopped(&mut stop) => return Ok(()),
                () = sleep_until(self.deadline) => return Ok(()),
                event = events.recv() => match event {
                    None => return Err("the share hub went away".into()),
                    Some(SharerEvent::Targets(next)) => {
                        if next.fps != targets.fps {
                            frames = frame_ticks(next.fps);
                        }
                        targets = next;
                        if record.targets.len() < MAX_TARGET_CHANGES {
                            record.targets.push(TargetChange::new(ms_since(self.start), next));
                        }
                    }
                    Some(SharerEvent::KeyframeWanted { .. }) => {
                        keyframe = true;
                        record.keyframes_wanted += 1;
                    }
                    Some(SharerEvent::Notice(notice)) => {
                        *record
                            .notices
                            .entry(notice_name(notice).to_owned())
                            .or_default() += 1;
                    }
                    Some(SharerEvent::Viewers(viewers)) => {
                        record.max_viewers = record.max_viewers.max(viewers.len());
                    }
                    // The bot never grants drawing or control, so those events
                    // carry nothing to record.
                    Some(
                        SharerEvent::Drawers(_)
                        | SharerEvent::Stroke(_)
                        | SharerEvent::Controls { .. }
                        | SharerEvent::ControlEnded(_)
                        | SharerEvent::ControlBlocked(_),
                    ) => {}
                    Some(SharerEvent::Ended(end)) => {
                        println!("g4: the share ended: {}", share_end_name(end));
                        record.end = Some(share_end_name(end).to_owned());
                        return Ok(());
                    }
                },
                _ = frames.tick() => {
                    keyframe = self.push(targets, keyframe, record);
                }
                _ = second.tick() => {
                    // The bot plays nothing: what the voice session hands it is dropped.
                    while self.media.try_next_playout().is_some() {}
                    self.log_second(targets, log, record)?;
                }
            }
        }
    }

    /// Pushes one frame; returns whether the next must be a keyframe.
    fn push(&self, targets: EncoderTargets, keyframe: bool, record: &mut ShareRecord) -> bool {
        let fps = usize::from(targets.fps.max(1));
        let share = usize::try_from(targets.bitrate_bps / 8).unwrap_or(usize::MAX) / fps;
        let factor = if keyframe { KEYFRAME_FACTOR } else { 1 };
        let bytes = share
            .saturating_mul(factor)
            .clamp(MIN_FRAME_BYTES, VIDEO_FRAME_PAYLOAD_MAX_BYTES);
        let frame = EncodedVideoFrame {
            track: TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            keyframe,
            capture_timestamp_us: unix_us(),
            capture_unix_us: 0,
            codec: AudioCodecProfile::H264_ANNEXB,
            payload: vec![0x5a; bytes],
        };
        match self.screen.push_frame(frame) {
            Ok(PushOutcome::Accepted) => {
                record.frames_pushed += 1;
                record.bytes_pushed += bytes as u64;
                if keyframe {
                    record.keyframes_pushed += 1;
                }
                false
            }
            Ok(PushOutcome::Dropped) | Err(_) => {
                record.frames_dropped += 1;
                true
            }
        }
    }

    /// Writes one line of the tree and the targets to the share log.
    fn log_second(
        &self,
        targets: EncoderTargets,
        log: &mut BufWriter<File>,
        record: &mut ShareRecord,
    ) -> Result<(), G4Error> {
        let viewers: Vec<TreeViewer> = self
            .screen
            .state()
            .live
            .get(&hub_app::TrackKind::SCREEN)
            .map(|live| live.viewers.iter().map(TreeViewer::new).collect())
            .unwrap_or_default();
        record.max_viewers = record.max_viewers.max(viewers.len());
        let sample = ShareSample {
            at_ms: ms_since(self.start),
            unix_ms: unix_us() / 1_000,
            bitrate_bps: targets.bitrate_bps,
            fps: targets.fps,
            resolution: resolution_name(targets.resolution),
            frames_pushed: record.frames_pushed,
            frames_dropped: record.frames_dropped,
            viewers: &viewers,
        };
        serde_json::to_writer(&mut *log, &sample)?;
        log.write_all(b"\n")?;
        record.viewers = viewers;
        Ok(())
    }
}

/// One tick per frame at `fps`, a late one skipped.
fn frame_ticks(fps: u8) -> Interval {
    let mut ticks = interval(Duration::from_micros(1_000_000 / u64::from(fps.max(1))));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g4_share_qualities_match_the_go_live_presets() {
        let quality = QualityArg::P1080Fps30.quality();
        assert_eq!(quality.resolution, ShareResolution::P1080);
        assert_eq!(quality.frame_rate.fps(), 30);
        assert_eq!(QualityArg::P720Fps60.quality().frame_rate.fps(), 60);
        assert_eq!(
            QualityArg::P1440Fps30
                .to_possible_value()
                .map(|value| value.get_name().to_owned()),
            Some("1440p30".to_owned())
        );
    }
}

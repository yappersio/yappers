//! `g4 watch`: one headless viewer of a swarm (`docs/operations/g4-real-network-kit.md`,
//! "Swarm watch"). It sits muted in a Space's voice channel, watches a live
//! screen share through the product's own share hub -- relaying it to the
//! viewers the sharer places under it, as the desktop does -- and measures
//! what arrives: frame rate, bitrate, keyframe spacing, sequence gaps,
//! arrival jitter, time to the first frame, and, against a `g4 share`
//! sharer's wall-clock capture stamps, one-way latency. Once a second it
//! reads its own place in the relay tree and its parent link's path and
//! round-trip time. A watch that ends full, lost or with the stream is
//! started again after a random moment and a growing pause, until the run's
//! end.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufWriter, Write},
    sync::Arc,
    time::Duration,
};

use clap::Args;
use hub_app::{
    LiveAudioMediaHandle, ScreenShareState, ScreenShareUseCases, StreamInfo, StreamPeer, TrackKind,
    VideoDecoders, ViewerEvent, ViewerFrame, ViewerNotice, WatchEnd, WatchParent, WatchSession,
    WatchStatus,
};
use hub_core::wire::AudioCodecProfile;
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::HubTransportPath;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use super::{
    G4Error, MEASURING_FLAG, ms_since, stopped,
    swarm::{
        Bot, BotHeader, Spread, SwarmArgs, every_second, stop_on_ctrl_c, take_seat, unix_us,
        write_result,
    },
};
use crate::commands::encode_id;

/// Every frame's arrival, with `--trace`.
const TRACE_FILE: &str = "frames.csv";
/// The pause before the first watch again, doubled after each watch that
/// got no frame, up to the most.
const REWATCH_FIRST: Duration = Duration::from_secs(1);
const REWATCH_MOST: Duration = Duration::from_secs(16);
/// A watch again first waits a random moment below this many
/// milliseconds, so bots that lost their watch together come back apart.
const REWATCH_JITTER_MS: u64 = 1_500;
/// A capture stamp this close to this machine's clock is taken for a wall
/// clock one, so the frame's one-way latency counts.
const WALL_CLOCK_WINDOW_US: u64 = 60_000_000;
/// Most watch attempts a result lists; later ones are only counted.
const MAX_ATTEMPTS: usize = 500;

#[derive(Debug, Args)]
pub struct WatchArgs {
    #[command(flatten)]
    pub swarm: SwarmArgs,
    /// The sharer to watch, by the start of its account id in hex; the
    /// first stream announced in the call when left out.
    #[arg(long)]
    pub sharer: Option<String>,
    /// Writes every frame's arrival to frames.csv in the bot's directory.
    #[arg(long)]
    pub trace: bool,
}

/// One bot's `result.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatchResult {
    #[serde(flatten)]
    pub header: BotHeader,
    /// From the start to sitting in the voice channel.
    pub join_ms: Option<u64>,
    /// From sitting in the channel to the end.
    pub measured_ms: u64,
    pub interrupted: bool,
    pub error: Option<String>,
    pub sharer_account_id: Option<String>,
    /// The stream as its last info described it.
    pub stream: Option<StreamReport>,
    pub frames: FrameReport,
    /// Every watch started, in order.
    pub attempts: Vec<AttemptReport>,
    pub attempts_total: u64,
    /// How the watches ended, by reason.
    pub ends: BTreeMap<String, u64>,
    /// Watches the share hub refused to start.
    pub watch_errors: u64,
    pub notices: NoticeReport,
    /// Seconds the parent link spent on each path, while placed.
    pub path_seconds: BTreeMap<String, u64>,
    pub parent_rtt_ms: Spread,
    /// The bot's place in the tree and its counters, once a second.
    pub samples: Vec<StatusSample>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StreamReport {
    pub generation: u64,
    pub codec: String,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FrameReport {
    pub frames: u64,
    pub keyframes: u64,
    pub bytes: u64,
    /// Places where the frame numbers jumped, and the frames they skipped.
    pub sequence_gaps: u64,
    pub frames_missing: u64,
    /// Frames each second, while a watch delivered.
    pub fps: Spread,
    pub bitrate_bps: Spread,
    pub keyframe_interval_ms: Spread,
    /// How much later or earlier than its capture spacing each frame came
    /// after the one before it.
    pub jitter_us: Spread,
    /// Arrival on this clock minus a wall-clock capture stamp: one-way
    /// latency only when both machines' clocks are synced and the sharer
    /// stamps wall-clock time, as `g4 share` does.
    pub latency_us: Spread,
    /// Frames whose stamp was ahead of this clock: a clock skew.
    pub latency_negative: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttemptReport {
    /// Since the measurement started.
    pub started_ms: u64,
    pub sharer_account_id: String,
    /// Since this watch started.
    pub info_ms: Option<u64>,
    pub first_frame_ms: Option<u64>,
    pub first_keyframe_ms: Option<u64>,
    pub frames: u64,
    pub end: Option<String>,
    pub ended_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct NoticeReport {
    pub reconnecting: u64,
    pub catching_up: u64,
}

/// The bot's own watch status at one second.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StatusSample {
    pub at_ms: u64,
    /// The parent's account id; the sharer's when it feeds this bot itself.
    pub parent_account_id: Option<String>,
    pub parent_is_sharer: bool,
    pub depth: Option<u8>,
    pub children: Vec<String>,
    pub measured_bps: Option<u64>,
    pub parent_path: Option<String>,
    pub parent_rtt_ms: Option<u64>,
    pub received_frames: u64,
    pub received_bytes: u64,
    pub skipped_frames: u64,
    pub late_frames: u64,
    pub reparents: u32,
    pub relayed_frames: u64,
    pub relay_dropped: u64,
    pub relay_skips: u64,
}

impl StatusSample {
    fn new(at_ms: u64, status: &WatchStatus) -> Self {
        let parent = status.parent.map(|parent| match parent {
            WatchParent::Sharer => status.sharer,
            WatchParent::Relay(relay) => relay,
        });
        let totals = status.totals;
        Self {
            at_ms,
            parent_account_id: parent.map(|parent| encode_id(parent.account_id.as_bytes())),
            parent_is_sharer: status.parent == Some(WatchParent::Sharer),
            depth: status.depth,
            children: status
                .children
                .iter()
                .map(|child| encode_id(child.account_id.as_bytes()))
                .collect(),
            measured_bps: status.measured_bps,
            parent_path: status.parent_path.map(|path| path_name(path).to_owned()),
            parent_rtt_ms: status
                .parent_rtt
                .map(|rtt| u64::try_from(rtt.as_millis()).unwrap_or(u64::MAX)),
            received_frames: totals.received_frames,
            received_bytes: totals.received_bytes,
            skipped_frames: totals.skipped_frames,
            late_frames: totals.late_frames,
            reparents: totals.reparents,
            relayed_frames: totals.relayed_frames,
            relay_dropped: totals.relay_dropped,
            relay_skips: totals.relay_skips,
        }
    }
}

pub const fn path_name(path: HubTransportPath) -> &'static str {
    match path {
        HubTransportPath::Direct => "direct",
        HubTransportPath::Relay => "relay",
        HubTransportPath::Unknown => "unknown",
    }
}

pub const fn end_name(end: WatchEnd) -> &'static str {
    match end {
        WatchEnd::StreamEnded => "stream-ended",
        WatchEnd::Full => "full",
        WatchEnd::NotLive => "not-live",
        WatchEnd::UnsupportedCodec => "unsupported-codec",
        WatchEnd::Unavailable => "unavailable",
        WatchEnd::LinkLost => "link-lost",
        WatchEnd::Blocked => "blocked",
        WatchEnd::Stopped => "stopped",
        WatchEnd::CallLeft => "call-left",
        WatchEnd::AppLocked => "app-locked",
    }
}

/// Whether a watch that ended so is worth starting again.
const fn rewatches(end: WatchEnd) -> bool {
    matches!(
        end,
        WatchEnd::StreamEnded
            | WatchEnd::Full
            | WatchEnd::NotLive
            | WatchEnd::Unavailable
            | WatchEnd::LinkLost
    )
}

pub fn codec_name(codec: AudioCodecProfile) -> &'static str {
    match codec {
        AudioCodecProfile::H264_ANNEXB => "h264",
        AudioCodecProfile::VP8 => "vp8",
        _ => "other",
    }
}

/// The decoders a watch of a `codec` stream names: that codec's.
fn decoders_for(codec: AudioCodecProfile) -> VideoDecoders {
    [VideoDecoders::H264_ANNEXB, VideoDecoders::VP8]
        .into_iter()
        .find(|decoders| decoders.decodes(codec))
        .unwrap_or(VideoDecoders::H264_ANNEXB | VideoDecoders::VP8)
}

/// The stream to watch among those announced: `wanted`'s, by the start of
/// its sharer's account id, else the first.
fn pick_stream(
    state: &ScreenShareState,
    wanted: Option<&str>,
) -> Option<(StreamPeer, TrackKind, StreamInfo)> {
    state
        .streams
        .iter()
        .find(|((sharer, _), _)| {
            wanted.is_none_or(|wanted| {
                encode_id(sharer.account_id.as_bytes()).starts_with(&wanted.to_ascii_lowercase())
            })
        })
        .map(|((sharer, track), info)| (*sharer, *track, info.clone()))
}

pub async fn run_watch(args: WatchArgs) -> Result<(), G4Error> {
    let mut bot = Bot::start(&args.swarm, "watch").await?;
    let flag = bot.dir.join(MEASURING_FLAG);
    let _ = fs::remove_file(&flag);
    let stop = Arc::new(watch::Sender::new(false));
    let interrupter = stop_on_ctrl_c(&stop);
    let mut recorder = Recorder::default();
    let measured = Box::pin(measure(&mut bot, &args, &stop, &mut recorder)).await;
    interrupter.abort();
    let Bot { node, dir, header } = bot;
    node.shutdown().await;
    let _ = fs::remove_file(&flag);
    let result = recorder.into_result(header, measured.as_ref().err(), *stop.borrow());
    write_result(&dir, &result)?;
    println!(
        "g4: result in {}",
        dir.join(super::swarm::RESULT_FILE).display()
    );
    print_summary(&result);
    measured
}

/// Sits in the channel and watches until the run's end.
async fn measure(
    bot: &mut Bot,
    args: &WatchArgs,
    stop: &watch::Sender<bool>,
    recorder: &mut Recorder,
) -> Result<(), G4Error> {
    let mut setup_stop = stop.subscribe();
    let seat = take_seat(&mut bot.node, &args.swarm, &mut setup_stop).await?;
    recorder.join_ms = Some(seat.join_ms);
    let measured = async {
        fs::write(bot.dir.join(MEASURING_FLAG), b"measuring\n")?;
        if args.trace {
            let mut trace = BufWriter::new(File::create(bot.dir.join(TRACE_FILE))?);
            trace.write_all(
                b"attempt,sequence,keyframe,bytes,arrival_ms,capture_us,arrival_unix_us\n",
            )?;
            recorder.trace = Some(trace);
        }
        let start = Instant::now();
        let run = Run {
            screen: bot.node.app.screen_share(),
            media: &seat.media,
            start,
            deadline: start + Duration::from_secs(bot.header.planned_duration_s),
        };
        recorder
            .run(&run, args.sharer.as_deref(), stop.subscribe())
            .await;
        Ok::<(), G4Error>(())
    }
    .await;
    if let Some(mut trace) = recorder.trace.take()
        && let Err(error) = trace.flush()
    {
        eprintln!("g4: writing {TRACE_FILE} failed: {error}");
    }
    seat.leave(&bot.node);
    measured
}

/// The run a bot measures: its share hub and voice media, and its start
/// and end.
struct Run<'a> {
    screen: ScreenShareUseCases,
    media: &'a LiveAudioMediaHandle,
    start: Instant,
    deadline: Instant,
}

/// What one watch is measuring now.
struct Attempt {
    started: Instant,
    report: AttemptReport,
    /// The last frame's arrival on the monotonic clock and its capture
    /// stamp, both in microseconds.
    last_frame: Option<(u64, u64)>,
    last_sequence: Option<u64>,
    last_keyframe_ms: Option<u64>,
}

/// Everything a bot measured.
#[derive(Default)]
struct Recorder {
    join_ms: Option<u64>,
    measured_ms: u64,
    sharer: Option<String>,
    stream: Option<StreamReport>,
    report: FrameReport,
    attempts: Vec<AttemptReport>,
    attempts_total: u64,
    ends: BTreeMap<String, u64>,
    watch_errors: u64,
    notices: NoticeReport,
    path_seconds: BTreeMap<String, u64>,
    samples: Vec<StatusSample>,
    fps: Vec<u64>,
    bitrates: Vec<u64>,
    keyframe_intervals: Vec<u64>,
    jitter: Vec<u64>,
    latency: Vec<u64>,
    second_frames: u64,
    second_bytes: u64,
    trace: Option<BufWriter<File>>,
    trace_error: Option<String>,
}

impl Recorder {
    async fn run(&mut self, run: &Run<'_>, wanted: Option<&str>, mut stop: watch::Receiver<bool>) {
        let screen = &run.screen;
        let mut streams = screen.subscribe();
        let mut pause = REWATCH_FIRST;
        println!(
            "g4: measuring for {} s",
            run.deadline.duration_since(run.start).as_secs()
        );
        loop {
            let Some(stream) = wait_stream(&mut streams, wanted, &mut stop, run.deadline).await
            else {
                break;
            };
            let decoders = decoders_for(stream.2.codec().unwrap_or(AudioCodecProfile::H264_ANNEXB));
            let session = match screen
                .watch(stream.0, stream.1, decoders, hub_app::WatchAsk::MAIN)
                .await
            {
                Ok(session) => session,
                Err(error) => {
                    eprintln!("g4: the watch did not start ({error})");
                    self.watch_errors += 1;
                    if !rest(&mut pause, false, &mut stop, run.deadline).await {
                        break;
                    }
                    continue;
                }
            };
            let sharer = encode_id(stream.0.account_id.as_bytes());
            println!("g4: watching {sharer}");
            self.sharer = Some(sharer.clone());
            let attempt = Attempt {
                started: Instant::now(),
                report: AttemptReport {
                    started_ms: ms_since(run.start),
                    sharer_account_id: sharer,
                    info_ms: None,
                    first_frame_ms: None,
                    first_keyframe_ms: None,
                    frames: 0,
                    end: None,
                    ended_ms: None,
                },
                last_frame: None,
                last_sequence: None,
                last_keyframe_ms: None,
            };
            let watch_id = session.id;
            let (end, report) = self.watch_one(run, session, attempt, &mut stop).await;
            let delivered = report.frames > 0;
            self.attempts_total += 1;
            if self.attempts.len() < MAX_ATTEMPTS {
                self.attempts.push(report);
            }
            let Some(end) = end else {
                // The run's end: the watch stops here.
                let _ = screen.unwatch(watch_id).await;
                break;
            };
            println!("g4: the watch ended: {}", end_name(end));
            if !rewatches(end) || !rest(&mut pause, delivered, &mut stop, run.deadline).await {
                break;
            }
        }
        self.measured_ms = ms_since(run.start);
    }

    /// Reads one watch's events until it ends (`Some`) or the run does
    /// (`None`), sampling its status once a second.
    async fn watch_one(
        &mut self,
        run: &Run<'_>,
        mut session: WatchSession,
        mut attempt: Attempt,
        stop: &mut watch::Receiver<bool>,
    ) -> (Option<WatchEnd>, AttemptReport) {
        let mut tick = every_second();
        self.second_frames = 0;
        self.second_bytes = 0;
        let end = loop {
            tokio::select! {
                biased;
                () = stopped(stop) => break None,
                () = sleep_until(run.deadline) => break None,
                event = session.events.recv() => match event {
                    // The hub went away without a word: as a lost link.
                    None => break Some(WatchEnd::LinkLost),
                    Some(ViewerEvent::Info(info)) => self.info(&mut attempt, info),
                    Some(ViewerEvent::Frame(frame)) => self.frame(&mut attempt, &frame, run.start),
                    Some(ViewerEvent::Notice(ViewerNotice::Reconnecting)) => {
                        self.notices.reconnecting += 1;
                    }
                    Some(ViewerEvent::Notice(ViewerNotice::CatchingUp)) => {
                        self.notices.catching_up += 1;
                    }
                    // Which hub serves the bot is a route detail the watch report does not track.
                    Some(ViewerEvent::Serving(_)) => {}
                    // The bot never draws, so drawing events are not part of the watch report.
                    Some(ViewerEvent::Draw(_) | ViewerEvent::Stroke(_) | ViewerEvent::Control(_)) => {}
                    Some(ViewerEvent::Ended(end)) => break Some(end),
                },
                _ = tick.tick() => {
                    // The bot plays nothing: what the voice session hands it is dropped.
                    while run.media.try_next_playout().is_some() {}
                    if attempt.report.first_frame_ms.is_some() {
                        self.fps.push(self.second_frames);
                        self.bitrates.push(self.second_bytes.saturating_mul(8));
                    }
                    self.second_frames = 0;
                    self.second_bytes = 0;
                    if let Some(status) = run.screen.watch_status(session.id).await {
                        self.sample(StatusSample::new(ms_since(run.start), &status));
                    }
                }
            }
        };
        attempt.report.end = end.map(|end| end_name(end).to_owned());
        attempt.report.ended_ms = end.map(|_| ms_since(attempt.started));
        if let Some(end) = end {
            *self.ends.entry(end_name(end).to_owned()).or_default() += 1;
        }
        (end, attempt.report)
    }

    fn info(&mut self, attempt: &mut Attempt, info: StreamInfo) {
        if attempt.report.info_ms.is_none() {
            attempt.report.info_ms = Some(ms_since(attempt.started));
        }
        self.stream = Some(StreamReport {
            generation: info.generation,
            codec: codec_name(info.codec().unwrap_or(AudioCodecProfile::H264_ANNEXB)).to_owned(),
            width: info.width().unwrap_or(0),
            height: info.height().unwrap_or(0),
            fps: info.fps().unwrap_or(0),
        });
    }

    fn frame(&mut self, attempt: &mut Attempt, frame: &ViewerFrame, start: Instant) {
        let arrival_us = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
        let arrival_unix_us = unix_us();
        let since_watch_ms = ms_since(attempt.started);
        let bytes = u64::try_from(frame.payload.len()).unwrap_or(u64::MAX);
        let report = &mut self.report;
        report.frames += 1;
        report.bytes = report.bytes.saturating_add(bytes);
        self.second_frames += 1;
        self.second_bytes = self.second_bytes.saturating_add(bytes);
        attempt.report.frames += 1;
        attempt.report.first_frame_ms.get_or_insert(since_watch_ms);
        if frame.keyframe {
            report.keyframes += 1;
            attempt
                .report
                .first_keyframe_ms
                .get_or_insert(since_watch_ms);
            let at_ms = arrival_us / 1_000;
            if let Some(last) = attempt.last_keyframe_ms.replace(at_ms) {
                self.keyframe_intervals.push(at_ms.saturating_sub(last));
            }
        }
        if let Some(last) = attempt.last_sequence
            && frame.sequence > last.saturating_add(1)
        {
            report.sequence_gaps += 1;
            report.frames_missing += frame.sequence - last - 1;
        }
        attempt.last_sequence = Some(frame.sequence);
        if let Some((last_arrival, last_capture)) = attempt
            .last_frame
            .replace((arrival_us, frame.capture_timestamp_us))
        {
            let arrived = i128::from(arrival_us) - i128::from(last_arrival);
            let captured = i128::from(frame.capture_timestamp_us) - i128::from(last_capture);
            let jitter = (arrived - captured).unsigned_abs();
            self.jitter.push(u64::try_from(jitter).unwrap_or(u64::MAX));
        }
        if arrival_unix_us.abs_diff(frame.capture_timestamp_us) <= WALL_CLOCK_WINDOW_US {
            if frame.capture_timestamp_us > arrival_unix_us {
                report.latency_negative += 1;
            } else {
                self.latency
                    .push(arrival_unix_us - frame.capture_timestamp_us);
            }
        }
        if let Some(trace) = &mut self.trace
            && self.trace_error.is_none()
        {
            let written = writeln!(
                trace,
                "{},{},{},{},{},{},{}",
                self.attempts_total,
                frame.sequence,
                u8::from(frame.keyframe),
                bytes,
                arrival_us / 1_000,
                frame.capture_timestamp_us,
                arrival_unix_us
            );
            if let Err(error) = written {
                self.trace_error = Some(error.to_string());
            }
        }
    }

    fn sample(&mut self, sample: StatusSample) {
        if sample.parent_account_id.is_some() {
            let path = sample
                .parent_path
                .clone()
                .unwrap_or_else(|| "unknown".to_owned());
            *self.path_seconds.entry(path).or_default() += 1;
        }
        self.samples.push(sample);
    }

    fn into_result(
        self,
        header: BotHeader,
        error: Option<&G4Error>,
        interrupted: bool,
    ) -> WatchResult {
        let mut frames = self.report;
        frames.fps = Spread::from_samples(self.fps);
        frames.bitrate_bps = Spread::from_samples(self.bitrates);
        frames.keyframe_interval_ms = Spread::from_samples(self.keyframe_intervals);
        frames.jitter_us = Spread::from_samples(self.jitter);
        frames.latency_us = Spread::from_samples(self.latency);
        let rtts = self
            .samples
            .iter()
            .filter_map(|sample| sample.parent_rtt_ms)
            .collect();
        let error = match (error, self.trace_error) {
            (Some(error), _) => Some(error.to_string()),
            (None, Some(trace)) => Some(format!("writing {TRACE_FILE} failed: {trace}")),
            (None, None) => None,
        };
        WatchResult {
            header,
            join_ms: self.join_ms,
            measured_ms: self.measured_ms,
            interrupted,
            error,
            sharer_account_id: self.sharer,
            stream: self.stream,
            frames,
            attempts: self.attempts,
            attempts_total: self.attempts_total,
            ends: self.ends,
            watch_errors: self.watch_errors,
            notices: self.notices,
            path_seconds: self.path_seconds,
            parent_rtt_ms: Spread::from_samples(rtts),
            samples: self.samples,
        }
    }
}

/// The stream to watch, once one is announced; `None` once the run ends.
async fn wait_stream(
    streams: &mut watch::Receiver<ScreenShareState>,
    wanted: Option<&str>,
    stop: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> Option<(StreamPeer, TrackKind, StreamInfo)> {
    let mut waiting = false;
    loop {
        if let Some(stream) = pick_stream(&streams.borrow_and_update(), wanted) {
            return Some(stream);
        }
        if !waiting {
            println!("g4: waiting for a live stream");
            waiting = true;
        }
        tokio::select! {
            biased;
            () = stopped(stop) => return None,
            () = sleep_until(deadline) => return None,
            changed = streams.changed() => {
                if changed.is_err() {
                    return None;
                }
            }
        }
    }
}

/// A moment below [`REWATCH_JITTER_MS`], from `random`.
fn jitter(random: [u8; 4]) -> Duration {
    Duration::from_millis(u64::from(u32::from_le_bytes(random)) % REWATCH_JITTER_MS)
}

/// Waits before the next watch: a random moment (see [`jitter`]), then
/// `pause`, which starts over after a watch that `delivered` frames and
/// doubles otherwise. `false` once the run ends first.
async fn rest(
    pause: &mut Duration,
    delivered: bool,
    stop: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> bool {
    if delivered {
        *pause = REWATCH_FIRST;
    }
    let mut random = [0_u8; 4];
    // Without entropy the pause alone stands.
    let _ = OsEntropy.fill(&mut random);
    let wait = jitter(random) + *pause;
    *pause = (*pause * 2).min(REWATCH_MOST);
    tokio::select! {
        biased;
        () = stopped(stop) => false,
        () = sleep_until(deadline) => false,
        () = tokio::time::sleep(wait) => true,
    }
}

fn print_summary(result: &WatchResult) {
    let frames = &result.frames;
    println!(
        "g4: {} frames ({} keyframes), {} gaps ({} frames missing), {} watch(es)",
        frames.frames,
        frames.keyframes,
        frames.sequence_gaps,
        frames.frames_missing,
        result.attempts_total
    );
    println!(
        "g4: fps p50/p95/p99/max {}; kbit/s {}; jitter ms {}",
        frames.fps.text(1),
        frames.bitrate_bps.text(1_000),
        frames.jitter_us.text(1_000)
    );
    if let Some(sample) = result.samples.last() {
        println!(
            "g4: depth {}, {} child(ren), parent path {}",
            sample
                .depth
                .map_or_else(|| "-".to_owned(), |depth| depth.to_string()),
            sample.children.len(),
            sample.parent_path.as_deref().unwrap_or("-")
        );
    }
    for (end, count) in &result.ends {
        println!("g4: ended {end}: {count}");
    }
    if let Some(error) = &result.error {
        println!("g4: error: {error}");
    }
}

#[cfg(test)]
mod tests {
    use hub_app::StreamPeer;
    use hub_core::ids::{AccountId, DeviceId};

    use super::*;

    fn announced(mark: u8, codec: AudioCodecProfile) -> (StreamPeer, TrackKind, StreamInfo) {
        (
            StreamPeer {
                account_id: AccountId::from_bytes([mark; 32]),
                device_id: DeviceId::from_bytes([mark; 32]),
            },
            TrackKind::SCREEN,
            StreamInfo {
                generation: 1,
                sound: false,
                encodings: hub_core::bounded::BoundedVec::new(vec![
                    hub_core::video_media::EncodingInfo {
                        id: 0,
                        codec,
                        width: 1_280,
                        height: 720,
                        fps: 30,
                        bitrate_kbps: 2_500,
                        temporal_layers: 0,
                        ext: Default::default(),
                    },
                ])
                .unwrap(),
                ext: Default::default(),
            },
        )
    }

    #[test]
    fn g4_watch_picks_the_wanted_stream_or_the_first() {
        let state = ScreenShareState {
            streams: std::collections::BTreeMap::from([
                (
                    (
                        announced(0x1a, AudioCodecProfile::H264_ANNEXB).0,
                        TrackKind::SCREEN,
                    ),
                    announced(0x1a, AudioCodecProfile::H264_ANNEXB).2,
                ),
                (
                    (announced(0x2b, AudioCodecProfile::VP8).0, TrackKind::SCREEN),
                    announced(0x2b, AudioCodecProfile::VP8).2,
                ),
            ]),
            ..ScreenShareState::default()
        };
        let first = pick_stream(&state, None).unwrap();
        assert_eq!(first.0.account_id, AccountId::from_bytes([0x1a; 32]));
        let wanted = pick_stream(&state, Some("2B2B")).unwrap();
        assert_eq!(wanted.0.account_id, AccountId::from_bytes([0x2b; 32]));
        assert!(pick_stream(&state, Some("ff")).is_none());
        assert!(pick_stream(&ScreenShareState::default(), None).is_none());
    }

    #[test]
    fn g4_watch_names_the_streams_codec_only() {
        assert_eq!(decoders_for(AudioCodecProfile::VP8), VideoDecoders::VP8);
        assert_eq!(
            decoders_for(AudioCodecProfile::H264_ANNEXB),
            VideoDecoders::H264_ANNEXB
        );
        assert_eq!(codec_name(AudioCodecProfile::VP8), "vp8");
    }

    #[test]
    fn g4_watch_rewatches_only_what_may_pass() {
        for end in [
            WatchEnd::StreamEnded,
            WatchEnd::Full,
            WatchEnd::NotLive,
            WatchEnd::Unavailable,
            WatchEnd::LinkLost,
        ] {
            assert!(rewatches(end), "{end:?}");
        }
        for end in [
            WatchEnd::UnsupportedCodec,
            WatchEnd::Blocked,
            WatchEnd::CallLeft,
        ] {
            assert!(!rewatches(end), "{end:?}");
        }
    }

    #[test]
    fn g4_watch_rewatch_jitter_stays_below_one_and_a_half_seconds() {
        assert_eq!(jitter([0; 4]), Duration::ZERO);
        assert_eq!(
            jitter(1_499_u32.to_le_bytes()),
            Duration::from_millis(1_499)
        );
        assert_eq!(jitter(1_500_u32.to_le_bytes()), Duration::ZERO);
        for random in [[0xff; 4], [0x12, 0x34, 0x56, 0x78], [0, 0, 0, 0x80]] {
            assert!(jitter(random) < Duration::from_millis(1_500), "{random:?}");
        }
    }

    #[test]
    fn g4_watch_frames_count_gaps_keyframes_and_jitter() {
        let mut recorder = Recorder::default();
        let start = Instant::now();
        let mut attempt = Attempt {
            started: start,
            report: AttemptReport {
                started_ms: 0,
                sharer_account_id: String::new(),
                info_ms: None,
                first_frame_ms: None,
                first_keyframe_ms: None,
                frames: 0,
                end: None,
                ended_ms: None,
            },
            last_frame: None,
            last_sequence: None,
            last_keyframe_ms: None,
        };
        for (sequence, keyframe) in [(1, true), (2, false), (5, false), (6, true)] {
            let frame = ViewerFrame {
                sequence,
                keyframe,
                track: hub_core::video_media::TrackKind::SCREEN,
                encoding: 0,
                temporal: 0,
                capture_timestamp_us: sequence * 33_333,
                capture_unix_us: 0,
                codec: AudioCodecProfile::H264_ANNEXB,
                payload: vec![0; 100],
            };
            recorder.frame(&mut attempt, &frame, start);
        }
        let result = recorder.into_result(
            BotHeader {
                format_version: 1,
                role: "watch".to_owned(),
                label: "bot".to_owned(),
                started_at_utc: String::new(),
                local_account_id: String::new(),
                network: "public".to_owned(),
                relays: "default".to_owned(),
                help_relay: true,
                upload_estimate_bps: 10_000_000,
                planned_duration_s: 60,
            },
            None,
            false,
        );
        let frames = &result.frames;
        assert_eq!((frames.frames, frames.keyframes, frames.bytes), (4, 2, 400));
        assert_eq!((frames.sequence_gaps, frames.frames_missing), (1, 2));
        assert_eq!(frames.jitter_us.count, 3);
        assert_eq!(frames.keyframe_interval_ms.count, 1);
        // Stamps far from this clock's wall time are no latency.
        assert_eq!(frames.latency_us.count, 0);
        assert_eq!(attempt.report.frames, 4);
        assert!(attempt.report.first_keyframe_ms.is_some());
    }
}

//! Transient conservative admission, never a wire/stored measured-capacity field.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    ids::AudioSessionId,
    limits::STREAM_MAX_CHILDREN,
    video_media::{StreamPeer, StreamReport},
};
use hub_net::HubTransportPath;
use tokio::time::Instant;

use super::{
    RelaySettings,
    rate::{LOSS_MIN_SENT_BYTES, LOSS_PERCENT, PACKET_BYTES},
    sender::UploadSnapshot,
};

/// How long clean, utilized service lasts before an estimate at or above its
/// seed grows one step ([`GROWTH_PERCENT`]).
const CLEAN_RAISE: Duration = Duration::from_secs(5);
/// How much one growth step above the seed adds, in percent.
const GROWTH_PERCENT: u64 = 20;
/// How long clean service lasts before an estimate a congestion lowered below
/// its seed doubles back toward it: the seed is what the device assumes of a
/// normal home upload, so a transient never keeps it down for minutes.
const RECOVER_RAISE: Duration = Duration::from_secs(2);
/// How long an estimate below its seed waits, feeding no child and lowered no
/// more, before it starts from its seed again.
const IDLE_RESTART: Duration = Duration::from_secs(10);
const FEEDBACK_GRACE: Duration = Duration::from_secs(2);
const BACKLOG_AGE: Duration = Duration::from_millis(250);
const MIN_ADMISSION_BPS: u64 = 64_000;
/// How long after a raise a congestion counts as that raise's failure: the
/// children it let in are placed and fed within it.
const PROBE_FAIL_WINDOW: Duration = Duration::from_secs(10);
/// How long after the first failed raise the estimate waits before it tries
/// that level again; every further failure doubles it, up to
/// [`PROBE_HOLD_MAX`], so an upload that cannot carry a level is not
/// overcommitted again and again (TCP's and WebRTC's probe back-off).
const PROBE_HOLD_MIN: Duration = Duration::from_secs(8);
const PROBE_HOLD_MAX: Duration = Duration::from_secs(60);

pub(super) struct RelayMemory {
    pub settings: RelaySettings,
    pub token: Arc<()>,
    pub last_admission_bps: Option<u64>,
}
impl Default for RelayMemory {
    fn default() -> Self {
        Self {
            settings: RelaySettings::default(),
            token: Arc::new(()),
            last_admission_bps: None,
        }
    }
}
impl RelayMemory {
    pub(super) fn publish(
        &mut self,
        current: u64,
        publisher: u64,
        token: &Arc<()>,
        bps: u64,
    ) -> bool {
        if current != publisher || !Arc::ptr_eq(&self.token, token) {
            return false;
        }
        self.last_admission_bps = Some(bps);
        true
    }
}

/// What forwarding a large voice call takes of this device's upload now
/// (P-VOICE-FORWARDERS section 3.2), and of its relay budget: voice goes
/// first, and a share's children get what is left.
#[derive(Debug, Default)]
pub(super) struct VoiceReserve {
    upload_bps: AtomicU64,
    relay_bps: AtomicU64,
}

impl VoiceReserve {
    pub(super) fn set(&self, upload_bps: u64, relay_bps: u64) {
        self.upload_bps.store(upload_bps, Ordering::Relaxed);
        self.relay_bps.store(relay_bps, Ordering::Relaxed);
    }

    pub(super) fn upload_bps(&self) -> u64 {
        self.upload_bps.load(Ordering::Relaxed)
    }

    pub(super) fn relay_bps(&self) -> u64 {
        self.relay_bps.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct UploadWindow {
    pub offered_bytes: u64,
    pub completed_bytes: u64,
    /// What the busiest single link completed since the previous sample,
    /// per second: G-11's measured delivery. `None` when no link was
    /// measured over a whole interval.
    pub busiest_delivered_bps: Option<u32>,
    pub failures: u64,
    pub drops: u64,
    pub stalls: u64,
    pub transport_losses: u64,
    /// What the links that lost those packets sent meanwhile, link-wide.
    /// Loss below [`LOSS_PERCENT`] of it is the Internet's background loss,
    /// not congestion: it neither lowers nor blocks the estimate.
    pub transport_sent_bytes: u64,
    pub backlog: bool,
    pub local_errors: bool,
    pub active_children: usize,
    /// None is missing/old-peer feedback, not a clean link.
    pub receivers_clean: Option<bool>,
    /// Fresh unexplained no-delivery or stale supported feedback during demand.
    /// Application skip/late/decoder pressure blocks a raise, not uplink halving.
    /// Only while no child receives anything, and once in a silence: the
    /// children share one upload, so one that is fed shows that the upload
    /// carries, and a silence a halving did not end is not the upload's. A
    /// 0.0.2 viewer that fell 256 frames behind says "nothing received" for
    /// good, whatever it is sent.
    pub receiver_unfed: bool,
    pub reset: bool,
    pub invalidate_proof: bool,
    /// The links fed video over the whole window, and how many of them showed
    /// a negative of their own (a failure, drop, stall, backlog, congested
    /// loss or an unfed receiver). A negative only a minority of the children
    /// show is their own paths', not this upload's: the upload is shared by
    /// every child, so its congestion shows on most of them.
    pub measured_links: usize,
    pub negative_links: usize,
    /// The admission one more own child of a publication needs while its own
    /// places are all taken and viewers it could feed hang deeper or wait
    /// ([`admission_for`]); 0 when no publication wants room. Admission, not
    /// the upload, limits the share then: what it sends can never use 40% of
    /// a larger estimate, so this, not utilization, lets the estimate grow.
    pub room_bps: u64,
}

impl UploadWindow {
    /// The links lost at least [`LOSS_PERCENT`] of the packets they sent:
    /// congestion. A lost packet now and then on an Internet path is not; a
    /// loss with too little sent to tell is not either.
    fn congested_loss(&self) -> bool {
        congested_loss(self.transport_losses, self.transport_sent_bytes)
    }

    /// Whether a negative is this upload's: shown by at least half of the
    /// measured children, or the only one, or not attributed to any link.
    fn uplink_negative(&self) -> bool {
        self.negative_links == 0 || self.negative_links * 2 >= self.measured_links.max(1)
    }
}

fn congested_loss(losses: u64, sent_bytes: u64) -> bool {
    losses > 0
        && sent_bytes >= LOSS_MIN_SENT_BYTES
        && u128::from(losses) * u128::from(PACKET_BYTES) * 100
            > u128::from(sent_bytes) * u128::from(LOSS_PERCENT)
}

/// The admission at which [`UploadBudget::children`] gives `children` places
/// at `bitrate_bps` beside `reserved_bps`: the inverse of its video share.
pub(super) fn admission_for(children: u64, bitrate_bps: u64, reserved_bps: u64) -> u64 {
    let video = u128::from(children)
        .saturating_mul(u128::from(bitrate_bps))
        .saturating_add(u128::from(reserved_bps));
    u64::try_from(video.saturating_mul(100).div_ceil(80)).unwrap_or(u64::MAX)
}

pub(super) struct UploadEstimate {
    seed_bps: u64,
    admission_bps: u64,
    observed: Option<(u64, Instant)>,
    proven_video_bps: u64,
    clean_since: Option<Instant>,
    /// Since when no child was fed.
    idle_since: Option<Instant>,
    last_sample: Instant,
    last_raise: Instant,
    bootstrap: bool,
    /// The level the last raise went to, the level it went from, and when: a
    /// congestion within [`PROBE_FAIL_WINDOW`] makes it a failed one.
    probe: Option<(u64, u64, Instant)>,
    /// The lowest level a raise failed at; raises to it or past it wait
    /// [`Self::hold_off`] after the last congestion.
    failed_level: Option<u64>,
    hold_off: Duration,
    last_negative: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(super) struct UploadBudget {
    seed_bps: u64,
    admission_bps: u64,
    observed_bps: Option<u64>,
    bootstrap: bool,
}

impl UploadBudget {
    pub(super) fn children(
        self,
        bitrate_bps: u64,
        reserved_video_bps: u64,
        may_bootstrap: bool,
    ) -> u8 {
        let bitrate = bitrate_bps.max(1);
        let video = u64::try_from(u128::from(self.admission_bps) * 80 / 100).unwrap_or(u64::MAX);
        let raw = u8::try_from(video.saturating_sub(reserved_video_bps) / bitrate)
            .unwrap_or(STREAM_MAX_CHILDREN)
            .min(STREAM_MAX_CHILDREN);
        let advisory_video =
            u64::try_from(u128::from(self.seed_bps) * 80 / 100).unwrap_or(u64::MAX);
        let advisory = u8::try_from(advisory_video.saturating_sub(reserved_video_bps) / bitrate)
            .unwrap_or(STREAM_MAX_CHILDREN)
            .min(STREAM_MAX_CHILDREN);
        let proven_video = self
            .observed_bps
            .unwrap_or(0)
            .saturating_sub(reserved_video_bps);
        let next = u8::try_from((proven_video / bitrate).saturating_add(1))
            .unwrap_or(STREAM_MAX_CHILDREN)
            .min(STREAM_MAX_CHILDREN);
        let limited = if self.admission_bps > self.seed_bps {
            raw.min(advisory.max(next))
        } else {
            raw
        };
        if limited == 0 && self.bootstrap && may_bootstrap && reserved_video_bps == 0 {
            1
        } else {
            limited
        }
    }
}

impl UploadEstimate {
    pub(super) fn new(seed_bps: u64, now: Instant) -> Self {
        Self {
            seed_bps,
            admission_bps: seed_bps,
            observed: None,
            proven_video_bps: 0,
            clean_since: None,
            idle_since: None,
            last_sample: now,
            last_raise: now,
            bootstrap: seed_bps > 0,
            probe: None,
            failed_level: None,
            hold_off: Duration::ZERO,
            last_negative: None,
        }
    }

    /// Whether a raise to `next` waits: a raise to that level failed, and the
    /// last congestion is more recent than the hold-off.
    fn raise_held(&self, next: u64, now: Instant) -> bool {
        self.failed_level.is_some_and(|failed| next >= failed)
            && self
                .last_negative
                .is_some_and(|at| now.duration_since(at) < self.hold_off)
    }

    pub(super) fn admission_bps(&self) -> u64 {
        self.admission_bps
    }

    pub(super) fn budget(&self) -> UploadBudget {
        UploadBudget {
            seed_bps: self.seed_bps,
            admission_bps: self.admission_bps,
            observed_bps: (self.observed.is_some() || self.proven_video_bps > 0)
                .then_some(self.proven_video_bps),
            bootstrap: self.bootstrap,
        }
    }

    pub(super) fn record(&mut self, window: UploadWindow, now: Instant) -> bool {
        let Some(elapsed) = now.checked_duration_since(self.last_sample) else {
            self.clean_since = None;
            self.observed = None;
            self.proven_video_bps = 0;
            return false;
        };
        if elapsed.is_zero() {
            return false;
        }
        self.last_sample = now;
        let negative = window.failures > 0
            || window.drops > 0
            || window.stalls > 0
            || window.congested_loss()
            || window.backlog
            || window.receiver_unfed;
        if negative && !window.uplink_negative() {
            // One slow child among many: its own path, which its lane's
            // skipping and the encoder's majority rule handle. It blocks a
            // raise, never halves what every other child is fed.
            self.clean_since = None;
            return false;
        }
        if negative {
            self.last_negative = Some(now);
            self.clean_since = None;
            self.bootstrap = false;
            self.last_raise = now;
            let previous = self.admission_bps;
            // A congestion right after a raise is that raise's: the estimate
            // goes back to the level its children were proven at, which keeps
            // its proof, and that level waits a hold-off. A congestion
            // again, or one no raise explains, halves.
            if let Some((level, before, at)) = self.probe.take()
                && now.duration_since(at) <= PROBE_FAIL_WINDOW
                && before < previous
            {
                self.failed_level = Some(self.failed_level.map_or(level, |old| old.min(level)));
                self.hold_off = (self.hold_off * 2).clamp(PROBE_HOLD_MIN, PROBE_HOLD_MAX);
                self.admission_bps = before;
                return true;
            }
            self.observed = None;
            self.proven_video_bps = 0;
            if previous > 0 {
                self.admission_bps = (previous / 2).max(MIN_ADMISSION_BPS.min(previous));
            }
            return self.admission_bps != previous;
        }
        if window.active_children == 0 {
            // Feeding no child, nothing is measured, and nothing could raise
            // an estimate a transient halved: a viewer whose estimate fell
            // offers no places, so no child ever proves it wrong. Like a TCP
            // sender after idle, it starts from its seed again.
            let since = *self.idle_since.get_or_insert(now);
            if self.admission_bps < self.seed_bps
                && now.duration_since(since) >= IDLE_RESTART
                && now.duration_since(self.last_raise) >= IDLE_RESTART
            {
                self.admission_bps = self.seed_bps;
                self.last_raise = now;
                self.clean_since = None;
                self.observed = None;
                return true;
            }
        } else {
            self.idle_since = None;
        }
        // A raise that carried its children through the fail window held: a
        // level it reached is no failed level any longer.
        if let Some((level, _, at)) = self.probe
            && now.duration_since(at) > PROBE_FAIL_WINDOW
        {
            self.probe = None;
            if self.failed_level.is_some_and(|failed| level >= failed) {
                self.failed_level = None;
                self.hold_off = Duration::ZERO;
            }
        }
        if window.reset {
            self.clean_since = None;
            self.observed = None;
            if window.invalidate_proof {
                self.proven_video_bps = 0;
            }
            return false;
        }
        let clean = window.active_children > 0
            && window.offered_bytes > 0
            && window.completed_bytes > 0
            && window.receivers_clean == Some(true)
            && !window.local_errors;
        if !clean {
            self.clean_since = None;
            return false;
        }
        // Complete encrypted video writes accepted by local transport, supported
        // by fresh child reports; not QUIC ACK/NIC delivery or unused line ceiling.
        let bps = u64::try_from(
            u128::from(window.completed_bytes).saturating_mul(8_000_000_000) / elapsed.as_nanos(),
        )
        .unwrap_or(u64::MAX);
        self.observed = Some((bps, now));
        // A static/below-utilized screen does not erase previously supported
        // service on this epoch, nor manufacture more capacity from idle.
        self.proven_video_bps = self.proven_video_bps.max(bps);
        if self.admission_bps == 0 {
            self.clean_since = None;
            return false;
        }
        // Below its seed the estimate recovers on any clean service: a
        // congestion lowered it, the congestion is over. Past the seed it
        // grows on service that uses a good part of it, or -- the share being
        // limited by admission, not by the upload -- to the room one more
        // child needs, which the next clean seconds prove or refute
        // ([`UploadBudget::children`] lets in one child beyond proven service).
        let recovering = self.admission_bps < self.seed_bps;
        let utilized = u128::from(bps) * 100 >= u128::from(self.admission_bps) * 40;
        let wants_room = window.room_bps > self.admission_bps;
        if !recovering && !utilized && !wants_room {
            self.clean_since = None;
            return false;
        }
        // Probing for room no raise has failed at goes at the recovery's
        // pace; after a failure, at the cautious one.
        let wait = if recovering || (wants_room && self.failed_level.is_none()) {
            RECOVER_RAISE
        } else {
            CLEAN_RAISE
        };
        let since = *self.clean_since.get_or_insert(now - elapsed);
        if now.duration_since(since) < wait || now.duration_since(self.last_raise) < wait {
            return false;
        }
        let previous = self.admission_bps;
        let next = if recovering {
            previous.saturating_mul(2).min(self.seed_bps)
        } else {
            let step = u64::try_from(u128::from(previous) * u128::from(GROWTH_PERCENT) / 100)
                .unwrap_or(u64::MAX);
            let grown = previous.saturating_add(step.max(1));
            match (wants_room, utilized) {
                (true, true) => grown.max(window.room_bps),
                (true, false) => window.room_bps,
                (false, _) => grown,
            }
        };
        if self.raise_held(next, now) {
            return false;
        }
        self.admission_bps = next;
        self.last_raise = now;
        self.clean_since = Some(now);
        if next != previous {
            self.probe = Some((next, previous, now));
        }
        next != previous
    }
}

#[derive(Clone)]
pub(super) struct UploadBinding {
    pub serial: u64,
    pub peer: StreamPeer,
    pub session: AudioSessionId,
    pub sender: Arc<()>,
    pub activity: Arc<()>,
}
impl UploadBinding {
    pub(super) fn matches(&self, other: &Self) -> bool {
        self.serial == other.serial
            && self.peer == other.peer
            && self.session == other.session
            && Arc::ptr_eq(&self.sender, &other.sender)
            && Arc::ptr_eq(&self.activity, &other.activity)
    }
}

struct Feedback {
    binding: UploadBinding,
    report: StreamReport,
    at: Instant,
    consumed: bool,
}
struct Baseline {
    binding: UploadBinding,
    path: HubTransportPath,
    snapshot: UploadSnapshot,
    fresh: bool,
    unfed_since: Option<Instant>,
    /// The silence that runs was held against the upload already.
    unfed_counted: bool,
}

#[derive(Default)]
pub(super) struct UploadSampler {
    baseline: BTreeMap<u64, Baseline>,
    feedback: BTreeMap<u64, Feedback>,
    pending_invalidation: bool,
    /// When the previous sample was taken.
    last_sample: Option<Instant>,
}

impl UploadSampler {
    fn transport_regressed(
        after: Option<super::sender::UploadTransportCounters>,
        before: Option<super::sender::UploadTransportCounters>,
    ) -> bool {
        match (after, before) {
            (Some(after), Some(before)) => {
                after.sent_bytes < before.sent_bytes || after.lost_packets < before.lost_packets
            }
            (None, Some(_)) => true,
            _ => false,
        }
    }

    #[cfg(test)]
    pub(super) fn accepted_feedback(&self, binding: &UploadBinding) -> Option<StreamReport> {
        self.feedback
            .get(&binding.serial)
            .filter(|feedback| feedback.binding.matches(binding))
            .map(|feedback| feedback.report.clone())
    }

    pub(super) fn reset(&mut self) {
        self.baseline.clear();
        self.feedback.clear();
        self.pending_invalidation = false;
    }

    pub(super) fn prime(
        &mut self,
        binding: UploadBinding,
        path: HubTransportPath,
        snapshot: UploadSnapshot,
    ) {
        let key = binding.serial;
        self.feedback.remove(&key);
        if let Some(previous) = self.baseline.get(&key) {
            self.pending_invalidation |= previous.path != path
                || previous.binding.session != binding.session
                || snapshot.counters.regressed(previous.snapshot.counters)
                || Self::transport_regressed(snapshot.transport, previous.snapshot.transport);
        }
        self.baseline.insert(
            key,
            Baseline {
                binding,
                path,
                snapshot,
                fresh: true,
                unfed_since: None,
                unfed_counted: false,
            },
        );
    }

    pub(super) fn feedback(
        &mut self,
        binding: UploadBinding,
        report: StreamReport,
        now: Instant,
    ) -> bool {
        if report.validate_shape().is_err() {
            return false;
        }
        let key = binding.serial;
        if self
            .baseline
            .get(&key)
            .is_none_or(|baseline| !baseline.binding.matches(&binding))
        {
            return false;
        }
        if let Some(previous) = self.feedback.get(&key)
            && previous.binding.matches(&binding)
            && now
                .checked_duration_since(previous.at)
                .is_none_or(|elapsed| {
                    elapsed < Duration::from_millis(u64::from(report.interval_ms))
                })
        {
            // One report per local interval: duplicate/reordered same-window
            // controls cannot refresh feedback or create extra healthy samples.
            return false;
        }
        self.feedback.insert(
            key,
            Feedback {
                binding,
                report,
                at: now,
                consumed: false,
            },
        );
        true
    }

    pub(super) fn sample(
        &mut self,
        links: Vec<(UploadBinding, HubTransportPath, UploadSnapshot)>,
        now: Instant,
    ) -> UploadWindow {
        let invalidated = std::mem::take(&mut self.pending_invalidation);
        let elapsed = self
            .last_sample
            .replace(now)
            .and_then(|last| now.checked_duration_since(last))
            .filter(|elapsed| !elapsed.is_zero());
        let mut busiest_completed = None::<u64>;
        // Children that received, and those that say they did not: how many
        // silences are new, how many go on.
        let (mut fed, mut new_silences, mut old_silences) = (0_usize, 0_usize, 0_usize);
        let mut window = UploadWindow {
            receivers_clean: Some(true),
            reset: invalidated,
            invalidate_proof: invalidated,
            ..UploadWindow::default()
        };
        let mut current = BTreeMap::new();
        for (binding, path, snapshot) in links {
            let key = binding.serial;
            if snapshot.paused {
                self.feedback.remove(&key);
                continue;
            }
            window.active_children += 1;
            let Some(previous) = self.baseline.remove(&key) else {
                window.reset = true;
                current.insert(
                    key,
                    Baseline {
                        binding,
                        path,
                        snapshot,
                        fresh: false,
                        unfed_since: None,
                        unfed_counted: false,
                    },
                );
                continue;
            };
            if !previous.binding.matches(&binding)
                || previous.path != path
                || snapshot.counters.regressed(previous.snapshot.counters)
                || Self::transport_regressed(snapshot.transport, previous.snapshot.transport)
            {
                window.reset = true;
                self.feedback.remove(&key);
                window.invalidate_proof |= previous.path != path
                    || previous.binding.session != binding.session
                    || snapshot.counters.regressed(previous.snapshot.counters)
                    || Self::transport_regressed(snapshot.transport, previous.snapshot.transport);
                current.insert(
                    key,
                    Baseline {
                        binding,
                        path,
                        snapshot,
                        fresh: false,
                        unfed_since: None,
                        unfed_counted: false,
                    },
                );
                continue;
            }
            window.reset |= previous.fresh;
            let delta = |after: u64, before: u64| after.saturating_sub(before);
            let offered = delta(
                snapshot.counters.offered_bytes,
                previous.snapshot.counters.offered_bytes,
            );
            let completed = delta(
                snapshot.counters.completed_bytes,
                previous.snapshot.counters.completed_bytes,
            );
            let failures = delta(
                snapshot.counters.failures,
                previous.snapshot.counters.failures,
            );
            let drops = delta(
                snapshot.counters.congested_drops,
                previous.snapshot.counters.congested_drops,
            );
            let stalls = delta(snapshot.counters.stalls, previous.snapshot.counters.stalls);
            let mut link_negative = failures > 0 || drops > 0 || stalls > 0;
            let demand = offered > 0
                || completed > 0
                || snapshot.pending_video > 0
                || failures > 0
                || stalls > 0;
            if demand
                && let (Some(after), Some(before)) =
                    (snapshot.transport, previous.snapshot.transport)
            {
                // Link-wide packet loss lowers admission conservatively during
                // actual video demand. QUIC bytes are never video ACK/throughput.
                let lost = after.lost_packets.saturating_sub(before.lost_packets);
                let sent = after.sent_bytes.saturating_sub(before.sent_bytes);
                link_negative |= congested_loss(lost, sent);
                window.transport_losses = window.transport_losses.saturating_add(lost);
                window.transport_sent_bytes = window.transport_sent_bytes.saturating_add(sent);
            }
            window.offered_bytes = window.offered_bytes.saturating_add(offered);
            window.completed_bytes = window.completed_bytes.saturating_add(completed);
            busiest_completed = busiest_completed.max(Some(completed));
            window.failures = window.failures.saturating_add(failures);
            window.drops = window.drops.saturating_add(drops);
            window.stalls = window.stalls.saturating_add(stalls);
            window.local_errors |=
                snapshot.counters.local_errors > previous.snapshot.counters.local_errors;
            // Presence of a newly queued frame is not sustained backlog. Preserve
            // normal tick/encoder phase while rejecting aged/half-bound/growing queues.
            let backlog = snapshot.queued_bytes > snapshot.bound / 2
                || snapshot
                    .oldest_queued_age
                    .is_some_and(|age| age >= BACKLOG_AGE)
                || previous.snapshot.queued_bytes > 0
                    && snapshot.queued_bytes > previous.snapshot.queued_bytes;
            window.backlog |= backlog;
            link_negative |= backlog;
            let mut unfed = false;
            let mut unfed_since = previous.unfed_since;
            let mut unfed_counted = previous.unfed_counted;
            if !demand {
                unfed_since = None;
                unfed_counted = false;
            }
            // Its newest report tells, whether or not it came since the last
            // sample: reports and samples do not tick together.
            if self.feedback.get(&key).is_some_and(|feedback| {
                feedback.binding.matches(&binding)
                    && feedback.report.received_frames > 0
                    && feedback.report.received_bytes > 0
                    && now
                        .checked_duration_since(feedback.at)
                        .is_some_and(|age| age <= FEEDBACK_GRACE)
            }) {
                fed += 1;
                unfed_counted = false;
            }
            let clean = match self.feedback.get_mut(&key) {
                Some(feedback)
                    if feedback.binding.matches(&binding)
                        && !feedback.consumed
                        && now
                            .checked_duration_since(feedback.at)
                            .is_some_and(|age| age <= FEEDBACK_GRACE) =>
                {
                    feedback.consumed = true;
                    let report = &feedback.report;
                    let receiver_pressure = report.skipped_frames > 0
                        || report.late_frames > 0
                        || report.decoder_queue > 0;
                    let unexplained = demand
                        && !receiver_pressure
                        && (report.received_frames == 0 || report.received_bytes == 0);
                    if unexplained {
                        // The first report can straddle child admission or its
                        // initial keyframe. Only sustained unexplained silence
                        // is an uplink failure; it blocks growth immediately.
                        let since = *unfed_since.get_or_insert(now);
                        unfed |= now
                            .checked_duration_since(since)
                            .is_some_and(|age| age >= FEEDBACK_GRACE);
                    } else {
                        unfed_since = None;
                    }
                    Some(
                        feedback.report.received_frames > 0
                            && feedback.report.received_bytes > 0
                            && feedback.report.skipped_frames == 0
                            && feedback.report.late_frames == 0
                            && feedback.report.decoder_queue == 0,
                    )
                }
                Some(feedback)
                    if demand
                        && feedback.binding.matches(&binding)
                        && now
                            .checked_duration_since(feedback.at)
                            .is_some_and(|age| age > FEEDBACK_GRACE) =>
                {
                    unfed = true;
                    Some(false)
                }
                _ => None,
            };
            // A link this device feeds nothing on (a viewer it watches, a
            // peer of the channel) tells nothing of the upload either way.
            // What a silent receiver tells is settled below, once it is
            // known whether any child receives.
            if link_negative || (demand && !unfed) {
                window.measured_links += 1;
            }
            if link_negative {
                window.negative_links += 1;
            } else if unfed && unfed_counted {
                old_silences += 1;
            } else if unfed {
                new_silences += 1;
                unfed_counted = true;
            }
            if demand && !unfed {
                match (window.receivers_clean, clean) {
                    (_, Some(false)) => window.receivers_clean = Some(false),
                    (Some(false), _) => {}
                    (_, None) => window.receivers_clean = None,
                    _ => {}
                }
            }
            current.insert(
                key,
                Baseline {
                    binding,
                    path,
                    snapshot,
                    fresh: false,
                    unfed_since,
                    unfed_counted,
                },
            );
        }
        let silences = new_silences + old_silences;
        if silences > 0 && fed == 0 {
            // Nobody receives: the upload may be what fails, so it does not
            // grow, and each silence lowers it once.
            window.receivers_clean = Some(false);
            window.measured_links += silences;
            window.negative_links += new_silences;
            window.receiver_unfed = new_silences > 0;
        }
        self.feedback.retain(|key, _| current.contains_key(key));
        self.baseline = current;
        window.busiest_delivered_bps = busiest_completed.zip(elapsed).map(|(bytes, elapsed)| {
            u32::try_from(
                u128::from(bytes).saturating_mul(8_000_000_000) / elapsed.as_nanos().max(1),
            )
            .unwrap_or(u32::MAX)
        });
        window
    }
}

#[cfg(test)]
mod tests;

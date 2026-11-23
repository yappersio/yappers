//! Phase-1 measurement harness for an idle account's Space count
//! (internal notes, 2026-11-23). Test-only and
//! `#[ignore]`d: an ordinary `cargo test` never runs it.
//!
//! One local account and one peer account join `HUB_IDLE_SPACES` (default
//! 10) empty Spaces with no history. Both run the production
//! [`super::ScopedRoomSessionRuntime`] over `hub_net::scoped_link::MemoryNetwork`,
//! exactly like `b1_measurement_tests` and `g2_scale_tests`: no real network,
//! no real endpoint, no computer use. `set_on_screen` names the first Space,
//! so every other Space gets the production off-screen budget and visits.
//!
//! The clock starts paused so setup and the settle window run on virtual
//! time; the measured window then resumes the real clock and sleeps for
//! `HUB_IDLE_WINDOW_S` (default 120) real seconds. The test prints one
//! `IDLE` line per run with:
//!
//! - `tasks`: the tokio runtime's live task count at the window's start and
//!   end (`Handle::metrics().num_alive_tasks()`), the harness's own tasks
//!   included;
//! - `links_live`: every live `MemoryNetwork` link between both accounts,
//!   and `links_dialed` during the window;
//! - `bytes_sent_per_min` / `bytes_received_per_min`: the local account's
//!   stream bytes through the network's write tap, from stream writes whose
//!   writer is the local endpoint (sent) or whose writer is the peer
//!   (received), divided by the window length;
//! - `rss_mib` / `peak_rss_mib`: the process's working set at the window's
//!   start and its peak, from the OS (Windows or Linux);
//! - `cpu_s` and `workers_busy_s`: the process's CPU seconds and the tokio
//!   workers' busy seconds over the window;
//! - `spaces`, `settle_s`, `window_s`.
//!
//! `HUB_IDLE_SETTLE_EXTRA_S` (default 180) is added to one virtual second
//! per Space, so the first-visit ramp (the runtime dials at a bounded rate)
//! has finished for every Space before the window opens.
//!
//! The cap seam: [`crate::HubApp::set_space_soft_cap_for_test`] is compiled
//! only under `cfg(test)`, because the product's 200-Space soft cap would
//! refuse this harness's setup above 200. Removing `SPACE_SOFT_CAP` removes
//! the seam with it.
//!
//! Run one N per process, in release mode, so process CPU/RSS mean what
//! they say:
//!
//! ```text
//! HUB_UPDATER_GATE_FIXTURE=1 cargo test --release -p hub-app --lib -- \
//!   --ignored --exact --nocapture --test-threads 2 \
//!   scoped_room::idle_space_cost_tests::idle_spaces_cost
//! ```
//!
//! with `HUB_IDLE_SPACES=10`, `50`, `200`, `500` (and optionally a shorter
//! `HUB_IDLE_WINDOW_S` for a smoke run).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    frame::{FRAME_HEADER_LEN, FrameHeader},
    ids::{AccountId, IrohEndpointId, RoomId},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector};

use super::{ScopedRoomSessionRuntime, authoring};

/// One locally created account, the shape `session_runtime_tests` uses.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        app.create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = app
            .store()
            .local_identity()
            .expect("read identity")
            .expect("account identity");
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        // `DeviceKeyBundle` deliberately has no `Clone`; binding is the only
        // way to move the already-established device out of the vault.
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        app.set_space_soft_cap_for_test(Some(10_000));
        Self {
            _dir: dir,
            app,
            identity,
            device,
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// Creates a Space as `owner` and admits `member`'s acceptance, copied from
/// `session_runtime_tests::join_space`/`join_room`.
fn join_space(owner: &TestAccount, member: &TestAccount, now_ms: u64) -> RoomId {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Idle Space", now_ms)
        .expect("create space");
    join_room(owner, member, space.room_id, now_ms);
    space.room_id
}

fn join_room(owner: &TestAccount, member: &TestAccount, room_id: RoomId, now_ms: u64) {
    let member_account = member.account_id();
    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("member local authority"),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member_account, now_ms + 10)
        .expect("invite member");
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read owner's space scope operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, now_ms + 20)
        .expect("build join request");
    let acceptance = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, now_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![acceptance.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(
        report.admitted.contains(&acceptance.unsigned.operation_id),
        "owner admitted the member's acceptance"
    );
}

/// The process's CPU time so far and its memory, copied from
/// `g2_scale_tests` (test-only, platform-gated).
#[derive(Clone, Copy, Debug)]
struct ProcessUsage {
    cpu_seconds: f64,
    rss_bytes: u64,
    peak_rss_bytes: u64,
}

#[cfg(all(windows, target_pointer_width = "64"))]
fn process_usage() -> Option<ProcessUsage> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut u64,
            exit: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut usize, bytes: u32) -> i32;
    }

    let mut counters = [0_usize; 9];
    counters[0] = std::mem::size_of_val(&counters);
    let bytes = u32::try_from(counters[0]).ok()?;
    let (mut creation, mut exit, mut kernel, mut user) = (0_u64, 0_u64, 0_u64, 0_u64);
    // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no
    // closing, and every out pointer points at a live local of the size the
    // call writes.
    let (timed, measured) = unsafe {
        let process = GetCurrentProcess();
        (
            GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user),
            K32GetProcessMemoryInfo(process, counters.as_mut_ptr(), bytes),
        )
    };
    if timed == 0 || measured == 0 {
        return None;
    }
    Some(ProcessUsage {
        cpu_seconds: (kernel + user) as f64 / 10_000_000.0,
        rss_bytes: u64::try_from(counters[2]).ok()?,
        peak_rss_bytes: u64::try_from(counters[1]).ok()?,
    })
}

#[cfg(target_os = "linux")]
fn process_usage() -> Option<ProcessUsage> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib = |key: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(key))?;
        let value = line.trim().trim_end_matches("kB").trim();
        value.parse::<u64>().ok().map(|kib| kib * 1024)
    };
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    const LINUX_CLOCK_TICKS_PER_SECOND: f64 = 100.0;
    Some(ProcessUsage {
        cpu_seconds: (utime + stime) as f64 / LINUX_CLOCK_TICKS_PER_SECOND,
        rss_bytes: kib("VmRSS:")?,
        peak_rss_bytes: kib("VmHWM:")?,
    })
}

#[cfg(not(any(all(windows, target_pointer_width = "64"), target_os = "linux")))]
fn process_usage() -> Option<ProcessUsage> {
    None
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// One stream direction in the tap's frame book.
type FrameCursorKey = (u64, u64, bool);
type FrameCursors = HashMap<FrameCursorKey, FrameCursor>;

/// Where one stream direction's bytes stand in its frames, so the write tap
/// can count the frames a periodic timer wrote (the same helper `g2_scale_tests`
/// uses).
#[derive(Default)]
struct FrameCursor {
    header: Vec<u8>,
    prefix: Vec<u8>,
    body_left: Option<usize>,
    lost: bool,
}

impl FrameCursor {
    fn feed(&mut self, mut bytes: &[u8], mut frame: impl FnMut(&[u8])) {
        while !bytes.is_empty() && !self.lost {
            match self.body_left {
                None => {
                    let take = (FRAME_HEADER_LEN - self.header.len()).min(bytes.len());
                    self.header.extend_from_slice(&bytes[..take]);
                    bytes = &bytes[take..];
                    if self.header.len() < FRAME_HEADER_LEN {
                        return;
                    }
                    let Ok(header) = FrameHeader::decode(&self.header) else {
                        self.lost = true;
                        return;
                    };
                    let body_len = usize::try_from(header.body_len()).unwrap_or(usize::MAX);
                    self.header.clear();
                    self.prefix.clear();
                    self.body_left = Some(body_len);
                }
                Some(left) => {
                    let take = left.min(bytes.len());
                    let wanted = 2_usize.saturating_sub(self.prefix.len()).min(take);
                    self.prefix.extend_from_slice(&bytes[..wanted]);
                    bytes = &bytes[take..];
                    self.body_left = Some(left - take);
                }
            }
            if self.body_left == Some(0) {
                frame(&self.prefix);
                self.body_left = None;
            }
        }
    }
}

/// Frames the local account wrote, by the periodic kind this measurement
/// cares about. Only writes whose writer is the local endpoint count.
#[derive(Default)]
struct FrameCounts {
    total: AtomicU64,
    heads: AtomicU64,
    heads_digest: AtomicU64,
    presence: AtomicU64,
    voice: AtomicU64,
    typing: AtomicU64,
    ops_push: AtomicU64,
    want_ops: AtomicU64,
    gossip: AtomicU64,
}

fn tasks() -> usize {
    tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks()
}

fn workers_busy_s() -> f64 {
    let runtime = tokio::runtime::Handle::current().metrics();
    (0..runtime.num_workers())
        .map(|worker| runtime.worker_total_busy_duration(worker).as_secs_f64())
        .sum()
}

/// One measured window.
struct Window {
    tasks_start: usize,
    tasks_end: usize,
    links_live_end: usize,
    links_dialed: u64,
    bytes_sent: u64,
    bytes_received: u64,
    frames_total: u64,
    frames_heads: u64,
    frames_heads_digest: u64,
    frames_presence: u64,
    frames_voice: u64,
    frames_typing: u64,
    frames_ops_push: u64,
    frames_want_ops: u64,
    frames_gossip: u64,
    rss_start: u64,
    rss_end: u64,
    peak_rss: u64,
    cpu_seconds: f64,
    workers_busy_seconds: f64,
}

#[tokio::test(start_paused = true)]
#[ignore = "manual idle-Space measurement: set HUB_IDLE_SPACES and run one N per process"]
async fn idle_spaces_cost() {
    let spaces = env_usize("HUB_IDLE_SPACES", 10);
    let window_s = env_usize("HUB_IDLE_WINDOW_S", 120) as u64;
    let settle_extra_s = env_usize("HUB_IDLE_SETTLE_EXTRA_S", 180) as u64;

    let owner = TestAccount::create("idle-cost-owner").await;
    let member = TestAccount::create("idle-cost-member").await;
    let baseline = process_usage();
    let baseline_tasks = tasks();

    let mut rooms = Vec::with_capacity(spaces);
    let build_started = std::time::Instant::now();
    for index in 0..spaces {
        rooms.push(join_space(&owner, &member, 1_000 + index as u64 * 100));
        if (index + 1) % 50 == 0 {
            eprintln!(
                "IDLE setup: {}/{} Spaces, {:.1}s",
                index + 1,
                spaces,
                build_started.elapsed().as_secs_f64()
            );
        }
    }
    let build_s = build_started.elapsed().as_secs_f64();
    if let Some(first) = rooms.first().copied() {
        owner
            .app
            .scoped_rooms()
            .set_on_screen(Some(first), None)
            .expect("owner shows the first Space");
        member
            .app
            .scoped_rooms()
            .set_on_screen(Some(first), None)
            .expect("member shows the first Space");
    }

    let sent = Arc::new(AtomicU64::new(0));
    let received = Arc::new(AtomicU64::new(0));
    let frames = Arc::new(FrameCounts::default());
    let cursors: Arc<Mutex<FrameCursors>> = Arc::new(Mutex::new(HashMap::new()));
    let owner_endpoint = owner.endpoint_id();
    let tap_sent = Arc::clone(&sent);
    let tap_received = Arc::clone(&received);
    let tap_frames = Arc::clone(&frames);
    let tap_cursors = Arc::clone(&cursors);
    let network = MemoryNetwork::new().with_write_tap(Arc::new(move |write| {
        let bytes = write.bytes.len() as u64;
        let local = write.writer == owner_endpoint;
        if local {
            tap_sent.fetch_add(bytes, Ordering::Relaxed);
        } else if write.reader == owner_endpoint {
            tap_received.fetch_add(bytes, Ordering::Relaxed);
        }
        let mut cursors = tap_cursors.lock().unwrap_or_else(PoisonError::into_inner);
        let cursor = cursors
            .entry((write.link, write.stream, !local))
            .or_default();
        cursor.feed(write.bytes, |prefix| {
            if !local {
                return;
            }
            tap_frames.total.fetch_add(1, Ordering::Relaxed);
            match prefix {
                [1, 1] => {
                    tap_frames.heads.fetch_add(1, Ordering::Relaxed);
                }
                [1, 23] => {
                    tap_frames.heads_digest.fetch_add(1, Ordering::Relaxed);
                }
                [1, 27] | [1, 36] | [1, 37] | [1, 38] | [1, 39] | [1, 40] => {
                    tap_frames.presence.fetch_add(1, Ordering::Relaxed);
                }
                [1, 24] | [1, 25] => {
                    tap_frames.voice.fetch_add(1, Ordering::Relaxed);
                }
                [1, 29] => {
                    tap_frames.typing.fetch_add(1, Ordering::Relaxed);
                }
                [1, 2] => {
                    tap_frames.ops_push.fetch_add(1, Ordering::Relaxed);
                }
                [1, 3] => {
                    tap_frames.want_ops.fetch_add(1, Ordering::Relaxed);
                }
                [1, 19] | [1, 20] | [1, 21] | [1, 22] => {
                    tap_frames.gossip.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            }
        });
    }));

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // Paused time: the runtime's dial budget admits about one new pair a
    // second, so one second per Space plus the extra settle lets every Space
    // take its first visit and start its per-Space tasks.
    let settle_s = if spaces == 0 {
        5
    } else {
        spaces as u64 + settle_extra_s
    };
    for _ in 0..settle_s {
        tokio::time::advance(Duration::from_secs(1)).await;
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    }
    let settled = process_usage();
    let (links_dialed_before, _) = network.link_counts();

    // The real-time idle window.
    sent.store(0, Ordering::Relaxed);
    received.store(0, Ordering::Relaxed);
    for counter in [
        &frames.total,
        &frames.heads,
        &frames.heads_digest,
        &frames.presence,
        &frames.voice,
        &frames.typing,
        &frames.ops_push,
        &frames.want_ops,
        &frames.gossip,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
    cursors
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let tasks_start = tasks();
    let cpu_start = process_usage();
    let busy_start = workers_busy_s();
    tokio::time::resume();
    let real_started = std::time::Instant::now();
    tokio::time::sleep(Duration::from_secs(window_s)).await;
    let real_s = real_started.elapsed().as_secs_f64();
    let cpu_end = process_usage();
    let busy_end = workers_busy_s();
    let tasks_end = tasks();
    let (links_dialed_after, links_live_end) = network.link_counts();
    let mut owner_sessions = 0usize;
    let mut rooms_with_sessions = 0usize;
    for room in &rooms {
        let connected = owner_runtime.connected_peers(*room).await.len();
        if connected > 0 {
            rooms_with_sessions += 1;
        }
        owner_sessions += connected;
    }

    let window = Window {
        tasks_start,
        tasks_end,
        links_live_end,
        links_dialed: links_dialed_after.saturating_sub(links_dialed_before),
        bytes_sent: sent.load(Ordering::Relaxed),
        bytes_received: received.load(Ordering::Relaxed),
        frames_total: frames.total.load(Ordering::Relaxed),
        frames_heads: frames.heads.load(Ordering::Relaxed),
        frames_heads_digest: frames.heads_digest.load(Ordering::Relaxed),
        frames_presence: frames.presence.load(Ordering::Relaxed),
        frames_voice: frames.voice.load(Ordering::Relaxed),
        frames_typing: frames.typing.load(Ordering::Relaxed),
        frames_ops_push: frames.ops_push.load(Ordering::Relaxed),
        frames_want_ops: frames.want_ops.load(Ordering::Relaxed),
        frames_gossip: frames.gossip.load(Ordering::Relaxed),
        rss_start: cpu_start.map_or(0, |usage| usage.rss_bytes),
        rss_end: cpu_end.map_or(0, |usage| usage.rss_bytes),
        peak_rss: cpu_end.map_or(0, |usage| usage.peak_rss_bytes),
        cpu_seconds: cpu_end
            .zip(cpu_start)
            .map_or(0.0, |(end, start)| end.cpu_seconds - start.cpu_seconds),
        workers_busy_seconds: busy_end - busy_start,
    };

    let baseline_rss = baseline.map_or(0, |usage| usage.rss_bytes);
    let settled_rss = settled.map_or(0, |usage| usage.rss_bytes);
    let denominator = spaces.max(1) as f64;
    let per_space_rss = settled_rss.saturating_sub(baseline_rss) as f64 / denominator;
    let per_space_tasks = window.tasks_start as f64 / denominator;

    println!(
        "IDLE spaces={spaces} build_s={build_s:.1} settle_s={settle_s} window_s={real_s:.1} \
         baseline_tasks={baseline_tasks} baseline_rss_mib={:.1} \
         tasks_start={} tasks_end={} tasks_per_space={per_space_tasks:.2} \
         owner_sessions={owner_sessions} rooms_with_sessions={rooms_with_sessions} \
         links_live={} links_dialed_window={} \
         bytes_sent={} bytes_received={} bytes_sent_per_min={:.0} bytes_received_per_min={:.0} \
         frames_total={} frames_per_min={:.0} heads_frames_per_min={:.0} \
         digest_frames_per_min={:.0} presence_frames_per_min={:.0} \
         voice_frames_per_min={:.0} typing_frames_per_min={:.0} \
         ops_push_per_min={:.0} want_ops_per_min={:.0} gossip_per_min={:.0} \
         rss_start_mib={:.1} rss_end_mib={:.1} peak_rss_mib={:.1} \
         rss_after_build_mib={:.1} rss_per_space_kib={:.1} \
         cpu_s={:.3} cpu_ms_per_space={:.2} workers_busy_s={:.3}",
        mib(baseline_rss),
        window.tasks_start,
        window.tasks_end,
        window.links_live_end,
        window.links_dialed,
        window.bytes_sent,
        window.bytes_received,
        window.bytes_sent as f64 / real_s * 60.0,
        window.bytes_received as f64 / real_s * 60.0,
        window.frames_total,
        window.frames_total as f64 / real_s * 60.0,
        window.frames_heads as f64 / real_s * 60.0,
        window.frames_heads_digest as f64 / real_s * 60.0,
        window.frames_presence as f64 / real_s * 60.0,
        window.frames_voice as f64 / real_s * 60.0,
        window.frames_typing as f64 / real_s * 60.0,
        window.frames_ops_push as f64 / real_s * 60.0,
        window.frames_want_ops as f64 / real_s * 60.0,
        window.frames_gossip as f64 / real_s * 60.0,
        mib(window.rss_start),
        mib(window.rss_end),
        mib(window.peak_rss),
        mib(settled_rss),
        per_space_rss / 1024.0,
        window.cpu_seconds,
        window.cpu_seconds * 1_000.0 / denominator,
        window.workers_busy_seconds,
    );

    let shutdown = tokio::time::timeout(Duration::from_secs(120), async {
        owner_runtime.shutdown().await.expect("owner runtime stops");
        member_runtime
            .shutdown()
            .await
            .expect("member runtime stops");
    });
    shutdown.await.expect("runtimes stop within the bound");
}

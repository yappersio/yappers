//! The bot processes: spawning one per device on its own data directory,
//! the request/response plumbing, kills (hard) and quits (graceful),
//! restarts on the same data directory, crash supervision, and the OS
//! process samples. On Windows every bot belongs to a job object that kills
//! it when the orchestrator ends, however it ends.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};

use super::hosts::{self, DevicePaths, HostConfig, Hosts};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot, watch},
};

use crate::{
    now_ms,
    protocol::{self, Request, Response},
};

/// What a bot is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Spawned, not ready yet.
    Starting,
    /// Ready for commands.
    Online,
    /// Not running (killed, quit, crashed, or never started).
    Offline,
}

/// Something a bot told, or that happened to it.
#[derive(Clone, Debug)]
pub enum FleetEvent {
    Ready {
        device: String,
        generation: u64,
        at: u64,
        info: Value,
    },
    Fatal {
        device: String,
        at: u64,
        error: String,
    },
    Seen {
        device: String,
        nonce: String,
        at: u64,
        /// `event` (an invalidation named the conversation or channel) or
        /// `poll` (the periodic reread).
        via: String,
    },
    Panic {
        device: String,
        at: u64,
        cmd: String,
        message: String,
    },
    Exited {
        device: String,
        generation: u64,
        at: u64,
        code: Option<i32>,
        expected: bool,
    },
}

/// Why a call did not answer with a result.
#[derive(Clone, Debug)]
pub enum CallError {
    /// The app refused or failed: its own error code.
    App {
        code: String,
        detail: Option<String>,
    },
    /// No answer within the timeout.
    Timeout,
    /// The process ended while the call was outstanding.
    Exited,
    /// The bot was not online within the wait.
    Offline,
    Harness(String),
}

impl CallError {
    #[must_use]
    pub fn code(&self) -> String {
        match self {
            Self::App { code, .. } => code.clone(),
            Self::Timeout => "timeout".to_owned(),
            Self::Exited => "bot_exited".to_owned(),
            Self::Offline => "bot_offline".to_owned(),
            Self::Harness(_) => "harness".to_owned(),
        }
    }

    #[must_use]
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::App { detail, .. } => detail.clone(),
            Self::Harness(detail) => Some(detail.clone()),
            _ => None,
        }
    }
}

/// A result with the bot's own timing.
#[derive(Clone, Debug)]
pub struct Answer {
    pub result: Value,
    pub started_ms: u64,
    pub finished_ms: u64,
}

struct Running {
    generation: u64,
    stdin: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>>,
    kill: mpsc::UnboundedSender<()>,
}

pub struct BotSlot {
    pub id: String,
    /// The local data directory (a remote device's is its mirror under the
    /// run's `bots/` directory; the bot's own path is in `remote`).
    pub data_dir: PathBuf,
    pub work_dir: PathBuf,
    pub log: PathBuf,
    pub stderr: PathBuf,
    pub host: HostConfig,
    /// The paths the bot receives when it runs through ssh.
    remote: Option<DevicePaths>,
    running: tokio::sync::Mutex<Option<Running>>,
    status: watch::Sender<Status>,
    generation: AtomicU64,
    pub restarts: AtomicU32,
    pub fatal_starts: AtomicU32,
    expected_exit: AtomicBool,
    next_request: AtomicU64,
    pid: AtomicU32,
    /// The command API its last `ready` event named (0: no handshake).
    api_version: AtomicU64,
    /// The build commit its last `ready` event named.
    build_commit: Mutex<Option<String>>,
    /// A ready event named a command API this runner must not drive.
    api_refused: AtomicBool,
}

impl BotSlot {
    #[must_use]
    pub fn status(&self) -> Status {
        *self.status.borrow()
    }

    #[must_use]
    pub fn is_online(&self) -> bool {
        self.status() == Status::Online
    }

    /// The running process id, `0` when none runs.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid.load(Ordering::Acquire)
    }

    /// The command API version its last ready event named.
    #[must_use]
    pub fn api_version(&self) -> u64 {
        self.api_version.load(Ordering::Acquire)
    }

    /// Whether the runner refused it for an incompatible command API.
    #[must_use]
    pub fn api_refused(&self) -> bool {
        self.api_refused.load(Ordering::Acquire)
    }

    /// Whether the bot runs on another machine.
    #[must_use]
    pub fn is_remote(&self) -> bool {
        self.host.is_remote()
    }

    /// The build commit its last ready event named.
    #[must_use]
    pub fn build_commit(&self) -> Option<String> {
        self.build_commit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// How bots are started.
#[derive(Clone)]
pub struct LaunchConfig {
    pub bot_exe: PathBuf,
    /// A per-device bot binary (the cross-version suite); `bot_exe` is the
    /// default for every device not named here.
    pub bot_exes: BTreeMap<String, PathBuf>,
    pub env: Vec<(String, String)>,
    pub worker_threads: u32,
    pub log_filter: String,
    pub poll_ms: u64,
    /// Devices whose app runs the relay-only transport (`--relay-only`).
    pub relay_only: std::collections::BTreeSet<String>,
    /// Where each device runs (`--hosts`, or the implicit local host).
    pub hosts: Hosts,
}

impl LaunchConfig {
    /// The binary `device` runs.
    #[must_use]
    pub fn exe_for(&self, device: &str) -> &std::path::Path {
        self.bot_exes
            .get(device)
            .map_or(self.bot_exe.as_path(), PathBuf::as_path)
    }
}

pub struct Fleet {
    launch: LaunchConfig,
    bots: BTreeMap<String, Arc<BotSlot>>,
    events: mpsc::UnboundedSender<FleetEvent>,
    job: job::Job,
    shutting_down: AtomicBool,
    /// Bots that exited unexpectedly (a crash), for the supervisor to start
    /// again, as the person would.
    crashed: mpsc::UnboundedSender<String>,
}

/// Restarts a crashed bot after a pause, unless it keeps failing to start.
fn spawn_supervisor(fleet: Arc<Fleet>, mut crashed: mpsc::UnboundedReceiver<String>) {
    tokio::spawn(async move {
        while let Some(id) = crashed.recv().await {
            let Some(slot) = fleet.slot(&id) else {
                continue;
            };
            let fleet = Arc::clone(&fleet);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                if slot.fatal_starts.load(Ordering::Acquire) < 3
                    && !fleet.shutting_down.load(Ordering::Acquire)
                {
                    let _ = fleet.start(&slot).await;
                }
            });
        }
    });
}

impl Fleet {
    pub fn new(
        launch: LaunchConfig,
        devices: Vec<(String, PathBuf)>,
        events: mpsc::UnboundedSender<FleetEvent>,
    ) -> Result<Arc<Self>, String> {
        let job = job::Job::new()?;
        let bots = devices
            .into_iter()
            .map(|(id, root)| {
                let host = launch.hosts.host_for(&id).clone();
                let paths = DevicePaths::for_host(&host, &id, &root);
                let remote = host.is_ssh().then(|| paths.clone());
                let (data_dir, work_dir, log) = if remote.is_some() {
                    // The run keeps a local mirror for the report; the bot's
                    // real files are gathered from the host at the end.
                    (root.join("data"), root.join("work"), root.join("bot.log"))
                } else {
                    (
                        PathBuf::from(&paths.data_dir),
                        PathBuf::from(&paths.work_dir),
                        PathBuf::from(&paths.log),
                    )
                };
                let slot = BotSlot {
                    id: id.clone(),
                    data_dir,
                    work_dir,
                    log,
                    stderr: root.join("stderr.log"),
                    host,
                    remote,
                    running: tokio::sync::Mutex::new(None),
                    status: watch::channel(Status::Offline).0,
                    generation: AtomicU64::new(0),
                    restarts: AtomicU32::new(0),
                    fatal_starts: AtomicU32::new(0),
                    expected_exit: AtomicBool::new(false),
                    next_request: AtomicU64::new(1),
                    pid: AtomicU32::new(0),
                    api_version: AtomicU64::new(0),
                    build_commit: Mutex::new(None),
                    api_refused: AtomicBool::new(false),
                };
                (id, Arc::new(slot))
            })
            .collect();
        let (crashed, crashes) = mpsc::unbounded_channel();
        let fleet = Arc::new(Self {
            launch,
            bots,
            events,
            job,
            shutting_down: AtomicBool::new(false),
            crashed,
        });
        spawn_supervisor(Arc::clone(&fleet), crashes);
        Ok(fleet)
    }

    /// Independent, run-owned probe processes with the same local infrastructure.
    pub(super) fn isolated(
        &self,
        devices: Vec<(String, PathBuf)>,
        events: mpsc::UnboundedSender<FleetEvent>,
        env: &[(String, String)],
    ) -> Result<Arc<Self>, String> {
        let mut launch = self.launch.clone();
        launch.relay_only.clear();
        for (key, value) in env {
            launch.env.retain(|(old, _)| old != key);
            launch.env.push((key.clone(), value.clone()));
        }
        Self::new(launch, devices, events)
    }

    #[must_use]
    pub fn slot(&self, id: &str) -> Option<Arc<BotSlot>> {
        self.bots.get(id).cloned()
    }

    pub fn slots(&self) -> impl Iterator<Item = &Arc<BotSlot>> {
        self.bots.values()
    }

    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
    }

    /// Spawns `slot`'s bot (a restart reuses its data directory).
    pub async fn start(self: &Arc<Self>, slot: &Arc<BotSlot>) -> Result<(), String> {
        let mut running = slot.running.lock().await;
        if running.is_some() {
            return Ok(());
        }
        std::fs::create_dir_all(&slot.data_dir).map_err(|error| error.to_string())?;
        std::fs::create_dir_all(&slot.work_dir).map_err(|error| error.to_string())?;
        if let Some(parent) = slot.stderr.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let local_stderr = (!slot.host.is_ssh()).then(|| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&slot.stderr)
                .map_err(|error| error.to_string())
        });
        let local_stderr = local_stderr.transpose()?;
        let generation = slot.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if generation > 1 {
            slot.restarts.fetch_add(1, Ordering::AcqRel);
        }
        let paths = slot.remote.clone().unwrap_or_else(|| DevicePaths {
            data_dir: slot.data_dir.clone().display().to_string(),
            work_dir: slot.work_dir.clone().display().to_string(),
            log: slot.log.clone().display().to_string(),
        });
        let mut args = vec![
            "--name".to_owned(),
            slot.id.clone(),
            "--data-dir".to_owned(),
            paths.data_dir,
            "--work-dir".to_owned(),
            paths.work_dir,
            "--log".to_owned(),
            paths.log,
            "--worker-threads".to_owned(),
            self.launch.worker_threads.to_string(),
            "--log-filter".to_owned(),
            self.launch.log_filter.clone(),
            "--poll-ms".to_owned(),
            self.launch.poll_ms.to_string(),
        ];
        if self.launch.relay_only.contains(&slot.id) {
            args.push("--relay-only".to_owned());
        }
        let mut env: BTreeMap<String, String> = self.launch.env.iter().cloned().collect();
        env.extend(slot.host.env.clone());
        let mut command = if slot.host.is_ssh() {
            let exe = slot
                .host
                .exe
                .as_deref()
                .ok_or_else(|| format!("host `{}` names no bot binary", slot.host.name))?;
            let env: Vec<(String, String)> = env.into_iter().collect();
            let line = hosts::ssh_bot_command(&slot.host, exe, &args, &env)?;
            let mut command = tokio::process::Command::new(&line.program);
            command.args(&line.args);
            command
        } else {
            let exe = slot.host.exe.as_ref().map_or_else(
                || self.launch.exe_for(&slot.id).to_path_buf(),
                PathBuf::from,
            );
            let mut command = tokio::process::Command::new(exe);
            command.args(&args).envs(env);
            command
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        if let Some(stderr) = local_stderr {
            command.stderr(Stdio::from(stderr));
        } else {
            command.stderr(Stdio::piped());
        }
        #[cfg(windows)]
        {
            // No console window, and no Ctrl+C from the orchestrator's console:
            // the orchestrator ends its bots itself (and the job object does
            // when it cannot).
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|error| format!("spawn: {error}"))?;
        self.job.assign(&child);
        let child_pid = child.id().unwrap_or(0);
        // A remote slot learns the bot's pid from its ready event; the local
        // child pid is the bot itself only off ssh.
        slot.pid.store(
            if slot.host.is_ssh() { 0 } else { child_pid },
            Ordering::Release,
        );
        slot.expected_exit.store(false, Ordering::Release);
        if let Some(stderr) = child.stderr.take() {
            let path = slot.stderr.clone();
            let host = slot.host.name.clone();
            tokio::spawn(async move {
                let Ok(file) = tokio::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .await
                else {
                    return;
                };
                let mut file = file;
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let line = format!("[{host}] {line}\n");
                    if file.write_all(line.as_bytes()).await.is_err() {
                        break;
                    }
                }
                let _ = file.flush().await;
            });
        }
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>> = Arc::default();
        let (line_sender, mut lines) = mpsc::unbounded_channel::<String>();
        let (kill_sender, mut kill) = mpsc::unbounded_channel::<()>();
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = lines.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });
        {
            let pending = Arc::clone(&pending);
            let events = self.events.clone();
            let slot = Arc::clone(slot);
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let Ok(value) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if value.get("id").is_some() && value.get("ok").is_some() {
                        if let Ok(response) = serde_json::from_value::<Response>(value)
                            && let Some(waiter) = pending
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .remove(&response.id)
                        {
                            let _ = waiter.send(response);
                        }
                        continue;
                    }
                    handle_event(&slot, generation, &value, &events);
                }
            });
        }
        {
            let fleet = Arc::clone(self);
            let slot = Arc::clone(slot);
            let pending = Arc::clone(&pending);
            tokio::spawn(async move {
                let status = tokio::select! {
                    status = child.wait() => status.ok(),
                    _ = kill.recv() => {
                        let _ = child.start_kill();
                        child.wait().await.ok()
                    }
                };
                fleet
                    .on_exit(
                        &slot,
                        generation,
                        status.and_then(|status| status.code()),
                        &pending,
                    )
                    .await;
            });
        }
        *running = Some(Running {
            generation,
            stdin: line_sender,
            pending,
            kill: kill_sender,
        });
        slot.status.send_replace(Status::Starting);
        Ok(())
    }

    async fn on_exit(
        &self,
        slot: &Arc<BotSlot>,
        generation: u64,
        code: Option<i32>,
        pending: &Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>>,
    ) {
        let expected = slot.expected_exit.load(Ordering::Acquire)
            || self.shutting_down.load(Ordering::Acquire);
        {
            let mut running = slot.running.lock().await;
            if running
                .as_ref()
                .is_some_and(|running| running.generation == generation)
            {
                *running = None;
                slot.pid.store(0, Ordering::Release);
                slot.status.send_replace(Status::Offline);
            }
        }
        pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let _ = self.events.send(FleetEvent::Exited {
            device: slot.id.clone(),
            generation,
            at: now_ms(),
            code,
            expected,
        });
        if !expected && !self.shutting_down.load(Ordering::Acquire) {
            // A crash: the person starts the app again.
            let _ = self.crashed.send(slot.id.clone());
        }
    }

    /// Waits until `slot` is online, up to `wait`.
    pub async fn wait_online(&self, slot: &BotSlot, wait: Duration) -> bool {
        let mut status = slot.status.subscribe();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if slot.api_refused() {
                return false;
            }
            if *status.borrow_and_update() == Status::Online {
                return true;
            }
            if tokio::time::timeout_at(deadline, status.changed())
                .await
                .is_err()
            {
                return false;
            }
        }
    }

    /// Sends `cmd` to `slot` and waits for its answer.
    pub async fn call(
        &self,
        slot: &BotSlot,
        cmd: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Answer, CallError> {
        if !slot.is_online() {
            return Err(CallError::Offline);
        }
        let (stdin, pending) = {
            let running = slot.running.lock().await;
            let Some(running) = running.as_ref() else {
                return Err(CallError::Offline);
            };
            (running.stdin.clone(), Arc::clone(&running.pending))
        };
        let id = slot.next_request.fetch_add(1, Ordering::AcqRel);
        let (answer, waiter) = oneshot::channel();
        pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, answer);
        let line = serde_json::to_string(&Request {
            id,
            cmd: cmd.to_owned(),
            args,
        })
        .map_err(|error| CallError::Harness(error.to_string()))?;
        if stdin.send(line).is_err() {
            pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            return Err(CallError::Exited);
        }
        match tokio::time::timeout(timeout, waiter).await {
            Ok(Ok(response)) => {
                if response.ok {
                    Ok(Answer {
                        result: response.result.unwrap_or(Value::Null),
                        started_ms: response.started_ms,
                        finished_ms: response.finished_ms,
                    })
                } else {
                    let error = response.error.unwrap_or(protocol::ErrorBody {
                        code: "unknown".to_owned(),
                        detail: None,
                    });
                    Err(CallError::App {
                        code: error.code,
                        detail: error.detail,
                    })
                }
            }
            Ok(Err(_)) => Err(CallError::Exited),
            Err(_) => {
                pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                Err(CallError::Timeout)
            }
        }
    }

    /// Ends `slot`'s bot at once (TerminateProcess / kill -9). A remote bot
    /// gets `SIGKILL` over a second ssh command before its ssh process ends.
    pub async fn kill(&self, slot: &BotSlot) {
        slot.expected_exit.store(true, Ordering::Release);
        if slot.host.is_remote() {
            let pid = slot.pid();
            if pid != 0 {
                let _ = self.remote_signal(slot, "-9", pid).await;
            }
        }
        let kill = slot
            .running
            .lock()
            .await
            .as_ref()
            .map(|running| running.kill.clone());
        if let Some(kill) = kill {
            let _ = kill.send(());
            self.wait_offline(slot, Duration::from_secs(20)).await;
        }
    }

    /// Suspends every thread (`SIGSTOP` remotely).
    pub async fn suspend(&self, slot: &BotSlot) -> Result<usize, String> {
        if slot.host.is_remote() {
            let pid = slot.pid();
            if pid == 0 {
                return Err("no remote process id".to_owned());
            }
            self.remote_signal(slot, "-STOP", pid).await.map(|()| 1)
        } else {
            super::faults::os::suspend(slot.pid())
        }
    }

    /// Resumes after [`Self::suspend`].
    pub async fn resume(&self, slot: &BotSlot) -> Result<usize, String> {
        if slot.host.is_remote() {
            let pid = slot.pid();
            if pid == 0 {
                return Err("no remote process id".to_owned());
            }
            self.remote_signal(slot, "-CONT", pid).await.map(|()| 1)
        } else {
            super::faults::os::resume(slot.pid())
        }
    }

    async fn remote_signal(&self, slot: &BotSlot, signal: &str, pid: u32) -> Result<(), String> {
        let tokens = vec!["kill".to_owned(), signal.to_owned(), pid.to_string()];
        let line = hosts::ssh_command(&slot.host, &tokens)?;
        let status = tokio::time::timeout(
            Duration::from_secs(15),
            tokio::process::Command::new(&line.program)
                .args(&line.args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status(),
        )
        .await
        .map_err(|_| format!("ssh kill {signal} {pid} timed out"))?
        .map_err(|error| format!("ssh kill {signal} {pid}: {error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("ssh kill {signal} {pid} exited {status}"))
        }
    }

    /// Asks `slot`'s bot to shut its network down and exit; kills it when it
    /// has not within `grace`.
    pub async fn quit(&self, slot: &BotSlot, grace: Duration) {
        slot.expected_exit.store(true, Ordering::Release);
        let _ = self
            .call(slot, "quit", json!({}), Duration::from_secs(5))
            .await;
        if !self.wait_offline(slot, grace).await {
            self.kill(slot).await;
        }
    }

    async fn wait_offline(&self, slot: &BotSlot, wait: Duration) -> bool {
        let mut status = slot.status.subscribe();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if *status.borrow_and_update() == Status::Offline {
                return true;
            }
            if tokio::time::timeout_at(deadline, status.changed())
                .await
                .is_err()
            {
                return false;
            }
        }
    }

    /// Every host's build commit matches `expected` (each host's first online
    /// bot is asked; a missing commit is a mismatch).
    pub async fn preflight_commit(&self, expected: &str) -> Result<(), String> {
        for (host, slots) in self.slots_by_host() {
            let mut online = None;
            for slot in &slots {
                if self.wait_online(slot, Duration::from_secs(5)).await {
                    online = Some(slot);
                    break;
                }
            }
            let Some(slot) = online else {
                return Err(format!(
                    "host `{host}`: no bot came online, so its build commit could not be checked"
                ));
            };
            let commit = slot.build_commit();
            hosts::commit_verdict(&host, expected, commit.as_deref())?;
        }
        Ok(())
    }

    /// Host name -> build commit the first online bot reported.
    #[must_use]
    pub fn build_commits(&self) -> BTreeMap<String, Option<String>> {
        self.slots_by_host()
            .into_iter()
            .map(|(host, slots)| {
                let commit = slots
                    .iter()
                    .find(|slot| slot.is_online())
                    .and_then(|slot| slot.build_commit());
                (host, commit)
            })
            .collect()
    }

    /// Each host's clock offset and round trip, from a `ping` on its first
    /// online bot (a timestamp exchange over the protocol, not a correction).
    pub async fn clock_offsets(&self) -> BTreeMap<String, (i64, u64)> {
        let mut offsets = BTreeMap::new();
        for (host, slots) in self.slots_by_host() {
            let Some(slot) = slots.iter().find(|slot| slot.is_online()) else {
                continue;
            };
            let sent = crate::now_ms();
            let answer = self
                .call(slot, "ping", json!({}), Duration::from_secs(10))
                .await;
            let received = crate::now_ms();
            if let Ok(answer) = answer {
                offsets.insert(
                    host,
                    hosts::clock_offset(sent, answer.started_ms, answer.finished_ms, received),
                );
            }
        }
        offsets
    }

    fn slots_by_host(&self) -> BTreeMap<String, Vec<Arc<BotSlot>>> {
        let mut by_host: BTreeMap<String, Vec<Arc<BotSlot>>> = BTreeMap::new();
        for slot in self.bots.values() {
            by_host
                .entry(slot.host.name.clone())
                .or_default()
                .push(Arc::clone(slot));
        }
        by_host
    }

    /// Ends every bot (at the end of the run, or on Ctrl+C).
    pub async fn stop_all(&self, graceful: bool) {
        self.begin_shutdown();
        let mut tasks = tokio::task::JoinSet::new();
        for slot in self.bots.values() {
            let slot = Arc::clone(slot);
            let fleet_kill = slot
                .running
                .lock()
                .await
                .as_ref()
                .map(|running| (running.kill.clone(), running.stdin.clone()));
            let Some((kill, stdin)) = fleet_kill else {
                continue;
            };
            slot.expected_exit.store(true, Ordering::Release);
            tasks.spawn(async move {
                if graceful {
                    let _ = stdin.send(
                        serde_json::to_string(&Request {
                            id: 0,
                            cmd: "quit".to_owned(),
                            args: json!({}),
                        })
                        .unwrap_or_default(),
                    );
                    let mut status = slot.status.subscribe();
                    let _ = tokio::time::timeout(Duration::from_secs(25), async {
                        while *status.borrow_and_update() != Status::Offline {
                            if status.changed().await.is_err() {
                                break;
                            }
                        }
                    })
                    .await;
                }
                let _ = kill.send(());
            });
        }
        while tasks.join_next().await.is_some() {}
    }
}

fn handle_event(
    slot: &Arc<BotSlot>,
    generation: u64,
    value: &Value,
    events: &mpsc::UnboundedSender<FleetEvent>,
) {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let at = value
        .get("at")
        .and_then(Value::as_u64)
        .unwrap_or_else(now_ms);
    match value.get("event").and_then(Value::as_str) {
        Some(protocol::EVENT_SEEN) => {
            let _ = events.send(FleetEvent::Seen {
                device: slot.id.clone(),
                nonce: text("nonce"),
                at,
                via: text("via"),
            });
        }
        Some(protocol::EVENT_READY) => {
            let info = value.get("info").cloned().unwrap_or(Value::Null);
            let reported = match info.get("apiVersion") {
                None => Ok(None),
                Some(value) => value.as_u64().map(Some).ok_or_else(|| {
                    format!(
                        "bot command API version {value} is not a number; rebuild the bot from a compatible commit"
                    )
                }),
            };
            let verdict = reported.and_then(protocol::api_verdict);
            match verdict {
                Ok(version) => {
                    slot.api_version.store(version, Ordering::Release);
                    if slot.generation.load(Ordering::Acquire) == generation {
                        if let Some(pid) = value
                            .get("pid")
                            .and_then(Value::as_u64)
                            .and_then(|pid| u32::try_from(pid).ok())
                            .filter(|pid| *pid != 0)
                        {
                            slot.pid.store(pid, Ordering::Release);
                        }
                        *slot
                            .build_commit
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner) = info
                            .get("buildCommit")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        slot.fatal_starts.store(0, Ordering::Release);
                        slot.status.send_replace(Status::Online);
                    }
                    let _ = events.send(FleetEvent::Ready {
                        device: slot.id.clone(),
                        generation,
                        at: now_ms(),
                        info,
                    });
                }
                Err(error) => {
                    slot.api_refused.store(true, Ordering::Release);
                    eprintln!("yappers-swarm: {}: {error}; refusing it", slot.id);
                    let _ = events.send(FleetEvent::Fatal {
                        device: slot.id.clone(),
                        at: now_ms(),
                        error,
                    });
                }
            }
        }
        Some(protocol::EVENT_FATAL) => {
            slot.fatal_starts.fetch_add(1, Ordering::AcqRel);
            let _ = events.send(FleetEvent::Fatal {
                device: slot.id.clone(),
                at: now_ms(),
                error: text("error"),
            });
        }
        Some(protocol::EVENT_PANIC) => {
            let _ = events.send(FleetEvent::Panic {
                device: slot.id.clone(),
                at: now_ms(),
                cmd: text("cmd"),
                message: text("message"),
            });
        }
        _ => {}
    }
}

/// One OS sample of a process: resident memory, private memory and CPU time.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessSample {
    pub rss_bytes: u64,
    pub private_bytes: u64,
    pub cpu_ms: u64,
}

/// Samples the process `pid`; `None` when it cannot be read.
#[must_use]
pub fn sample_process(pid: u32) -> Option<ProcessSample> {
    job::sample(pid)
}

#[cfg(windows)]
mod job {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{
                GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
            },
        },
    };

    use super::ProcessSample;

    /// A job object whose processes end when its last handle closes: with
    /// the orchestrator.
    pub struct Job(HANDLE);

    // The handle is only passed to thread-safe kernel calls.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new() -> Result<Self, String> {
            // SAFETY: plain kernel object creation; the handle is checked.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err("CreateJobObjectW failed".to_owned());
            }
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `limits` is a live, correctly sized structure.
            let set = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                        .unwrap_or(0),
                )
            };
            if set == 0 {
                return Err("SetInformationJobObject failed".to_owned());
            }
            Ok(Self(handle))
        }

        pub fn assign(&self, child: &tokio::process::Child) {
            if let Some(handle) = child.raw_handle() {
                // SAFETY: both handles are live; failure only loses the guarantee.
                unsafe {
                    AssignProcessToJobObject(self.0, handle as HANDLE);
                }
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is ours.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    fn filetime_100ns(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    pub fn sample(pid: u32) -> Option<ProcessSample> {
        if pid == 0 {
            return None;
        }
        // SAFETY: a query-only handle, closed below.
        let process =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(0),
            ..PROCESS_MEMORY_COUNTERS_EX::default()
        };
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: the out-pointers are live locals of the right types.
        let (memory_ok, times_ok) = unsafe {
            (
                K32GetProcessMemoryInfo(
                    process,
                    std::ptr::from_mut(&mut counters).cast(),
                    counters.cb,
                ),
                GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user),
            )
        };
        // SAFETY: the handle is ours.
        unsafe {
            CloseHandle(process);
        }
        if memory_ok == 0 || times_ok == 0 {
            return None;
        }
        Some(ProcessSample {
            rss_bytes: counters.WorkingSetSize as u64,
            private_bytes: counters.PrivateUsage as u64,
            cpu_ms: (filetime_100ns(kernel) + filetime_100ns(user)) / 10_000,
        })
    }
}

#[cfg(not(windows))]
mod job {
    use super::ProcessSample;

    /// Off Windows the bots end with their stdin (they exit when the
    /// orchestrator's pipe closes) and with `kill_on_drop`.
    pub struct Job;

    impl Job {
        #[allow(clippy::unnecessary_wraps)]
        pub fn new() -> Result<Self, String> {
            Ok(Self)
        }

        pub fn assign(&self, _child: &tokio::process::Child) {}
    }

    pub fn sample(pid: u32) -> Option<ProcessSample> {
        // Linux: /proc/<pid>/statm (pages) and /proc/<pid>/stat (ticks).
        let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let mut fields = statm.split_whitespace();
        let _size: u64 = fields.next()?.parse().ok()?;
        let resident: u64 = fields.next()?.parse().ok()?;
        let shared: u64 = fields.next()?.parse().ok()?;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let after = stat.rsplit_once(')')?.1;
        let parts: Vec<&str> = after.split_whitespace().collect();
        let utime: u64 = parts.get(11)?.parse().ok()?;
        let stime: u64 = parts.get(12)?.parse().ok()?;
        let page = 4096;
        Some(ProcessSample {
            rss_bytes: resident * page,
            private_bytes: resident.saturating_sub(shared) * page,
            cpu_ms: (utime + stime) * 10,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Hosts, LaunchConfig};
    use std::collections::BTreeMap;

    #[test]
    fn a_device_uses_its_own_binary_and_the_rest_the_default() {
        let launch = LaunchConfig {
            bot_exe: "new.exe".into(),
            bot_exes: BTreeMap::from([("old".to_owned(), "old.exe".into())]),
            env: Vec::new(),
            worker_threads: 2,
            log_filter: "info".to_owned(),
            poll_ms: 1_000,
            relay_only: std::collections::BTreeSet::new(),
            hosts: Hosts::local(),
        };
        assert_eq!(launch.exe_for("old"), std::path::Path::new("old.exe"));
        assert_eq!(launch.exe_for("new"), std::path::Path::new("new.exe"));
    }
}
